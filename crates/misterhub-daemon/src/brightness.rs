//! Monitor brightness over DDC/CI: the monitor's own setting, the one its buttons change, not a
//! dimmed picture. Most desktop monitors take it; most laptop screens and some TVs don't.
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
    GetPhysicalMonitorsFromHMONITOR, PHYSICAL_MONITOR, SetMonitorBrightness,
};
#[cfg(windows)]
use windows::Win32::Foundation::{LPARAM, RECT};
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
#[cfg(windows)]
use windows::core::BOOL;

use crate::log;

/// How long a level read from a monitor is trusted before it's read again, in case its own
/// buttons changed it.
const TRUST: Duration = Duration::from_secs(10);

/// A change for monitor `n` (1-based, in the order Windows lists them), or every monitor.
type Job = (Option<usize>, Change);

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
    send((monitor, Change::By(delta)));
}

/// Set monitor `monitor` (1-based), or every monitor, to `level` percent. Returns at once.
pub fn set(monitor: Option<usize>, level: u8) {
    send((monitor, Change::To(i32::from(level.min(100)))));
}

fn work(rx: Receiver<Job>) {
    // Level 0..=100 last set or read, per monitor, and when.
    let mut known: HashMap<usize, (i32, Instant)> = HashMap::new();
    let mut told_no_ddc: Vec<usize> = Vec::new();
    while let Ok(first) = rx.recv() {
        let mut jobs = vec![first];
        jobs.extend(rx.try_iter());
        let monitors = Monitors::now();
        let mut sums: HashMap<usize, Sum> = HashMap::new();
        for (which, change) in jobs {
            match which {
                Some(n) if n >= 1 && n <= monitors.len() => {
                    sums.entry(n - 1).or_default().add(change)
                }
                Some(n) => log!(
                    "brightness: there is no monitor {n}; Windows lists {}",
                    monitors.len()
                ),
                None => {
                    for i in 0..monitors.len() {
                        sums.entry(i).or_default().add(change);
                    }
                }
            }
        }
        for (i, sum) in sums {
            let Some((min, now, max)) = monitors.range(i) else {
                if !told_no_ddc.contains(&i) {
                    told_no_ddc.push(i);
                    log!(
                        "brightness: monitor {} ({}) doesn't take brightness over DDC/CI",
                        i + 1,
                        monitors.name(i)
                    );
                }
                continue;
            };
            let level = match (sum.from, known.get(&i)) {
                (Some(level), _) => level,
                (None, Some(&(level, at))) if at.elapsed() < TRUST => level,
                _ => percent(min, now, max),
            };
            let new = (level + sum.delta).clamp(0, 100);
            if monitors.set(i, raw(min, new, max)) {
                known.insert(i, (new, Instant::now()));
            } else {
                known.remove(&i);
                log!("brightness: monitor {} didn't take the change", i + 1);
            }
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

/// The monitors plugged in now, one entry per physical monitor.
#[cfg(windows)]
struct Monitors(Vec<PHYSICAL_MONITOR>);

#[cfg(windows)]
impl Monitors {
    fn now() -> Self {
        unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
            let out = unsafe { &mut *(out.0 as *mut Vec<PHYSICAL_MONITOR>) };
            let mut n = 0u32;
            if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(m, &mut n) }.is_ok() && n > 0 {
                let mut list = vec![PHYSICAL_MONITOR::default(); n as usize];
                if unsafe { GetPhysicalMonitorsFromHMONITOR(m, &mut list) }.is_ok() {
                    out.extend(list);
                }
            }
            BOOL(1)
        }
        let mut list: Vec<PHYSICAL_MONITOR> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(
                None,
                None,
                Some(each),
                LPARAM(&mut list as *mut Vec<PHYSICAL_MONITOR> as isize),
            );
        }
        Monitors(list)
    }

    fn len(&self) -> usize {
        self.0.len()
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

    fn len(&self) -> usize {
        0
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
    fn levels_follow_the_monitors_own_range() {
        assert_eq!(percent(0, 50, 100), 50);
        assert_eq!(percent(20, 20, 80), 0);
        assert_eq!(percent(20, 80, 80), 100);
        assert_eq!(percent(0, 0, 0), 100);
        assert_eq!(raw(0, 30, 100), 30);
        assert_eq!(raw(20, 50, 80), 50);
        assert_eq!(raw(0, 150, 100), 100);
    }
}
