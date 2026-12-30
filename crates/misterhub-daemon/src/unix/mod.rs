//! macOS and Linux versions of the parts that are Windows' own on Windows, and what they share.
//!
//! Where Windows has named mutexes and events, these use lock files in a folder only this user
//! can open: a lock held for as long as a process lives says that it is running, and a file
//! that appears says "quit".

pub mod autostart;
pub mod foreground;
pub mod http;
pub mod in_use;
pub mod power;
pub mod quit;
pub mod volume;

use std::fs::File;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{Context, bail};

/// A folder for this user's locks and signals: `$XDG_RUNTIME_DIR/misterhub` where there is one
/// (Linux), else `misterhub-<uid>` in the temporary folder (`$TMPDIR` is per user on macOS).
pub fn runtime_dir() -> PathBuf {
    // SAFETY: getuid has no preconditions and can't fail.
    let uid = unsafe { libc::getuid() };
    let dir = match std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d).join("misterhub"),
        None => std::env::temp_dir().join(format!("misterhub-{uid}")),
    };
    let make = |d: &PathBuf| {
        let _ = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(d);
    };
    make(&dir);
    // In a shared temporary folder someone else could have made it first (or a link in its
    // place): only a real folder of ours, private to us, will do; else one in our home.
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if m.is_dir() && m.uid() == uid => {
            if m.mode() & 0o077 != 0 {
                let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
            }
            dir
        }
        _ => {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default();
            let mine = home.join(".cache").join("misterhub").join("run");
            make(&mine);
            mine
        }
    }
}

/// A lock that one process at a time can hold; the system lets go of it when the process ends,
/// however it ends.
pub struct Lock(File);

impl Lock {
    /// Take the lock called `name`, or `None` when another process holds it.
    pub fn take(name: &str) -> Option<Lock> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(runtime_dir().join(name))
            .ok()?;
        // SAFETY: a valid descriptor, owned by `file` for as long as the lock is held.
        let r = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        (r == 0).then_some(Lock(file))
    }

    /// Whether another process holds the lock called `name`.
    pub fn held(name: &str) -> bool {
        Lock::take(name).is_none()
    }
}

impl Drop for Lock {
    /// Closing the file isn't enough: a program being started at this moment has a copy of it
    /// until it's running, and would keep the lock that long.
    fn drop(&mut self) {
        // SAFETY: a valid descriptor, still owned by the file.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

/// The lock the running service holds (`single-instance` on Windows).
pub const SERVICE_LOCK: &str = "service.lock";
/// The lock an open Settings window holds.
pub const SETTINGS_LOCK: &str = "settings.lock";

/// Run `program` with `args` and return what it printed, or an error with what it said.
pub fn output(program: &str, args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new(program)
        .args(args)
        // Its words in English, as the parsing expects (pactl's, for one, follow the language).
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("running {program}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        bail!("{program}: {}", said.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Open `target` (a web address, a file or a folder) the way the desktop opens it.
pub fn open(target: &str) -> anyhow::Result<()> {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let child = Command::new(program)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("running {program}"))?;
    reap(child);
    Ok(())
}

/// Wait for `child` in the background, so it doesn't linger as a zombie once it ends.
pub fn reap(mut child: std::process::Child) {
    let _ = std::thread::Builder::new()
        .name("reap".into())
        .spawn(move || {
            let _ = child.wait();
        });
}

/// Open a text file for editing: TextEdit on macOS, the desktop's editor for text on Linux.
pub fn edit(path: &std::path::Path) -> anyhow::Result<()> {
    if cfg!(target_os = "macos") {
        let child = Command::new("open")
            .arg("-t")
            .arg(path)
            .spawn()
            .context("running open")?;
        reap(child);
        Ok(())
    } else {
        open(&path.to_string_lossy())
    }
}

/// The local time now: year, month, day, hour, minute, second.
pub fn local_time() -> (i32, u32, u32, u32, u32, u32) {
    // SAFETY: time and localtime_r only write into the struct handed to them.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return (1970, 1, 1, 0, 0, 0);
        }
        (
            tm.tm_year + 1900,
            (tm.tm_mon + 1) as u32,
            tm.tm_mday as u32,
            tm.tm_hour as u32,
            tm.tm_min as u32,
            tm.tm_sec as u32,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_is_held_once() {
        let name = format!("test-{}.lock", std::process::id());
        let first = Lock::take(&name).expect("free at first");
        // flock locks belong to the open file, so a second open in this process is refused too.
        assert!(Lock::held(&name));
        drop(first);
        assert!(!Lock::held(&name));
        let _ = std::fs::remove_file(runtime_dir().join(name));
    }
}
