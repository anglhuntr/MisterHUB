//! Whether an app is using a microphone or a camera right now: what Windows' own "in use" icon
//! shows. Windows notes, per app, when it last started and stopped using each one; an app that
//! started and hasn't stopped is using it now. One that crashed never stopped, by that record, so
//! a desktop program also has to be running still.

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
                .is_some_and(|np| np.subkeys().iter().any(|exe| program_using(np.0, exe)))
        } else {
            using(root.0, &app).is_some()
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
                    if program_using(np.0, &exe) {
                        out.push(crate::foreground::program(file_of(&exe)));
                    }
                }
            } else if using(root.0, &app).is_some() {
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

/// The file name in a desktop program's record, a path with # for \:
/// `C:#Program Files#Zoom#bin#Zoom.exe`.
fn file_of(record: &str) -> &str {
    record.rsplit(['#', '\\']).next().unwrap_or(record)
}

/// Whether the desktop program under `parent\record` is using the device: it started to and
/// hasn't stopped, and has been running since.
fn program_using(parent: HKEY, record: &str) -> bool {
    using(parent, record).is_some_and(|since| crate::foreground::ran_at(file_of(record), since))
}

/// Since when the app under `parent\name` is using the device, if it started to and hasn't
/// stopped.
fn using(parent: HKEY, name: &str) -> Option<u64> {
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
    match (read(w!("LastUsedTimeStart")), read(w!("LastUsedTimeStop"))) {
        (Some(start), Some(0)) if start != 0 => Some(start),
        _ => None,
    }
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

    /// In a registry key of the test's own, so what Windows keeps isn't touched.
    #[test]
    fn a_program_that_crashed_isnt_using_it() {
        use windows::Win32::System::Registry::{
            HKEY_CURRENT_USER, REG_QWORD, RegDeleteTreeW, RegSetKeyValueW,
        };
        use windows::core::{HSTRING, w};
        let own = format!(r"Software\MisterHUB-test-{}", std::process::id());
        let me = std::env::current_exe().unwrap();
        let me = me.file_name().unwrap().to_str().unwrap().to_owned();
        let note = |record: &str, start: u64, stop: u64| unsafe {
            let sub = HSTRING::from(format!(r"{own}\{record}"));
            for (name, v) in [
                (w!("LastUsedTimeStart"), start),
                (w!("LastUsedTimeStop"), stop),
            ] {
                let v = (&raw const v).cast();
                RegSetKeyValueW(HKEY_CURRENT_USER, &sub, name, REG_QWORD.0, Some(v), 8)
                    .ok()
                    .unwrap();
            }
        };
        let far = u64::MAX / 4;
        let mine = format!("C:#x#{me}");
        note(&mine, far, 0);
        note("C:#x#stopped.exe", far, far);
        note("C:#x#no such program.exe", far, 0);
        let root = super::Key::open(HKEY_CURRENT_USER, &own).unwrap();
        assert!(super::program_using(root.0, &mine));
        assert!(!super::program_using(root.0, "C:#x#stopped.exe"));
        // It crashed: by its record it's still at it, but it doesn't run.
        assert!(super::using(root.0, "C:#x#no such program.exe").is_some());
        assert!(!super::program_using(root.0, "C:#x#no such program.exe"));
        // It crashed in 2001, and was started again since.
        note(&mine, 126_227_808_000_000_000, 0);
        assert!(!super::program_using(root.0, &mine));
        drop(root);
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(own.as_str()));
        }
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
