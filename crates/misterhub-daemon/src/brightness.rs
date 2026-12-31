//! Monitor brightness and inputs over DDC/CI: the monitor's own settings, the ones its buttons
//! change, not a dimmed picture. Most desktop monitors take it; most laptop screens and some TVs
//! don't.
//!
//! A monitor takes tens of milliseconds, sometimes more, to answer, so a thread of its own does
//! the talking. While a knob spins, the changes that pile up for a monitor are added together
//! and sent as one.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

#[cfg(windows)]
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, PHYSICAL_MONITOR,
    SetMonitorBrightness, SetVCPFeature,
};
#[cfg(windows)]
use windows::Win32::Foundation::{LPARAM, RECT};
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::{
    DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors,
    GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
#[cfg(windows)]
use windows::core::{BOOL, PCWSTR};

use crate::log;
use crate::trouble;

/// How long a level read from a monitor is trusted before it's read again, in case its own
/// buttons changed it.
const TRUST: Duration = Duration::from_secs(10);

/// Monitors are counted from 1, in the order Windows lists them at first ([`renumber`]).
enum Job {
    /// Change the brightness of this monitor, or of every one.
    Level(Option<usize>, Change),
    /// Switch this monitor to the first of these inputs, or to the one after the one it's on.
    Input(usize, Vec<u8>),
}

/// The VCP code that says which input a monitor shows.
#[cfg(windows)]
const INPUT_SELECT: u8 = 0x60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// This many percent brighter (or darker).
    By(i32),
    /// To this level, 0..=100.
    To(i32),
}

/// What the changes that piled up for one monitor come to: a level to start from (`None`: the
/// monitor's own), then a change from it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Sum {
    from: Option<i32>,
    delta: i32,
}

impl Sum {
    fn add(&mut self, c: Change) {
        match c {
            Change::By(d) => self.delta += d,
            Change::To(level) => {
                *self = Sum {
                    from: Some(level),
                    delta: 0,
                }
            }
        }
    }
}

static WORKER: OnceLock<Sender<Job>> = OnceLock::new();

fn send(job: Job) {
    let tx = WORKER.get_or_init(|| {
        let (tx, rx) = channel();
        let _ = std::thread::Builder::new()
            .name("brightness".into())
            .spawn(move || work(rx));
        tx
    });
    let _ = tx.send(job);
}

/// Make monitor `monitor` (1-based), or every monitor, `delta` percent brighter (or darker).
/// Returns at once; the monitors are changed on their own thread.
pub fn change(monitor: Option<usize>, delta: i32) {
    send(Job::Level(monitor, Change::By(delta)));
}

/// Set monitor `monitor` (1-based), or every monitor, to `level` percent. Returns at once.
pub fn set(monitor: Option<usize>, level: u8) {
    send(Job::Level(monitor, Change::To(i32::from(level.min(100)))));
}

/// Switch monitor `monitor` (1-based) to the one input in `ports`, or round those in it. Returns
/// at once.
pub fn switch_input(monitor: usize, ports: Vec<u8>) {
    send(Job::Input(monitor, ports));
}

/// Of `ports`, the one to switch to from `now`: the one after it, or the first.
fn next_input(ports: &[u8], now: Option<u8>) -> Option<u8> {
    let at = ports.iter().position(|p| Some(*p) == now);
    at.map_or(ports.first(), |i| ports.get((i + 1) % ports.len()))
        .copied()
}

/// Find each number's monitor among those there `now`: where in that list it is, if it's there.
/// A monitor keeps its number while others come and go, as one does that is switched to another
/// computer: "monitor 1" mustn't mean the one beside it until it's back. A new one takes the
/// first number whose monitor is away.
fn renumber(numbers: &mut Vec<String>, now: &[String]) -> Vec<Option<usize>> {
    for id in now {
        if numbers.contains(id) {
            continue;
        }
        match numbers.iter().position(|n| !now.contains(n)) {
            Some(free) => numbers[free].clone_from(id),
            None => numbers.push(id.clone()),
        }
    }
    (numbers.iter())
        .map(|n| now.iter().position(|id| id == n))
        .collect()
}

