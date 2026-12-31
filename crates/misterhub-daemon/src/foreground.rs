//! Which app is in front: its exe and window title, for profiles that follow the app.

use anyhow::Context;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, TRUE, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW,
    TerminateProcess,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumChildWindows, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW,
    GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowTextW, GetWindowThreadProcessId,
    IsHungAppWindow, IsIconic, IsWindowVisible, MSG, PM_NOREMOVE, PeekMessageW, PostMessageW,
    SW_MINIMIZE, SW_RESTORE, SetForegroundWindow, ShowWindow, WM_CLOSE, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PWSTR};

/// A top-level window.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Window {
    /// File name of the program, e.g. `chrome.exe`; empty if Windows won't tell.
    pub exe: String,
    pub title: String,
    pub class: String,
    pub pid: u32,
}

impl Window {
    /// Windows that come to the front on the way to somewhere else (the taskbar, the Start
    /// menu, task switching), and MisterHUB's own: switching profiles for them would only
    /// flicker.
    pub fn is_passing(&self) -> bool {
        const CLASSES: &[&str] = &[
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "NotifyIconOverflowWindow",
            "TopLevelWindowForOverflowXamlIsland",
            "XamlExplorerHostIslandWindow",
            "MultitaskingViewFrame",
            "TaskListThumbnailWnd",
            "ForegroundStaging",
        ];
        const EXES: &[&str] = &[
            "startmenuexperiencehost.exe",
            "searchhost.exe",
            "searchapp.exe",
            "shellexperiencehost.exe",
            "lockapp.exe",
        ];
        self.pid == std::process::id()
            || CLASSES.contains(&self.class.as_str())
            || EXES.contains(&self.exe.to_ascii_lowercase().as_str())
    }

    /// The desktop itself, which File Explorer draws: asking it to close would bring up
    /// Windows' shut-down window.
    fn is_desktop(&self) -> bool {
        matches!(self.class.as_str(), "Progman" | "WorkerW")
    }
}

/// A program name as rules compare it: lower case, without .exe.
pub fn program(name: &str) -> String {
    let n = name.trim().to_lowercase();
    n.strip_suffix(".exe").unwrap_or(&n).to_owned()
}

/// The window in front, if any.
pub fn current() -> Option<Window> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        return None;
    }
    Some(describe(hwnd))
}

/// An app's window, brought to the front for a moment by [`borrow`].
pub struct Borrowed {
    previous: HWND,
    target: HWND,
    was_minimized: bool,
}

impl Borrowed {
    /// Put things back: the borrowed window down again if it was minimized, and the window
    /// that was in front back in front.
    pub fn give_back(self) {
        unsafe {
            if self.was_minimized {
                let _ = ShowWindow(self.target, SW_MINIMIZE);
            }
        }
        if !self.previous.is_invalid() && self.previous != self.target {
            focus(self.previous);
        }
    }
}

/// Bring the window of the app `rule` names to the front: of its windows, the one in front
/// most recently. `None` when it has no window open or Windows won't let it come forward.
pub fn borrow(rule: &crate::config::AppRule) -> Option<Borrowed> {
    let mut found: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut found as *mut Vec<HWND> as isize));
    }
    // EnumWindows lists windows from the front backwards.
    let target = found.into_iter().filter(|&h| is_app_window(h)).find(|&h| {
        let w = describe(h);
        rule.matches(&w.exe, &w.title)
    })?;
    // One that hangs would have MisterHUB wait for it.
    if unsafe { IsHungAppWindow(target).as_bool() } {
        return None;
    }
    let previous = unsafe { GetForegroundWindow() };
    let was_minimized = unsafe { IsIconic(target).as_bool() };
    if was_minimized {
        unsafe {
            let _ = ShowWindow(target, SW_RESTORE);
        }
    }
    if focus(target) {
        Some(Borrowed {
            previous,
            target,
            was_minimized,
        })
    } else {
        Borrowed {
            previous,
            target,
            was_minimized,
        }
        .give_back();
        None
    }
}

