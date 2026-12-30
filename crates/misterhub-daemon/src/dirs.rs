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

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use sha2::{Digest, Sha256};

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

/// Hold `name`, a file in [`local`], until what's returned is dropped: MisterHUB's other
/// programs (the Settings window is one) wait for their turn. `None` when it can't be held.
pub fn hold(name: &str) -> Option<std::fs::File> {
    let dir = local()?;
    std::fs::create_dir_all(&dir).ok()?;
    let file = std::fs::File::create(dir.join(name)).ok()?;
    file.lock().ok()?;
    Some(file)
}

/// The folder for the browser data of a window that shows a page: `name` in [`local`].
///
/// WebView2 can't keep files whose paths are over Windows' usual 260 characters: its storage
/// then hangs for seconds each time it's opened, and nothing the page stores is kept. So a
/// portable copy in a very deep folder keeps this, and only this, in the Windows user's own
/// folder.
pub fn browser(name: &Path) -> Option<PathBuf> {
    let beside = local()?.join(name);
    let Some(data) = portable().filter(|_| cfg!(windows) && !has_room(&beside)) else {
        return Some(beside);
    };
    let own = system_local()?.join(copy_name(data)).join(name);
    // No better there: then at least it stays with the copy.
    Some(if has_room(&own) { own } else { beside })
}

/// Whether the browser's own files fit under `dir`. The longest it was seen to make are 93
/// characters past it.
fn has_room(dir: &Path) -> bool {
    const MAX_PATH: usize = 260;
    const INSIDE: usize = 110;
    dir.to_string_lossy().encode_utf16().count() + INSIDE < MAX_PATH
}

/// A name for the portable copy whose data is in `data`, so that two copies don't share.
fn copy_name(data: &Path) -> String {
    let hash = Sha256::digest(data.to_string_lossy().to_lowercase().as_bytes());
    let short: String = hash.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("portable-{short}")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_data_fits_in_usual_folders_but_not_in_very_deep_ones() {
        assert!(has_room(Path::new(
            r"C:\Users\Someone\AppData\Local\MisterHUB\WebView2"
        )));
        assert!(has_room(Path::new(
            r"E:\Tools\MisterHUB-0.1.1-portable\data\local\WebView2"
        )));
        // As long as the folder where Settings hung and forgot what it stored.
        let deep = format!(r"C:\{}\data\local\WebView2", "x".repeat(190));
        assert!(!has_room(Path::new(&deep)));
        // Counted as Windows does, not in bytes.
        let japanese = format!(r"C:\{}\data\local\WebView2", "あ".repeat(60));
        assert!(has_room(Path::new(&japanese)));
    }

    #[test]
    fn each_portable_copy_has_a_name_of_its_own() {
        let a = copy_name(Path::new(r"C:\one\data"));
        assert_eq!(a, copy_name(Path::new(r"c:\One\data")));
        assert_ne!(a, copy_name(Path::new(r"C:\two\data")));
        assert_eq!(a.len(), "portable-".len() + 8);
    }
}
