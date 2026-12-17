//! Which app is in front, for profiles that follow the app.
//!
//! macOS: the frontmost app as the Dock knows it, by its program's name (`Safari`,
//! `Google Chrome`). Window titles need a permission MisterHUB doesn't ask for, so a rule on a
//! title doesn't match there yet.
//!
//! Linux: the active window on X11 (`_NET_ACTIVE_WINDOW`), its title and its process's program.
//! Wayland gives no app a way to know, so nothing is in front there.

/// A top-level window, or on macOS an app.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Window {
    /// File name of the program, e.g. `firefox`; empty if the system won't tell.
    pub exe: String,
    pub title: String,
    /// The app's bundle identifier on macOS, the window's class on Linux.
    pub class: String,
    pub pid: u32,
}

impl Window {
    /// Windows that come to the front on the way to somewhere else, and MisterHUB's own:
    /// switching profiles for them would only flicker.
    pub fn is_passing(&self) -> bool {
        const PASSING: &[&str] = &[
            "com.apple.dock",
            "com.apple.loginwindow",
            "com.apple.notificationcenterui",
            "com.apple.Spotlight",
        ];
        self.pid == std::process::id() || PASSING.contains(&self.class.as_str())
    }
}

/// A program name as rules compare it: lower case, without .exe.
pub fn program(name: &str) -> String {
    let n = name.trim().to_lowercase();
    n.strip_suffix(".exe").unwrap_or(&n).to_owned()
}

/// An app's window, brought to the front for a moment by [`borrow`]. Not done on macOS or Linux
/// yet: [`borrow`] finds none.
pub struct Borrowed;

impl Borrowed {
    pub fn give_back(self) {}
}

/// Bring the window of the app `rule` names to the front. Not done on macOS or Linux yet.
pub fn borrow(_rule: &crate::config::AppRule) -> Option<Borrowed> {
    None
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};

    use super::Window;

    fn describe(app: &NSRunningApplication) -> Window {
        let exe = app
            .executableURL()
            .and_then(|u| u.lastPathComponent())
            .map(|s| s.to_string())
            .unwrap_or_default();
        Window {
            exe,
            title: app
                .localizedName()
                .map(|s| s.to_string())
                .unwrap_or_default(),
            class: app
                .bundleIdentifier()
                .map(|s| s.to_string())
                .unwrap_or_default(),
            pid: u32::try_from(app.processIdentifier()).unwrap_or(0),
        }
    }

    pub fn current() -> Option<Window> {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        Some(describe(&app))
    }

    pub fn open_windows() -> Vec<Window> {
        NSWorkspace::sharedWorkspace()
            .runningApplications()
            .iter()
            .filter(|a| a.activationPolicy() == NSApplicationActivationPolicy::Regular)
            .map(|a| describe(&a))
            .filter(|w| !w.exe.is_empty() && !w.is_passing())
            .collect()
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::sync::Mutex;

    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt, Window as XWindow};
    use x11rb::rust_connection::RustConnection;

    use super::Window;

    struct X {
        conn: RustConnection,
        root: XWindow,
        active: Atom,
        pid: Atom,
        name: Atom,
        utf8: Atom,
        clients: Atom,
    }

    /// The connection to the X server, made once; `None` without one (Wayland, no display).
    static X: Mutex<Option<Option<X>>> = Mutex::new(None);

    fn connect() -> Option<X> {
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        let atom = |name: &[u8]| -> Option<Atom> {
            Some(conn.intern_atom(false, name).ok()?.reply().ok()?.atom)
        };
        Some(X {
            active: atom(b"_NET_ACTIVE_WINDOW")?,
            pid: atom(b"_NET_WM_PID")?,
            name: atom(b"_NET_WM_NAME")?,
            utf8: atom(b"UTF8_STRING")?,
            clients: atom(b"_NET_CLIENT_LIST")?,
            root,
            conn,
        })
    }

    fn with_x<T>(f: impl FnOnce(&X) -> Option<T>) -> Option<T> {
        let mut x = X.lock().unwrap_or_else(|e| e.into_inner());
        if x.is_none() {
            *x = Some(connect());
        }
        f(x.as_ref()?.as_ref()?)
    }

    fn windows_of(x: &X, window: XWindow, prop: Atom) -> Vec<XWindow> {
        x.conn
            .get_property(false, window, prop, AtomEnum::WINDOW, 0, 1024)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(Iterator::collect))
            .unwrap_or_default()
    }

    fn describe(x: &X, w: XWindow) -> Window {
        let pid = x
            .conn
            .get_property(false, w, x.pid, AtomEnum::CARDINAL, 0, 1)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().and_then(|mut v| v.next()))
            .unwrap_or(0);
        let title = x
            .conn
            .get_property(false, w, x.name, x.utf8, 0, 1024)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.value).into_owned())
            .unwrap_or_default();
        let class = x
            .conn
            .get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| {
                // Instance and class, each ending in a NUL: the class is the second.
                let parts: Vec<&[u8]> = r.value.split(|&b| b == 0).collect();
                String::from_utf8_lossy(parts.get(1).copied().unwrap_or_default()).into_owned()
            })
            .unwrap_or_default();
        let exe = (pid != 0)
            .then(|| exe_name(pid))
            .flatten()
            .unwrap_or_default();
        Window {
            exe,
            title,
            class,
            pid,
        }
    }

    /// File name of process pid's program.
    pub fn exe_name(pid: u32) -> Option<String> {
        let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
        Some(path.file_name()?.to_string_lossy().into_owned())
    }

    pub fn current() -> Option<Window> {
        with_x(|x| {
            let w = *windows_of(x, x.root, x.active).first()?;
            (w != 0).then(|| describe(x, w))
        })
    }

    pub fn open_windows() -> Vec<Window> {
        with_x(|x| {
            Some(
                windows_of(x, x.root, x.clients)
                    .into_iter()
                    .map(|w| describe(x, w))
                    .filter(|w| !w.title.is_empty() && !w.is_passing())
                    .collect(),
            )
        })
        .unwrap_or_default()
    }
}

/// The window (on macOS the app) in front, if any.
pub fn current() -> Option<Window> {
    imp::current()
}

/// Apps with a window open, for suggestions in the settings window.
pub fn open_windows() -> Vec<Window> {
    imp::open_windows()
}

/// File name of process pid's program.
#[cfg(not(target_os = "macos"))]
pub fn exe_name(pid: u32) -> Option<String> {
    imp::exe_name(pid)
}

/// File name of process pid's program.
#[cfg(target_os = "macos")]
pub fn exe_name(pid: u32) -> Option<String> {
    let pid = libc::pid_t::try_from(pid).ok()?;
    objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?
        .executableURL()?
        .lastPathComponent()
        .map(|s| s.to_string())
}