/// Close an app: the window in front (`None`), or every window of the one named. It's asked to,
/// as its close button does, so it can offer to save first; with `force` it's ended there and
/// then. How many windows that was.
pub fn close(app: Option<&crate::apps::Named>, force: bool) -> anyhow::Result<usize> {
    let windows: Vec<(HWND, Window)> = match app {
        None => {
            let h = unsafe { GetForegroundWindow() };
            if h.is_invalid() {
                Vec::new()
            } else {
                vec![(h, describe(h))]
            }
        }
        Some(app) => app_windows()
            .into_iter()
            .filter(|(_, w)| app.owns(w, |w| app_id(w.pid)))
            .collect(),
    };
    let mut closed = 0;
    let mut trouble = None;
    let mut ended = Vec::new();
    for (h, w) in windows {
        if w.is_passing() || w.is_desktop() {
            continue;
        }
        // Ending File Explorer would take the taskbar with it, and a frame isn't the app's own.
        let shared = ["explorer.exe", "applicationframehost.exe"]
            .iter()
            .any(|e| w.exe.eq_ignore_ascii_case(e));
        let done = if force && !shared && w.pid != 0 {
            if ended.contains(&w.pid) {
                continue;
            }
            ended.push(w.pid);
            end(w.pid)
        } else {
            unsafe { PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)) }
        };
        match done {
            Ok(()) => closed += 1,
            Err(e) => trouble = Some((w.exe, e)),
        }
    }
    match trouble {
        Some((exe, e)) if closed == 0 => {
            Err(e).with_context(|| format!("Windows didn't let MisterHUB close {exe}"))
        }
        _ => Ok(closed),
    }
}

fn end(pid: u32) -> windows::core::Result<()> {
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, false, pid)?;
        let done = TerminateProcess(h, 1);
        let _ = CloseHandle(h);
        done
    }
}

/// Which of `apps` have a window open.
pub fn open(apps: &[&crate::apps::Named]) -> Vec<bool> {
    let windows = app_windows();
    apps.iter()
        .map(|a| {
            windows
                .iter()
                .any(|(_, w)| !w.is_desktop() && a.owns(w, |w| app_id(w.pid)))
        })
        .collect()
}

/// Bring a window of `app` to the front: `None` when it has none, `Some(false)` when the one
/// whose turn it is hangs. With one of its windows in front already, it's the one that was used
/// longest ago: pressing again goes through them all.
pub fn raise(app: &crate::apps::Named) -> Option<bool> {
    let theirs: Vec<HWND> = app_windows()
        .into_iter()
        .filter(|(_, w)| !w.is_desktop() && app.owns(w, |w| app_id(w.pid)))
        .map(|(h, _)| h)
        .collect();
    let front = unsafe { GetForegroundWindow() };
    let &h = next_window(&theirs, &front)?;
    unsafe {
        if IsHungAppWindow(h).as_bool() {
            return Some(false);
        }
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
    }
    // Windows may only make its button on the taskbar blink, which shows where it is too.
    focus(h);
    Some(true)
}

/// Which of an app's windows, front-most first, comes to the front next.
fn next_window<'a, T: PartialEq>(theirs: &'a [T], front: &T) -> Option<&'a T> {
    if theirs.contains(front) {
        theirs.last()
    } else {
        theirs.first()
    }
}

fn app_windows() -> Vec<(HWND, Window)> {
    let mut found: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut found as *mut Vec<HWND> as isize));
    }
    found
        .into_iter()
        .filter(|&h| is_app_window(h))
        .map(|h| (h, describe(h)))
        .filter(|(_, w)| !w.is_passing())
        .collect()
}

/// The Start menu id of process `pid`'s app, for Store apps.
fn app_id(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        let r = GetApplicationUserModelId(h, &mut len, Some(PWSTR(buf.as_mut_ptr())));
        let _ = CloseHandle(h);
        // The length counts the NUL at the end.
        (r.is_ok() && len > 1).then(|| String::from_utf16_lossy(&buf[..len as usize - 1]))
    }
}

