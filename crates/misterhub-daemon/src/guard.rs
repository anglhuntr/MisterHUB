//! The guard: a small copy of MisterHUB (`MisterHUB --guard`) that watches the service and, if
//! the service ends without saying so (it crashed, or something killed it), hands the hub back
//! to its own firmware, as a clean stop does. Without it the screens would stay frozen on
//! MisterHUB's last pictures until the hub is unplugged.
//!
//! The service talks to the guard through the guard's standard input, one word a line:
//! `lit` (the hub is MisterHUB's), `dark` (the hub was put out because Windows is going to sleep
//! or away; leave it dark), `done` (a clean stop; nothing to do). The end of the input without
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

/// The guard itself: wait for the service to end, then put the hub right if it has to.
pub fn run() {
    let lines = std::io::stdin().lock().lines().map_while(Result::ok);
    if !left_lit(lines) {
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

/// Whether the service ended without a clean stop while the hub was lit.
fn left_lit(lines: impl Iterator<Item = String>) -> bool {
    let mut lit = false;
    for line in lines {
        match line.trim() {
            "done" => return false,
            "lit" => lit = true,
            "dark" => lit = false,
            _ => {}
        }
    }
    lit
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

    fn says(words: &[&str]) -> bool {
        left_lit(words.iter().map(|w| (*w).to_owned()))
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
