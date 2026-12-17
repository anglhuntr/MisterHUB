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

/// The config, profiles and their pictures: `%APPDATA%\MisterHUB`.
pub fn roaming() -> Option<PathBuf> {
    match portable() {
        Some(data) => Some(data.clone()),
        None => std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("MisterHUB")),
    }
}

/// Everything that belongs to this PC: `%LOCALAPPDATA%\MisterHUB`.
pub fn local() -> Option<PathBuf> {
    match portable() {
        Some(data) => Some(data.join("local")),
        None => std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("MisterHUB")),
    }
}