/// What [`started_by`] calls process `pid`, if it runs.
pub fn process_name(pid: u32) -> Option<String> {
    exe_name(pid)
}

/// The programs this one was started by, nearest first, and the window of the terminal they run
/// in, if any: for finding the window of a Claude Code session its hook runs for.
pub fn started_by() -> (Vec<crate::claude::Program>, Option<u64>) {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    // Started by one of these, a program stands on its own.
    const TOP: &[&str] = &["explorer.exe", "svchost.exe", "services.exe", "sihost.exe"];
    let mut all: std::collections::HashMap<u32, (u32, String)> = Default::default();
    unsafe {
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut e = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut more = Process32FirstW(snap, &mut e).is_ok();
            while more {
                let len = e.szExeFile.iter().position(|&c| c == 0);
                let name = &e.szExeFile[..len.unwrap_or(e.szExeFile.len())];
                let name = String::from_utf16_lossy(name);
                all.insert(e.th32ProcessID, (e.th32ParentProcessID, name));
                more = Process32NextW(snap, &mut e).is_ok();
            }
            let _ = CloseHandle(snap);
        }
    }
    let mut under = Vec::new();
    let mut child = std::process::id();
    while under.len() < 12
        && let Some((pid, _)) = all.get(&child)
        && let Some((_, exe)) = all.get(pid)
        && !TOP.iter().any(|t| t.eq_ignore_ascii_case(exe))
        // A parent that's gone may have left its number to a program started since.
        && matches!((started(*pid), started(child)), (Some(p), Some(c)) if p <= c)
    {
        under.push(crate::claude::Program {
            pid: *pid,
            exe: exe.clone(),
        });
        child = *pid;
    }
    (under, terminal())
}

/// The window of the terminal the program that started this one runs in. Windows Terminal gives
/// its programs a hidden window of their own, which belongs to the one on screen.
fn terminal() -> Option<u64> {
    use windows::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, FreeConsole, GetConsoleWindow,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GA_ROOTOWNER, GetAncestor};
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS).ok()?;
        let own = GetConsoleWindow();
        let shown = GetAncestor(own, GA_ROOTOWNER);
        let _ = FreeConsole();
        (!shown.is_invalid() && IsWindowVisible(shown).as_bool()).then_some(shown.0 as u64)
    }
}

/// Bring a Claude Code session's window to the front: its terminal's, when that's known, or that
/// of the nearest program it runs under, one with `name` in its title before others. Whether
/// there was one.
pub fn bring_forward(window: Option<u64>, under: &[crate::claude::Program], name: &str) -> bool {
    let all = app_windows();
    let terminal = window.and_then(|w| all.iter().find(|(h, _)| h.0 as u64 == w));
    let name = name.to_lowercase();
    let found = terminal.or_else(|| {
        under.iter().find_map(|p| {
            let theirs = || {
                let same = |w: &Window| w.pid == p.pid && w.exe.eq_ignore_ascii_case(&p.exe);
                all.iter().filter(move |(_, w)| same(w))
            };
            theirs()
                .find(|(_, w)| w.title.to_lowercase().contains(&name))
                .or_else(|| theirs().next())
        })
    });
    let Some(&(h, _)) = found else {
        return false;
    };
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
    }
    focus(h);
    // Windows may only make its button on the taskbar blink, which shows where it is too.
    true
}

