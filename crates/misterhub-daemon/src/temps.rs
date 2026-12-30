//! CPU and graphics card temperatures. Windows has no common way to read them, so they come
//! from where the user already has them:
//!
//! - LibreHardwareMonitor, when it runs with its web server on (Options > Remote Web Server >
//!   Run; port 8085): its `data.json` has the CPU's and graphics card's temperatures for any
//!   maker. Its own driver does the reading, so MisterHUB needs none.
//! - For an NVIDIA card, `nvidia-smi`, which comes with NVIDIA's driver. It runs as a program
//!   of its own: the driver library it loads has been seen to crash the program that loaded it
//!   after the PC wakes, and this way that can't take MisterHUB down.
//!
//! Read every couple of seconds, and only while something shows a temperature.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value as Json;

use crate::http;

const EVERY: Duration = Duration::from_secs(2);
/// Stop reading when nothing has shown a temperature for this long.
const IDLE: Duration = Duration::from_secs(30);
const LHM: &str = "http://localhost:8085/data.json";

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Temps {
    pub cpu: Option<f32>,
    pub gpu: Option<f32>,
}

#[derive(Default)]
struct State {
    wanted: Option<Instant>,
    got: Temps,
    running: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The latest temperatures in °C; the first call starts the reading.
pub fn now() -> Temps {
    let Ok(mut g) = STATE.lock() else {
        return Temps::default();
    };
    let s = g.get_or_insert_with(State::default);
    s.wanted = Some(Instant::now());
    if !s.running {
        s.running = true;
        let _ = std::thread::Builder::new().name("temps".into()).spawn(run);
    }
    s.got
}

fn run() {
    let mut smi = Smi::default();
    loop {
        let idle = STATE
            .lock()
            .ok()
            .and_then(|s| s.as_ref().and_then(|s| s.wanted))
            .is_none_or(|w| w.elapsed() > IDLE);
        if idle {
            if let Ok(mut g) = STATE.lock()
                && let Some(s) = g.as_mut()
            {
                s.running = false;
                s.got = Temps::default();
            }
            return;
        }
        let mut t = http::get(LHM, Duration::from_millis(800))
            .ok()
            .and_then(|body| serde_json::from_str::<Json>(&body).ok())
            .map(|j| from_lhm(&j))
            .unwrap_or_default();
        if t.gpu.is_none() {
            t.gpu = smi.read();
        }
        if let Ok(mut g) = STATE.lock()
            && let Some(s) = g.as_mut()
        {
            s.got = t;
        }
        std::thread::sleep(EVERY);
    }
}

/// The CPU's and graphics card's temperature from LibreHardwareMonitor's sensor tree: the
/// package (or Tctl/Tdie) sensor for the CPU and the core sensor for the card, or else the
/// hottest of each.
fn from_lhm(root: &Json) -> Temps {
    let mut sensors: Vec<(String, String, f32)> = Vec::new();
    fn walk(n: &Json, out: &mut Vec<(String, String, f32)>) {
        if let Some(id) = n["SensorId"].as_str()
            && id.contains("/temperature/")
            && let Some(v) = n["Value"].as_str().and_then(degrees)
        {
            out.push((
                id.to_owned(),
                n["Text"].as_str().unwrap_or_default().to_lowercase(),
                v,
            ));
        }
        if let Some(kids) = n["Children"].as_array() {
            for k in kids {
                walk(k, out);
            }
        }
    }
    walk(root, &mut sensors);
    let best = |is: &dyn Fn(&str) -> bool, prefer: &[&str]| {
        let mine: Vec<&(String, String, f32)> = sensors.iter().filter(|s| is(&s.0)).collect();
        prefer
            .iter()
            .find_map(|p| mine.iter().find(|s| s.1.contains(p)).map(|s| s.2))
            .or_else(|| mine.iter().map(|s| s.2).reduce(f32::max))
    };
    Temps {
        cpu: best(&|id| id.contains("cpu/"), &["package", "tctl", "tdie"]),
        gpu: best(&|id| id.starts_with("/gpu"), &["gpu core", "core", "edge"]),
    }
}

/// `"45,5 °C"` or `"45.5 °C"` → 45.5.
fn degrees(s: &str) -> Option<f32> {
    let n: String = s
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-'))
        .collect();
    n.replace(',', ".").parse().ok()
}

/// NVIDIA's `nvidia-smi`, if it's there.
#[derive(Default)]
struct Smi {
    missing: bool,
}

impl Smi {
    fn read(&mut self) -> Option<f32> {
        if self.missing {
            return None;
        }
        let mut cmd = std::process::Command::new("nvidia-smi");
        cmd.args([
            "--query-gpu=temperature.gpu",
            "--format=csv,noheader,nounits",
        ]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        match output_within(cmd, SMI_LIMIT) {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .and_then(|l| l.trim().parse().ok()),
            Ok(_) => None,
            Err(_) => {
                self.missing = true;
                None
            }
        }
    }
}

/// How long nvidia-smi gets: a driver in trouble can keep it from ever ending.
const SMI_LIMIT: Duration = Duration::from_secs(4);

/// What `cmd` prints, unless it takes longer than `limit`: then it's ended. Only for a program
/// that says little, as nothing is read until it's done.
fn output_within(
    mut cmd: std::process::Command,
    limit: Duration,
) -> std::io::Result<std::process::Output> {
    use std::process::Stdio;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let since = Instant::now();
    while child.try_wait()?.is_none() {
        if since.elapsed() > limit {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_program_that_hangs_is_ended() {
        #[cfg(windows)]
        let (mut slow, mut quick) = (
            std::process::Command::new("ping"),
            std::process::Command::new("cmd"),
        );
        #[cfg(windows)]
        {
            slow.args(["-n", "30", "127.0.0.1"]);
            quick.args(["/d", "/c", "echo 41"]);
        }
        #[cfg(unix)]
        let (mut slow, mut quick) = (
            std::process::Command::new("sleep"),
            std::process::Command::new("echo"),
        );
        #[cfg(unix)]
        {
            slow.arg("30");
            quick.arg("41");
        }
        let since = Instant::now();
        let out = output_within(slow, Duration::from_millis(200)).unwrap();
        assert!(!out.status.success() && since.elapsed() < Duration::from_secs(5));
        let out = output_within(quick, Duration::from_secs(10)).unwrap();
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "41");
    }

    #[test]
    fn picks_the_package_and_core_sensors() {
        let tree = json!({ "Children": [{ "Text": "PC", "Children": [
            { "Text": "AMD Ryzen 7", "Children": [{ "Text": "Temperatures", "Children": [
                { "Text": "Core (Tctl/Tdie)", "SensorId": "/amdcpu/0/temperature/2", "Value": "61,3 °C" },
                { "Text": "CCD1 (Tdie)", "SensorId": "/amdcpu/0/temperature/3", "Value": "70,0 °C" },
            ]}]},
            { "Text": "Radeon", "Children": [{ "Text": "Temperatures", "Children": [
                { "Text": "GPU Hot Spot", "SensorId": "/gpu-amd/0/temperature/1", "Value": "80.0 °C" },
                { "Text": "GPU Core", "SensorId": "/gpu-amd/0/temperature/0", "Value": "55.0 °C" },
            ]}]},
            { "Text": "Load", "SensorId": "/amdcpu/0/load/0", "Value": "12,0 %" },
        ]}]});
        let t = from_lhm(&tree);
        assert_eq!(t.cpu, Some(61.3));
        assert_eq!(t.gpu, Some(55.0));
        assert_eq!(from_lhm(&json!({})), Temps::default());
    }
}
