//! `MisterHUB --quit`: ask the running MisterHUB to stop, as Quit in its tray menu does, and
//! wait until it has. The installer uses it before it replaces or removes the program.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, OpenEventW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE,
    SetEvent, WaitForSingleObject,
};
use windows::core::w;

use crate::log;

/// Set by `--quit`; the running service waits on it.
const EVENT: windows::core::PCWSTR = w!(r"Local\misterhubd-quit");
/// Held by the running service (see `single_instance` in main.rs).
const RUNNING: windows::core::PCWSTR = w!(r"Local\misterhubd-single-instance");

struct Owned(HANDLE);

// SAFETY: a kernel handle may be used and closed from any thread.
unsafe impl Send for Owned {}

impl Owned {
    /// The handle, through the whole wrapper (so a closure captures the Send wrapper, not the
    /// raw handle inside it).
    fn wait_on(&self) -> HANDLE {
        self.0
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// In the running service: set `stop` when `--quit` asks.
pub fn listen(stop: Arc<AtomicBool>) -> anyhow::Result<()> {
    // SAFETY: plain Win32 call with a constant name; the handle is owned by the thread below.
    let event = Owned(unsafe { CreateEventW(None, false, false, EVENT) }?);
    std::thread::Builder::new()
        .name("quit".into())
        .spawn(move || {
            let event = event;
            while !stop.load(Ordering::SeqCst) {
                // SAFETY: a valid event handle, held for the life of this thread.
                if unsafe { WaitForSingleObject(event.wait_on(), 500) } == WAIT_OBJECT_0 {
                    log!("asked to quit (MisterHUB --quit)");
                    stop.store(true, Ordering::SeqCst);
                }
            }
        })?;
    Ok(())
}

/// Ask a running MisterHUB to stop and wait up to `wait` for it to have. True when none is
/// running any more.
pub fn ask(wait: Duration) -> bool {
    // SAFETY: plain Win32 calls with constant names; handles are closed by `Owned`.
    let Ok(event) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, EVENT) }) else {
        return !running(); // none listening: none running, or a copy too old to listen
    };
    let event = Owned(event);
    let _ = unsafe { SetEvent(event.0) };
    let start = Instant::now();
    while start.elapsed() < wait {
        if !running() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    !running()
}

/// Whether a MisterHUB service holds its single-instance mutex.
fn running() -> bool {
    // SAFETY: plain Win32 call with a constant name.
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, RUNNING) } {
        Ok(h) => {
            drop(Owned(h));
            true
        }
        Err(_) => false,
    }
}