/// Make `h` the window in front. Windows lets a program in the background do that only while
/// it shares the input of the program in front, so join it for the moment.
fn focus(h: HWND) -> bool {
    unsafe {
        // A thread has an input queue only once it has looked for messages.
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let front = GetForegroundWindow();
        let theirs = GetWindowThreadProcessId(front, None);
        let mine = GetCurrentThreadId();
        // Tied to one that hangs, this thread would hang with it.
        if IsHungAppWindow(h).as_bool() {
            return false;
        }
        let joined = theirs != 0
            && theirs != mine
            && !IsHungAppWindow(front).as_bool()
            && AttachThreadInput(mine, theirs, true).as_bool();
        let _ = BringWindowToTop(h);
        let _ = SetForegroundWindow(h);
        if joined {
            let _ = AttachThreadInput(mine, theirs, false);
        }
        GetForegroundWindow() == h
    }
}

/// An app window (see [`is_app_window`]) titled `title` of a program with file name `exe`,
/// front-most first. Hidden windows don't count: the service's own is titled MisterHUB too.
pub fn find(exe: &str, title: &str) -> Option<HWND> {
    let mut found: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut found as *mut Vec<HWND> as isize));
    }
    found.into_iter().find(|&h| {
        if text(h) != title || !is_app_window(h) {
            return false;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        exe_name(pid).is_some_and(|e| e.eq_ignore_ascii_case(exe))
    })
}

/// Visible app windows, for suggestions in the settings window.
pub fn open_windows() -> Vec<Window> {
    let mut found: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut found as *mut Vec<HWND> as isize));
    }
    found
        .into_iter()
        .filter(|&h| is_app_window(h))
        .map(describe)
        .filter(|w| !w.title.is_empty() && !w.is_passing())
        .collect()
}

unsafe extern "system" fn collect(hwnd: HWND, out: LPARAM) -> BOOL {
    let list = unsafe { &mut *(out.0 as *mut Vec<HWND>) };
    list.push(hwnd);
    TRUE
}

/// Shown on the taskbar, more or less: visible, not cloaked, no owner, not a tool window.
fn is_app_window(h: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(h).as_bool() {
            return false;
        }
        if GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
            return false;
        }
        if GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
            return false;
        }
        let mut cloaked = 0u32;
        let r = DwmGetWindowAttribute(
            h,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        );
        !(r.is_ok() && cloaked != 0)
    }
}

fn describe(hwnd: HWND) -> Window {
    let class = class_name(hwnd);
    let title = text(hwnd);
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let mut exe = exe_name(pid).unwrap_or_default();
    // Store apps sit inside a frame owned by ApplicationFrameHost; the app is a child window.
    if exe.eq_ignore_ascii_case("ApplicationFrameHost.exe")
        && let Some(inner) = inner_app(hwnd, pid)
    {
        pid = inner;
        exe = exe_name(inner).unwrap_or(exe);
    }
    Window {
        exe,
        title,
        class,
        pid,
    }
}

fn inner_app(frame: HWND, frame_pid: u32) -> Option<u32> {
    struct Search {
        frame_pid: u32,
        found: Option<u32>,
    }
    unsafe extern "system" fn visit(child: HWND, data: LPARAM) -> BOOL {
        let s = unsafe { &mut *(data.0 as *mut Search) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(child, Some(&mut pid)) };
        if pid != 0 && pid != s.frame_pid {
            s.found = Some(pid);
            return BOOL(0);
        }
        TRUE
    }
    let mut s = Search {
        frame_pid,
        found: None,
    };
    unsafe {
        let _ = EnumChildWindows(
            Some(frame),
            Some(visit),
            LPARAM(&mut s as *mut Search as isize),
        );
    }
    s.found
}

/// File name of process pid's program, e.g. chrome.exe.
pub fn exe_name(pid: u32) -> Option<String> {
    // An app running as administrator may not let one that isn't open it; Windows' list of
    // processes still has its name.
    exe_by_opening(pid).or_else(|| exe_from_list(pid))
}

fn exe_by_opening(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let r =
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        r.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        Some(path.rsplit(['\\', '/']).next().unwrap_or(&path).to_owned())
    }
}

fn exe_from_list(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    in_list(|id, _| id == pid)
}

