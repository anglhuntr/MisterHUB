//! A small logger: every line goes to stdout (when there is one) and to a log file.
//!
//! MisterHUB is a tray app without a console window, so the file is where messages end up.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

static FILE: Mutex<Option<Log>> = Mutex::new(None);

/// A log over this is moved to `<name>.old`.
const MOST: u64 = 1 << 20;

struct Log {
    file: File,
    path: PathBuf,
    /// How long it is, for the program that moves it when it's too long.
    size: Option<u64>,
}
/// Whether lines also go to stdout.
static STDOUT: AtomicBool = AtomicBool::new(true);

/// Keep lines off stdout (when it carries something else, as under `--mcp`).
pub fn quiet() {
    STDOUT.store(false, Ordering::SeqCst);
}

/// Log file used when `--log` is not given: `%LOCALAPPDATA%\MisterHUB\MisterHUB.log`.
pub fn default_path() -> Option<PathBuf> {
    let dir = crate::dirs::local()?;
    let path = dir.join("MisterHUB.log");
    // Versions before 0.1.0 wrote misterhubd.log: carried over once, with its older half.
    if !path.exists() {
        for (old, new) in [
            ("misterhubd.log", "MisterHUB.log"),
            ("misterhubd.log.old", "MisterHUB.log.old"),
        ] {
            let _ = std::fs::rename(dir.join(old), dir.join(new));
        }
    }
    Some(path)
}

/// Start appending to `path`. With `rotate`, a log over 1 MiB is moved to `<name>.old`, now and
/// whenever it gets there: only the service does that, as a Settings window or helper moving it would leave the
/// running service writing into the moved file.
pub fn init(path: &Path, rotate: bool) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if rotate && std::fs::metadata(path).is_ok_and(|m| m.len() > MOST) {
        let _ = std::fs::rename(path, path.with_extension("log.old"));
    }
    let file = append_to(path)?;
    let size = rotate.then(|| file.metadata().map_or(0, |m| m.len()));
    *FILE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Log {
        file,
        path: path.to_owned(),
        size,
    });
    Ok(())
}

fn append_to(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

impl Log {
    fn line(&mut self, line: &str) {
        let _ = self.file.write_all(line.as_bytes());
        let Some(size) = &mut self.size else { return };
        *size += line.len() as u64;
        if *size <= MOST {
            return;
        }
        // Whether it can be moved or not: next time it's tried is after as much again.
        *size = 0;
        let _ = std::fs::rename(&self.path, self.path.with_extension("log.old"));
        if let Ok(f) = append_to(&self.path) {
            self.file = f;
        }
    }
}

pub fn write(line: &str) {
    let t = timestamp();
    // Writing to a missing stdout is not an error worth stopping for.
    if STDOUT.load(Ordering::SeqCst) {
        let _ = writeln!(std::io::stdout(), "{t} {line}");
    }
    if let Some(f) = FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        f.line(&format!("{t} {line}\n"));
    }
}

#[cfg(windows)]
fn timestamp() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

#[cfg(unix)]
fn timestamp() -> String {
    let (y, mo, d, h, mi, s) = crate::unix::local_time();
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
}

/// `log!("...", args)`: like `println!`, plus timestamp and log file.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        $crate::logging::write(&format!($($arg)*))
    };
}
