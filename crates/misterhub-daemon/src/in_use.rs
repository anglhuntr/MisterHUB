//! Whether an app is using a microphone or a camera right now: what Windows' own "in use" icon
//! shows. Windows notes, per app, when it last started and stopped using each one; an app that
//! started and hasn't stopped is using it now.

use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_QWORD, RegCloseKey, RegEnumKeyExW, RegGetValueW,
    RegOpenKeyExW,
};
use windows::core::{HSTRING, PWSTR, w};

const STORE: &str =
    r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Device {
    Microphone,
    Camera,
}

/// Whether any app is using `device` now.
pub fn now(device: Device) -> bool {
    let name = match device {
        Device::Microphone => "microphone",
        Device::Camera => "webcam",
    };
    let Some(root) = Key::open(HKEY_CURRENT_USER, &format!(r"{STORE}\{name}")) else {
        return false;
    };
    // Apps from the Store have a key each; other programs are under NonPackaged.
    root.subkeys().into_iter().any(|app| {
        if app == "NonPackaged" {
            Key::open(root.0, &app)
                .is_some_and(|np| np.subkeys().iter().any(|exe| using(np.0, exe)))
        } else {
            using(root.0, &app)
        }
    })
}

/// The apps using a microphone or camera now: program names (lower case, without `.exe`) for
/// desktop programs, lower-case package names (`msteams_8wekyb3d8bbwe`) for Store apps.
pub fn apps() -> Vec<String> {
    let mut out = Vec::new();
    for name in ["microphone", "webcam"] {
        let Some(root) = Key::open(HKEY_CURRENT_USER, &format!(r"{STORE}\{name}")) else {
            continue;
        };
        for app in root.subkeys() {
            if app == "NonPackaged" {
                let Some(np) = Key::open(root.0, &app) else {
                    continue;
                };
                for exe in np.subkeys() {
                    if using(np.0, &exe) {
                        // A path with # for \: C:#Program Files#Zoom#bin#Zoom.exe.
                        let file = exe.rsplit(['#', '\\']).next().unwrap_or(&exe);
                        out.push(crate::foreground::program(file));
                    }
                }
            } else if using(root.0, &app) {
                out.push(app.to_lowercase());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Whether program `exe` (as an app rule names it) is `name` from [`apps`]. A Store app is
/// known by its package, which is the program's name give or take punctuation: `ms-teams`
/// is in the package `MSTeams_8wekyb3d8bbwe`.
pub fn same_app(exe: &str, name: &str) -> bool {
    if exe.eq_ignore_ascii_case(name) {
        return true;
    }
    let plain = |s: &str| -> String {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect()
    };
    match name.split_once('_') {
        Some((package, _)) => !plain(exe).is_empty() && plain(package) == plain(exe),
        None => false,
    }
}

/// Whether the app under `parent\name` started using the device and hasn't stopped.
fn using(parent: HKEY, name: &str) -> bool {
    let read = |value: windows::core::PCWSTR| -> Option<u64> {
        let mut v = 0u64;
        let mut len = 8u32;
        unsafe {
            RegGetValueW(
                parent,
                &HSTRING::from(name),
                value,
                RRF_RT_REG_QWORD,
                None,
                Some((&mut v as *mut u64).cast()),
                Some(&mut len),
            )
        }
        .is_ok()
        .then_some(v)
    };
    matches!(
        (read(w!("LastUsedTimeStart")), read(w!("LastUsedTimeStop"))),
        (Some(start), Some(0)) if start != 0
    )
}

/// An open registry key, closed when dropped.
struct Key(HKEY);

impl Key {
    fn open(parent: HKEY, path: &str) -> Option<Self> {
        let mut k = HKEY::default();
        unsafe { RegOpenKeyExW(parent, &HSTRING::from(path), None, KEY_READ, &mut k) }
            .is_ok()
            .then_some(Key(k))
    }

    fn subkeys(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut buf = [0u16; 512];
        for i in 0.. {
            let mut len = buf.len() as u32;
            let r = unsafe {
                RegEnumKeyExW(
                    self.0,
                    i,
                    Some(PWSTR(buf.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if r.is_err() {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        out
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_without_failing() {
        // Whatever is in use, reading Windows' record of it must not panic.
        let _ = super::now(super::Device::Microphone);
        let _ = super::now(super::Device::Camera);
        let _ = super::apps();
    }

    #[test]
    fn store_apps_are_known_by_their_package() {
        assert!(super::same_app("zoom", "zoom"));
        assert!(super::same_app("ms-teams", "msteams_8wekyb3d8bbwe"));
        assert!(!super::same_app("teams", "msteams_8wekyb3d8bbwe"));
        assert!(!super::same_app("zoom", "zoomx"));
        assert!(!super::same_app("", "_x"));
    }
}
