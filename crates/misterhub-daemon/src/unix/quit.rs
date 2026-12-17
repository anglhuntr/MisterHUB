//! `MisterHUB --quit`: ask the running MisterHUB to stop, as Quit in its menu does, and wait
//! until it has. It is asked with a file called `quit` in [`super::runtime_dir`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::{Lock, SERVICE_LOCK, runtime_dir};
use crate::log;

const ASK: &str = "quit";

/// In the running service: set `stop` when `--quit` asks.
pub fn listen(stop: Arc<AtomicBool>) -> anyhow::Result<()> {
    let file = runtime_dir().join(ASK);
    // One left from before (asked while nothing ran) is not for this copy.
    let _ = std::fs::remove_file(&file);
    std::thread::Builder::new()
        .name("quit".into())
        .spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                if file.exists() {
                    let _ = std::fs::remove_file(&file);
                    log!("asked to quit (MisterHUB --quit)");
                    stop.store(true, Ordering::SeqCst);
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        })?;
    Ok(())
}

/// Ask a running MisterHUB to stop and wait up to `wait` for it to have. True when none is
/// running any more.
pub fn ask(wait: Duration) -> bool {
    if !Lock::held(SERVICE_LOCK) {
        return true;
    }
    let file = runtime_dir().join(ASK);
    if std::fs::write(&file, b"").is_err() {
        return false;
    }
    let start = Instant::now();
    while start.elapsed() < wait {
        if !Lock::held(SERVICE_LOCK) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = std::fs::remove_file(&file);
    !Lock::held(SERVICE_LOCK)
}