/// Something didn't work out: in the log, and for the control that asked.
fn failed(why: String) {
    log!("monitor: {why}");
    trouble::tell(trouble::MONITOR, why);
}

fn work(rx: Receiver<Job>) {
    // Which monitor has which number, from 1.
    let mut numbers: Vec<String> = Vec::new();
    // Level 0..=100 last set or read, per monitor (by its number less one, as all below), and
    // when.
    let mut known: HashMap<usize, (i32, Instant)> = HashMap::new();
    let mut told_no_ddc: Vec<usize> = Vec::new();
    // The input each monitor was last switched to: some don't say which one they're on.
    let mut inputs: HashMap<usize, u8> = HashMap::new();
    while let Ok(first) = rx.recv() {
        let mut jobs = vec![first];
        jobs.extend(rx.try_iter());
        let monitors = Monitors::now();
        let before = numbers.clone();
        let at = renumber(&mut numbers, &monitors.ids());
        // Nothing is known of one that took another's number.
        for (i, id) in before.iter().enumerate() {
            if numbers[i] != *id {
                known.remove(&i);
                inputs.remove(&i);
                told_no_ddc.retain(|n| *n != i);
            }
        }
        let mut sums: HashMap<usize, Sum> = HashMap::new();
        let there = |n: usize| -> bool {
            let is = n >= 1 && at.get(n - 1).is_some_and(Option::is_some);
            if !is {
                let there: Vec<String> = (at.iter().enumerate())
                    .filter(|(_, m)| m.is_some())
                    .map(|(i, _)| (i + 1).to_string())
                    .collect();
                failed(format!(
                    "there is no monitor {n} now; Windows lists {}",
                    if there.is_empty() {
                        "none".to_owned()
                    } else {
                        there.join(", ")
                    }
                ));
            }
            is
        };
        for job in jobs {
            let (which, change) = match job {
                Job::Level(which, change) => (which, change),
                Job::Input(n, ports) => {
                    if there(n)
                        && let i = n - 1
                        && let Some(m) = at[i]
                    {
                        let now = monitors.input(m).or(inputs.get(&i).copied());
                        let Some(to) = next_input(&ports, now) else {
                            continue;
                        };
                        if monitors.set_input(m, to) {
                            log!("monitor {n}: {}", crate::config::InputPort(to));
                            inputs.insert(i, to);
                        } else {
                            failed(format!(
                                "monitor {n} ({}) doesn't let its input be switched: its own menu may have a DDC/CI setting to turn on",
                                monitors.name(m)
                            ));
                        }
                    }
                    continue;
                }
            };
            match which {
                Some(n) => {
                    if there(n) {
                        sums.entry(n - 1).or_default().add(change);
                    }
                }
                None => {
                    for i in (0..at.len()).filter(|i| at[*i].is_some()) {
                        sums.entry(i).or_default().add(change);
                    }
                }
            }
        }
        // One that takes no brightness is no trouble while another does.
        let (mut took, mut wont) = (false, None);
        let mut said: Option<(usize, u8)> = None;
        for (i, sum) in sums {
            let Some(m) = at[i] else { continue };
            let Some((min, now, max)) = monitors.range(m) else {
                let why = format!(
                    "monitor {} ({}) doesn't take brightness over DDC/CI",
                    i + 1,
                    monitors.name(m)
                );
                if !told_no_ddc.contains(&i) {
                    told_no_ddc.push(i);
                    log!("{why}");
                }
                wont = Some(why);
                continue;
            };
            let level = match (sum.from, known.get(&i)) {
                (Some(level), _) => level,
                (None, Some(&(level, at))) if at.elapsed() < TRUST => level,
                _ => percent(min, now, max),
            };
            let new = (level + sum.delta).clamp(0, 100);
            if monitors.set(m, raw(min, new, max)) {
                known.insert(i, (new, Instant::now()));
                // Of several monitors, the first speaks for them all.
                if said.is_none_or(|(n, _)| i < n) {
                    said = Some((i, new as u8));
                }
                took = true;
            } else {
                known.remove(&i);
                failed(format!("monitor {} didn't take the brightness", i + 1));
            }
        }
        if let Some((_, level)) = said {
            let title = crate::i18n::tr("Monitor brightness");
            crate::notice::show(crate::notice::Notice::level(title, level, false));
        }
        if let Some(why) = wont
            && !took
        {
            trouble::tell(trouble::MONITOR, why);
        }
    }
}

