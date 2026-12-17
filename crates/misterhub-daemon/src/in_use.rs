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
    }
}
