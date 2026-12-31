//! The guard: a small copy of MisterHUB (`MisterHUB --guard`) that watches the service and, if
//! the service ends without saying so (it crashed, or something killed it), hands the hub back
//! to its own firmware, as a clean stop does. Without it the screens would stay frozen on
//! MisterHUB's last pictures until the hub is unplugged.
//!
//! The service talks to the guard through the guard's standard input, one word a line:
//! `lit` (the hub is MisterHUB's), `dark` (the hub was put out because Windows is going to sleep
//! or away; leave it dark), `keys` and the codes of the keys it holds down now (Windows only; it
//! would leave them down), `done` (a clean stop; nothing to do). The end of the input without
//! `done` means the service is gone.

use std::io::{BufRead, Write};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use misterhub_device::Module;
use misterhub_proto::{Family, Model};
#[cfg(windows)]
use windows::Win32::Foundation::CloseHandle;
#[cfg(windows)]
use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_ACCESS_RIGHTS};
#[cfg(windows)]
use windows::core::w;

use crate::log;

/// The first argument that starts the guard.
pub const FLAG: &str = "--guard";

/// Out of any job the service runs in (such as a terminal's), so ending that doesn't end this.
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

static GUARD: OnceLock<Mutex<ChildStdin>> = OnceLock::new();

/// Start the guard for this service. Without one, MisterHUB still runs.
pub fn start() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let spawn = |flags: u32| {
        let mut cmd = Command::new(&exe);
        cmd.arg(FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(flags);
        // Its own process group, so a Ctrl+C in the terminal that started MisterHUB doesn't
        // stop the guard along with it.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        cmd.spawn()
    };
    // A job that doesn't allow leaving it refuses the first; then stay in it.
    match spawn(CREATE_BREAKAWAY_FROM_JOB).or_else(|_| spawn(0)) {
        Ok(mut child) => {
            if let Some(pipe) = child.stdin.take() {
                let _ = GUARD.set(Mutex::new(pipe));
                tell("lit");
            }
        }
        Err(e) => log!("starting the guard: {e}"),
    }
}

/// Tell the guard how things stand.
pub fn tell(word: &str) {
    if let Some(g) = GUARD.get() {
        let mut g = g.lock().unwrap_or_else(|e| e.into_inner());
        let _ = writeln!(g, "{word}").and_then(|()| g.flush());
    }
}

/// Tell the guard which keys are held down now, by their virtual-key codes.
#[cfg(windows)]
pub fn holds<'a>(keys: impl Iterator<Item = &'a u16>) {
    let codes: Vec<String> = keys.map(|k| format!(" {k}")).collect();
    tell(&format!("keys{}", codes.concat()));
}

/// The guard itself: wait for the service to end, then put the hub right if it has to.
pub fn run() {
    let lines = std::io::stdin().lock().lines().map_while(Result::ok);
    let Some(left) = left_behind(lines) else {
        return;
    };
    #[cfg(windows)]
    for &k in &left.keys {
        // One that's up already takes no harm.
        if let Err(e) = crate::actions::send_scan(k, true) {
            log!("guard: letting go of a key: {e:#}");
        }
    }
    if !left.lit {
        return;
    }
    // Let Windows close the service's handles to the modules first.
    std::thread::sleep(Duration::from_millis(500));
    if service_running() {
        // Another MisterHUB has taken over already.
        return;
    }
    log!("MisterHUB stopped unexpectedly: handing the hub back to its own firmware");
    hand_back();
}

/// How the service left things.
#[derive(Debug, Default, PartialEq)]
struct Left {
    /// The hub is lit.
    lit: bool,
    /// These keys are held down.
    #[cfg_attr(not(windows), allow(dead_code))]
    keys: Vec<u16>,
}

/// What the service left behind, if it ended without a clean stop.
fn left_behind(lines: impl Iterator<Item = String>) -> Option<Left> {
    let mut left = Left::default();
    for line in lines {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("done") => return None,
            Some("lit") => left.lit = true,
            Some("dark") => left.lit = false,
            Some("keys") => left.keys = words.filter_map(|k| k.parse().ok()).collect(),
            _ => {}
        }
    }
    Some(left)
}

/// Whether a MisterHUB service is running for this user.
#[cfg(unix)]
fn service_running() -> bool {
    crate::unix::Lock::held(crate::unix::SERVICE_LOCK)
}

/// Whether a MisterHUB service is running in this session.
#[cfg(windows)]
fn service_running() -> bool {
    // SYNCHRONIZE: enough to find it.
    let synchronize = SYNCHRONIZATION_ACCESS_RIGHTS(0x0010_0000);
    match unsafe { OpenMutexW(synchronize, false, w!(r"Local\misterhubd-single-instance")) } {
        Ok(h) => {
            let _ = unsafe { CloseHandle(h) };
            true
        }
        Err(_) => false,
    }
}

/// What a clean stop does: screens back to the firmware's own, lights to their power-up effect.
fn hand_back() {
    let api = match misterhub_device::api() {
        Ok(a) => a,
        Err(e) => return log!("guard: {e}"),
    };
    for found in misterhub_device::enumerate(&api) {
        let Ok(m) = Module::open(&api, &found) else {
            continue;
        };
        let r = match m.model {
            _ if m.model.family() != Family::M0 => m.set_host_mode(false),
            Model::Base | Model::Knob3 | Model::Slider5 => m.stored_led_modes().and_then(|modes| {
                for (zone, mode) in modes.into_iter().enumerate() {
                    m.set_led_mode(zone as u8, mode)?;
                }
                Ok(())
            }),
            _ => Ok(()),
        };
        if let Err(e) = r {
            log!("guard: handing back {}: {e}", m.model.name());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(words: &[&str]) -> Option<Left> {
        left_behind(words.iter().map(|w| (*w).to_owned()))
    }

    fn says(words: &[&str]) -> bool {
        left(words).is_some_and(|l| l.lit)
    }

    #[test]
    fn lets_go_of_the_keys_that_were_held_last() {
        let keys = |words: &[&str]| left(words).map(|l| l.keys);
        assert_eq!(keys(&["lit", "keys 16 87"]), Some(vec![16, 87]));
        assert_eq!(keys(&["keys 16 87", "keys 16", "dark"]), Some(vec![16]));
        assert_eq!(keys(&["keys 16", "keys"]), Some(vec![]));
        assert_eq!(keys(&["keys 16", "done"]), None);
    }

    #[test]
    fn hands_back_only_after_an_unclean_end_while_lit() {
        assert!(says(&["lit"]));
        assert!(says(&["lit", "dark", "lit"]));
        assert!(!says(&["lit", "dark"]));
        assert!(!says(&["lit", "done"]));
        assert!(!says(&[]));
    }
}
