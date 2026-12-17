//! Where MisterHUB keeps its files.
//!
//! Installed (the usual way): the config, profiles and their pictures in
//! `%APPDATA%\MisterHUB`; the log, saved state and other machine-local files in
//! `%LOCALAPPDATA%\MisterHUB`.
//!
//! Portable: with a file named `portable.txt` beside MisterHUB.exe, everything goes into a
//! `data` folder beside it instead (the machine-local part in `data\local`), so the whole
//! folder can live on a USB stick or move to another PC. Saved passwords and tokens are
//! encrypted for one Windows account (see [`crate::secrets`]), so they have to be entered
//! again on another PC.

use std::path::PathBuf;
use std::sync::OnceLock;

/// The file that makes a copy portable.
pub const MARKER: &str = "portable.txt";

/// The portable copy's `data` folder, when this copy is portable.
pub fn portable() -> Option<&'static PathBuf> {
    static DATA: OnceLock<Option<PathBuf>> = OnceLock::new();
    DATA.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        dir.join(MARKER).is_file().then(|| dir.join("data"))
    })
    .as_ref()
}

/// The config, profiles and their pictures: `%APPDATA%\MisterHUB`;
/// `~/Library/Application Support/MisterHUB` on macOS; `~/.config/misterhub` on Linux.
pub fn roaming() -> Option<PathBuf> {
    match portable() {
        Some(data) => Some(data.clone()),
        None => system_roaming(),
    }
}

/// Everything that belongs to this PC: `%LOCALAPPDATA%\MisterHUB`;
/// `~/Library/Application Support/MisterHUB/Local` on macOS; `~/.local/state/misterhub` on Linux.
pub fn local() -> Option<PathBuf> {
    match portable() {
        Some(data) => Some(data.join("local")),
        None => system_local(),
    }
}

#[cfg(windows)]
fn system_roaming() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("MisterHUB"))
}

#[cfg(windows)]
fn system_local() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("MisterHUB"))
}

#[cfg(unix)]
fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

#[cfg(target_os = "macos")]
fn system_roaming() -> Option<PathBuf> {
    home().map(|h| h.join("Library/Application Support/MisterHUB"))
}

#[cfg(target_os = "macos")]
fn system_local() -> Option<PathBuf> {
    system_roaming().map(|d| d.join("Local"))
}

/// `$XDG_<name>` when it's set, else `~/<fallback>`.
#[cfg(all(unix, not(target_os = "macos")))]
fn xdg(name: &str, fallback: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(fallback)))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn system_roaming() -> Option<PathBuf> {
    xdg("XDG_CONFIG_HOME", ".config").map(|d| d.join("misterhub"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn system_local() -> Option<PathBuf> {
    xdg("XDG_STATE_HOME", ".local/state").map(|d| d.join("misterhub"))
}
