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

/// Close an app: the one in front (`None`), or every window of the one named. It's asked to, so
/// it can offer to save first; with `force` it's ended there and then. How many that was.
pub fn close(app: Option<&crate::apps::Named>, force: bool) -> anyhow::Result<usize> {
    let ours = |w: &Window| match app {
        Some(app) => app.owns(w, |_| None),
        None => true,
    };
    Ok(imp::close(app.is_none(), &ours, force))
}

/// Bring a window of `_app` to the front, whether there was one: only on Windows.
pub fn raise(_app: &crate::apps::Named) -> Option<bool> {
    None
}

/// Which of `apps` have a window open.
pub fn open(apps: &[&crate::apps::Named]) -> Vec<bool> {
    let windows = open_windows();
    apps.iter()
        .map(|a| windows.iter().any(|w| a.owns(w, |_| None)))
        .collect()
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

    /// Quit the app in front, or the apps `ours` picks. The Finder stays: it's the desktop.
    pub fn close(front: bool, ours: &dyn Fn(&Window) -> bool, force: bool) -> usize {
        let space = NSWorkspace::sharedWorkspace();
        let quit = |a: &NSRunningApplication| {
            let w = describe(a);
            if w.is_passing() || w.class == "com.apple.finder" || !ours(&w) {
                return false;
            }
            if force {
                a.forceTerminate()
            } else {
                a.terminate()
            }
        };
        if front {
            return usize::from(space.frontmostApplication().is_some_and(|a| quit(&a)));
        }
        space
            .runningApplications()
            .iter()
            .filter(|a| a.activationPolicy() == NSApplicationActivationPolicy::Regular)
            .filter(|a| quit(a))
            .count()
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        Atom, AtomEnum, ClientMessageEvent, ConnectionExt, EventMask, Window as XWindow,
    };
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
        close: Atom,
    }

    /// The connection to the X server, `None` without one (Wayland, no display), and when it was
    /// last tried.
    static X: Mutex<(Option<X>, Option<Instant>)> = Mutex::new((None, None));
    /// How often it's tried: the desktop may start after MisterHUB does, or anew.
    const AGAIN: Duration = Duration::from_secs(15);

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
            close: atom(b"_NET_CLOSE_WINDOW")?,
            root,
            conn,
        })
    }

    fn with_x<T>(f: impl FnOnce(&X) -> Option<T>) -> Option<T> {
        let mut g = X.lock().unwrap_or_else(|e| e.into_inner());
        let (x, tried) = &mut *g;
        // Any question does to see that there's still someone to answer.
        if (x.as_ref()).is_some_and(|x| {
            let asked = x.conn.get_input_focus().ok();
            asked.and_then(|c| c.reply().ok()).is_none()
        }) {
            *x = None;
        }
        if x.is_none() && tried.is_none_or(|t| t.elapsed() >= AGAIN) {
            *tried = Some(Instant::now());
            *x = connect();
        }
        f(x.as_ref()?)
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

    /// Close the window in front, or the windows `ours` picks.
    pub fn close(front: bool, ours: &dyn Fn(&Window) -> bool, force: bool) -> usize {
        with_x(|x| {
            let list = if front { x.active } else { x.clients };
            let mut closed = 0;
            for w in windows_of(x, x.root, list) {
                let seen = describe(x, w);
                if w == 0 || seen.is_passing() || !ours(&seen) {
                    continue;
                }
                let pid = libc::pid_t::try_from(seen.pid).unwrap_or(0);
                let done = if force && pid > 1 {
                    // SAFETY: kill takes any process id; this one is a window's.
                    unsafe { libc::kill(pid, libc::SIGKILL) == 0 }
                } else {
                    // Ask the window manager to, as a taskbar does (the 2 says who's asking).
                    let ask = ClientMessageEvent::new(32, w, x.close, [0u32, 2, 0, 0, 0]);
                    let to = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
                    x.conn.send_event(false, x.root, to, ask).is_ok()
                };
                closed += usize::from(done);
            }
            let _ = x.conn.flush();
            Some(closed)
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

/// The programs this one was started by, and the window of their terminal. Not looked for on
/// macOS or Linux yet.
pub fn started_by() -> (Vec<crate::claude::Program>, Option<u64>) {
    // Claude Code runs the hook itself, with nothing in between: anything else is left out, as a
    // shell that's gone in a moment would look like a session that ended.
    let pid = std::os::unix::process::parent_id();
    let exe = process_name(pid).filter(|n| matches!(n.as_str(), "claude" | "node"));
    let under = exe.map(|exe| crate::claude::Program { pid, exe });
    (under.into_iter().collect(), None)
}

/// The name process `pid` goes by, if it runs: what it was started as, where [`exe_name`] is the
/// file that is.
#[cfg(not(target_os = "macos"))]
pub fn process_name(pid: u32) -> Option<String> {
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(name.trim_end().to_owned())
}

/// The name process `pid` goes by, if it runs.
#[cfg(target_os = "macos")]
pub fn process_name(pid: u32) -> Option<String> {
    let pid = libc::pid_t::try_from(pid).ok()?;
    let mut buf = [0u8; 256];
    // SAFETY: it writes no more than the size it's given.
    let n = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    let n = usize::try_from(n).ok().filter(|n| *n > 0)?;
    Some(String::from_utf8_lossy(&buf[..n.min(buf.len())]).into_owned())
}

/// Bring a Claude Code session's window to the front. Not done on macOS or Linux yet.
pub fn bring_forward(_window: Option<u64>, _under: &[crate::claude::Program], _name: &str) -> bool {
    false
}

/// Whether a program of this name is running. Only asked about Cooler Master's own app, which
/// isn't looked for here.
pub fn is_running(_exe: &str) -> bool {
    false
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