/// Whether a program of this file name is running, with or without a window.
pub fn is_running(exe: &str) -> bool {
    in_list(|_, name| name.eq_ignore_ascii_case(exe)).is_some()
}

/// Whether a program with file name `exe` that runs now was already running at `when` (a time as
/// Windows' files and registry have it). One that won't say since when it runs counts.
pub fn ran_at(exe: &str, when: u64) -> bool {
    in_list(|pid, name| {
        name.eq_ignore_ascii_case(exe)
            && started(pid).is_none_or(|t| t <= when.saturating_add(CLOCK_SLACK))
    })
    .is_some()
}

/// How far the clock may have been put back since a program started: 10 s, in 100 ns.
const CLOCK_SLACK: u64 = 10 * 10_000_000;

/// When the program `pid` started.
fn started(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetProcessTimes;
    let [mut made, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let got = GetProcessTimes(p, &mut made, &mut ended, &mut kernel, &mut user);
        let _ = CloseHandle(p);
        got.ok()?;
    }
    Some(u64::from(made.dwHighDateTime) << 32 | u64::from(made.dwLowDateTime))
}

/// The file name of the first running program that `wanted` (its pid and file name) picks.
fn in_list(wanted: impl Fn(u32, &str) -> bool) -> Option<String> {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = None;
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            let n = e
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..n]);
            if wanted(e.th32ProcessID, &name) {
                found = Some(name);
                break;
            }
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
        found.filter(|n| !n.is_empty())
    }
}

fn text(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressing_again_goes_through_an_apps_windows() {
        // Front-most first, as Windows lists them.
        assert_eq!(next_window(&[2, 3, 4], &1), Some(&2), "behind another app");
        assert_eq!(next_window(&[2, 3, 4], &2), Some(&4), "in front already");
        assert_eq!(next_window(&[2], &2), Some(&2));
        assert_eq!(next_window::<i32>(&[], &2), None);
    }

    #[test]
    fn the_process_list_names_programs_too() {
        let me = std::process::id();
        let opened = exe_by_opening(me).unwrap();
        assert_eq!(exe_from_list(me).unwrap(), opened);
        assert!(is_running(&opened.to_uppercase()));
        assert!(!is_running("no such program.exe"));
        // This program runs since a moment ago, not since 2001.
        assert!(ran_at(&opened, u64::MAX));
        let year_2001 = 126_227_808_000_000_000;
        assert!(!ran_at(&opened, year_2001));
        assert!(!ran_at("no such program.exe", u64::MAX));
        assert!(exe_from_list(0).is_none());
    }

    /// Closes a window of its own making, when asked for (`MISTERHUB_CLOSE=1`).
    #[test]
    fn a_real_window_closes() {
        if std::env::var_os("MISTERHUB_CLOSE").is_none() {
            return;
        }
        for force in [false, true] {
            let title = format!("MisterHUB close test {} {force}", std::process::id());
            // Asked to close, it leaves with 7; ended, it can't.
            let script = format!(
                "Add-Type -AssemblyName System.Windows.Forms; \
                 $f = New-Object Windows.Forms.Form; $f.Text = '{title}'; \
                 [void]$f.ShowDialog(); exit 7"
            );
            let mut child = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-Command", &script])
                .spawn()
                .unwrap();
            let app = crate::apps::named(&format!("powershell: {title}"));
            let wait = |what: &mut dyn FnMut() -> bool| {
                let from = std::time::Instant::now();
                while !what() {
                    assert!(from.elapsed().as_secs() < 20, "waited too long");
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            };
            wait(&mut || open(&[&app]) == [true]);
            assert_eq!(close(Some(&app), force).unwrap(), 1);
            let mut code = None;
            wait(&mut || {
                code = child.try_wait().unwrap().and_then(|s| s.code());
                code.is_some()
            });
            assert_eq!(code, Some(if force { 1 } else { 7 }));
            assert_eq!(open(&[&app]), [false]);
            assert_eq!(close(Some(&app), force).unwrap(), 0);
        }
    }
}