/// A monitor's reading as a percentage of its own range.
fn percent(min: u32, now: u32, max: u32) -> i32 {
    if max <= min {
        return 100;
    }
    ((now.clamp(min, max) - min) as f64 * 100.0 / (max - min) as f64).round() as i32
}

/// A percentage as a value in a monitor's own range.
fn raw(min: u32, pct: i32, max: u32) -> u32 {
    min + ((max.saturating_sub(min)) as f64 * pct.clamp(0, 100) as f64 / 100.0).round() as u32
}

/// What Windows calls the `n`th monitor that shows `screen`: the model, and the port it's on.
#[cfg(windows)]
fn which(screen: HMONITOR, n: usize) -> String {
    /// Asks for the monitor's own name, not that of its driver.
    const INTERFACE_NAME: u32 = 1;
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let text = |u: &[u16]| {
        let end = u.iter().position(|&c| c == 0).unwrap_or(u.len());
        String::from_utf16_lossy(&u[..end])
    };
    if !unsafe { GetMonitorInfoW(screen, (&raw mut info).cast()) }.as_bool() {
        return format!("{:?} {n}", screen.0);
    }
    let shown = (0..)
        .map_while(|i| {
            let mut d = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            let name = PCWSTR(info.szDevice.as_ptr());
            unsafe { EnumDisplayDevicesW(name, i, &mut d, INTERFACE_NAME) }
                .as_bool()
                .then_some(d)
        })
        .filter(|d| d.StateFlags.contains(DISPLAY_DEVICE_ACTIVE))
        .nth(n);
    match shown {
        Some(d) if d.DeviceID[0] != 0 => text(&d.DeviceID),
        _ => format!("{} {n}", text(&info.szDevice)),
    }
}

/// The monitors plugged in now, one entry per physical monitor.
#[cfg(windows)]
struct Monitors(Vec<PHYSICAL_MONITOR>, Vec<String>);

#[cfg(windows)]
impl Monitors {
    fn now() -> Self {
        unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
            let out = unsafe { &mut *(out.0 as *mut (Vec<PHYSICAL_MONITOR>, Vec<String>)) };
            let mut n = 0u32;
            if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(m, &mut n) }.is_ok() && n > 0 {
                let mut list = vec![PHYSICAL_MONITOR::default(); n as usize];
                if unsafe { GetPhysicalMonitorsFromHMONITOR(m, &mut list) }.is_ok() {
                    out.1.extend((0..list.len()).map(|n| which(m, n)));
                    out.0.extend(list);
                }
            }
            BOOL(1)
        }
        let mut list: (Vec<PHYSICAL_MONITOR>, Vec<String>) = Default::default();
        unsafe {
            let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM((&raw mut list) as isize));
        }
        Monitors(list.0, list.1)
    }

    /// What tells each from the others for as long as it's plugged in where it is.
    fn ids(&self) -> Vec<String> {
        self.1.clone()
    }

    fn name(&self, i: usize) -> String {
        // A copy: the struct is packed, so a reference into it may be misaligned.
        let d = self.0[i].szPhysicalMonitorDescription;
        let end = d.iter().position(|&c| c == 0).unwrap_or(d.len());
        String::from_utf16_lossy(&d[..end])
    }

    /// The monitor's lowest, current and highest brightness, if it answers over DDC/CI.
    fn range(&self, i: usize) -> Option<(u32, u32, u32)> {
        let (mut min, mut now, mut max) = (0u32, 0u32, 0u32);
        let ok = unsafe {
            GetMonitorBrightness(self.0[i].hPhysicalMonitor, &mut min, &mut now, &mut max)
        };
        (ok != 0).then_some((min, now, max))
    }

    fn set(&self, i: usize, value: u32) -> bool {
        unsafe { SetMonitorBrightness(self.0[i].hPhysicalMonitor, value) != 0 }
    }

    /// The input the monitor shows, if it says so.
    fn input(&self, i: usize) -> Option<u8> {
        let mut now = 0u32;
        let ok = unsafe {
            GetVCPFeatureAndVCPFeatureReply(
                self.0[i].hPhysicalMonitor,
                INPUT_SELECT,
                None,
                &mut now,
                None,
            )
        };
        // Some monitors put something else in the high byte.
        (ok != 0).then_some((now & 0xFF) as u8)
    }

    fn set_input(&self, i: usize, port: u8) -> bool {
        unsafe { SetVCPFeature(self.0[i].hPhysicalMonitor, INPUT_SELECT, u32::from(port)) != 0 }
    }
}

