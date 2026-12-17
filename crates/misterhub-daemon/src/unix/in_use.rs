//! Whether an app is using a microphone or a camera right now. Windows keeps a record of it;
//! macOS and Linux don't offer one to MisterHUB, so nothing reads as in use there yet.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Device {
    Microphone,
    Camera,
}

/// Whether any app is using `device` now.
pub fn now(_device: Device) -> bool {
    false
}

/// The apps using a microphone or camera now.
pub fn apps() -> Vec<String> {
    Vec::new()
}

/// Whether program `exe` (as an app rule names it) is `name` from [`apps`].
pub fn same_app(exe: &str, name: &str) -> bool {
    exe.eq_ignore_ascii_case(name)
}
