//! Small things the desktop does for MisterHUB, on every system: opening a web address or a
//! folder, and telling the local time.

use crate::log;

/// Open `target` (a web address or a folder) the way the desktop opens it: the browser for a
/// web page, the file manager for a folder.
pub fn open(target: &str) {
    if let Err(e) = open_now(target) {
        log!("opening {target}: {e:#}");
    }
}

#[cfg(windows)]
fn open_now(target: &str) -> anyhow::Result<()> {
    // SAFETY: plain Win32 call with valid, null-terminated strings.
    let done = unsafe {
        windows::Win32::UI::Shell::ShellExecuteW(
            None,
            windows::core::w!("open"),
            &windows::core::HSTRING::from(target),
            None,
            None,
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    // Above 32 means it worked; anything else is an error code.
    if done.0 as usize <= 32 {
        anyhow::bail!("Windows couldn't open it (error {})", done.0 as usize);
    }
    Ok(())
}

#[cfg(unix)]
fn open_now(target: &str) -> anyhow::Result<()> {
    crate::unix::open(target)
}

/// Show `dir` in the file manager: Explorer, Finder, or the desktop's own.
pub fn open_folder(dir: &std::path::Path) {
    #[cfg(windows)]
    let r = std::process::Command::new("explorer.exe")
        .arg(dir)
        .spawn()
        .map(drop)
        .map_err(anyhow::Error::from);
    #[cfg(unix)]
    let r = crate::unix::open(&dir.to_string_lossy());
    if let Err(e) = r {
        log!("opening {}: {e:#}", dir.display());
    }
}

/// The local time now: year, month, day, hour, minute, second.
#[cfg(windows)]
pub fn local_time() -> (i32, u32, u32, u32, u32, u32) {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (
        i32::from(t.wYear),
        u32::from(t.wMonth),
        u32::from(t.wDay),
        u32::from(t.wHour),
        u32::from(t.wMinute),
        u32::from(t.wSecond),
    )
}

/// The local time now: year, month, day, hour, minute, second.
#[cfg(unix)]
pub fn local_time() -> (i32, u32, u32, u32, u32, u32) {
    crate::unix::local_time()
}

/// Write a file only this account may read: on Windows its folder in the profile already is;
/// on macOS and Linux the file gets permissions 600.
#[cfg(windows)]
pub fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, data)
}

/// Write a file only this account may read: on Windows its folder in the profile already is;
/// on macOS and Linux the file gets permissions 600.
#[cfg(unix)]
pub fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    // An older file keeps its permissions on open: tighten them too.
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    f.write_all(data)
}