#[cfg(windows)]
impl Drop for Monitors {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            unsafe {
                let _ = DestroyPhysicalMonitors(&self.0);
            }
        }
    }
}

/// DDC/CI is Windows-only for now: no monitor takes a brightness elsewhere.
#[cfg(not(windows))]
struct Monitors;

#[cfg(not(windows))]
impl Monitors {
    fn now() -> Self {
        Monitors
    }

    fn ids(&self) -> Vec<String> {
        Vec::new()
    }

    fn name(&self, _i: usize) -> String {
        String::new()
    }

    fn range(&self, _i: usize) -> Option<(u32, u32, u32)> {
        None
    }

    fn set(&self, _i: usize, _value: u32) -> bool {
        false
    }

    fn input(&self, _i: usize) -> Option<u8> {
        None
    }

    fn set_input(&self, _i: usize, _port: u8) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_set_wins_over_changes_before_it() {
        let mut s = Sum::default();
        s.add(Change::By(5));
        s.add(Change::To(40));
        s.add(Change::By(-10));
        assert_eq!(
            s,
            Sum {
                from: Some(40),
                delta: -10
            }
        );
        let mut s = Sum::default();
        s.add(Change::By(5));
        s.add(Change::By(5));
        assert_eq!(
            s,
            Sum {
                from: None,
                delta: 10
            }
        );
    }

    #[test]
    fn inputs_go_round() {
        assert_eq!(next_input(&[17], Some(15)), Some(17));
        assert_eq!(next_input(&[17], Some(17)), Some(17));
        assert_eq!(next_input(&[15, 17, 18], Some(17)), Some(18));
        assert_eq!(next_input(&[15, 17, 18], Some(18)), Some(15));
        // On another, or it doesn't say.
        assert_eq!(next_input(&[15, 17], Some(27)), Some(15));
        assert_eq!(next_input(&[15, 17], None), Some(15));
        assert_eq!(next_input(&[], None), None);
    }

    #[test]
    fn levels_follow_the_monitors_own_range() {
        assert_eq!(percent(0, 50, 100), 50);
        assert_eq!(percent(20, 20, 80), 0);
        assert_eq!(percent(20, 80, 80), 100);
        assert_eq!(percent(0, 0, 0), 100);
        assert_eq!(raw(0, 30, 100), 30);
        assert_eq!(raw(20, 50, 80), 50);
        assert_eq!(raw(0, 150, 100), 100);
    }

    #[test]
    fn a_monitor_keeps_its_number_while_others_come_and_go() {
        let ids = |s: &str| s.chars().map(String::from).collect::<Vec<_>>();
        let mut n = Vec::new();
        assert_eq!(renumber(&mut n, &ids("ab")), [Some(0), Some(1)]);
        // Switched to another computer, the first is gone: the second isn't "monitor 1" now.
        assert_eq!(renumber(&mut n, &ids("b")), [None, Some(0)]);
        assert_eq!(renumber(&mut n, &ids("ba")), [Some(1), Some(0)]);
        // At another desk.
        assert_eq!(renumber(&mut n, &ids("cb")), [Some(0), Some(1)]);
        assert_eq!(renumber(&mut n, &ids("cbd")), [Some(0), Some(1), Some(2)]);
        assert_eq!(renumber(&mut n, &[]), [None, None, None]);
    }
}
