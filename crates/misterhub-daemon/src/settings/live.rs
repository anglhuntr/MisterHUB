//! What the settings window's picture of the hub shows as it happens: the live readings keys
//! and the dial show (the time, volumes, loads, what's playing), and the controls pressed or
//! turned on the hub.
//!
//! Readings are taken here, in the settings window's own process. Presses come from the
//! service, which owns the modules, so only one process ever talks to them: it passes them on
//! through a named pipe that only this Windows user, in this session, can open.

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use misterhub_proto::input::{Dir, Event};

use serde_json::{Value as Json, json};
use tao::event_loop::EventLoopProxy;

use super::UserEvent;
use crate::config::Live;
use crate::foreground;
use crate::gestures::Control;
use crate::live::Sampler;
use crate::log;
use crate::volume::Volume;

/// Start sending readings and presses to the page.
pub(super) fn start(proxy: &EventLoopProxy<UserEvent>) {
    let p = proxy.clone();
    let _ = std::thread::Builder::new()
        .name("settings-live".into())
        .spawn(move || readings(p));
    let p = proxy.clone();
    let _ = std::thread::Builder::new()
        .name("settings-input".into())
        .spawn(move || presses(p));
}

/// The cover of what's playing, as a JPEG, for the page's `/cover`.
static COVER: Mutex<Option<Vec<u8>>> = Mutex::new(None);
/// The same cover, for drawing it on a key.
static COVER_PICTURE: Mutex<Option<Arc<image::RgbImage>>> = Mutex::new(None);

pub(super) fn cover() -> Option<Vec<u8>> {
    COVER.lock().ok()?.clone()
}

pub(super) fn cover_picture() -> Option<Arc<image::RgbImage>> {
    COVER_PICTURE.lock().ok()?.clone()
}

/// Twice a second, every reading, as the service would show it.
fn readings(proxy: EventLoopProxy<UserEvent>) {
    let sampler = Sampler::start();
    sampler.want([Live::Gpu, Live::NowPlaying, Live::NetDown, Live::Disk]);
    let volume = Volume::new().ok();
    // The app in front before the settings window came forward.
    let mut front: Option<String> = None;
    let mut cover_of: Option<u64> = None;
    loop {
        if let Some(w) = foreground::current()
            && !w.is_passing()
            && !w.exe.is_empty()
        {
            front = Some(w.exe);
        }
        let s = sampler.get();
        // A new track: keep its cover for the page to fetch.
        let track = s
            .media
            .as_ref()
            .filter(|m| m.cover.is_some())
            .map(|m| m.track);
        if track != cover_of {
            cover_of = track;
            let jpeg = s
                .media
                .as_ref()
                .and_then(|m| m.cover.as_ref())
                .and_then(|c| {
                    misterhub_device::imaging::to_jpeg(
                        &image::DynamicImage::ImageRgb8((**c).clone()),
                        (144, 144),
                        85,
                    )
                    .ok()
                });
            if let Ok(mut slot) = COVER.lock() {
                *slot = jpeg;
            }
            if let Ok(mut slot) = COVER_PICTURE.lock() {
                *slot = s.media.as_ref().and_then(|m| m.cover.clone());
            }
        }
        let level = |v: Option<(u8, bool)>| match v {
            Some((level, muted)) => json!({ "level": level, "muted": muted }),
            None => Json::Null,
        };
        let master = volume.as_ref().and_then(|v| v.get().ok());
        let mic = volume.as_ref().and_then(|v| v.mic_get().ok());
        let app = match (&volume, &front) {
            (Some(v), Some(exe)) => v.app_get(exe).ok().flatten(),
            _ => None,
        };
        let msg = json!({
            "clock": {
                "time": s.time,
                "key": format!("{} {}", s.weekday, s.day),
                "dial": format!("{}, {}", s.weekday, s.month_day),
            },
            "volume": level(master),
            "mic": level(mic),
            "app_volume": {
                "app": front.as_deref().map(crate::service::app_name),
                "reading": level(app),
            },
            "cpu": s.cpu,
            "ram": s.ram,
            "gpu": s.gpu,
            "disk": s.disk,
            // As a number and its unit, ready to show.
            "net_down": s.net.map(|(down, _)| crate::live::rate(down)),
            "net_up": s.net.map(|(_, up)| crate::live::rate(up)),
            "battery": s.battery.map(|b| json!({ "level": b.level, "charging": b.charging })),
            // How each went, for the keys that show it as a graph.
            "was": { "cpu": s.cpu_was, "ram": s.ram_was, "gpu": s.gpu_was, "disk": s.disk_was },
            "now_playing": s.media.as_ref().map(|m| json!({
                "title": m.title, "artist": m.artist, "playing": m.playing,
                "cover": cover_of.filter(|&t| t == m.track),
            })),
        });
        if proxy.send_event(UserEvent::Live(msg)).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Each press, release and turn on the hub, as MisterHUB passes them on: one JSON line each
/// through its pipe (see [`Watchers`]). The window never reads the modules itself. When
/// MisterHUB isn't running, or stops, the window tries again every couple of seconds.
fn presses(proxy: EventLoopProxy<UserEvent>) {
    use std::io::{BufRead, BufReader};
    let Some(name) = pipe::name() else {
        return log!("settings: no pipe for presses");
    };
    loop {
        if let Some(from) = pipe::open(&name) {
            for line in BufReader::new(from).lines() {
                let Ok(line) = line else { break };
                let Ok(msg) = serde_json::from_str::<Json>(&line) else {
                    continue;
                };
                if let Some(t) = msg["t"].as_str()
                    && KEPT.contains(&t)
                {
                    // Kept for the page to ask for: this comes as soon as the window connects,
                    // which can be before the page is there to hear it.
                    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
                    said.insert(t.to_owned(), msg.clone());
                }
                if msg["t"] == "quit" {
                    // MisterHUB is quitting: the page saves what it can and closes. Should it
                    // not manage to, the window goes anyway.
                    std::thread::spawn(|| {
                        std::thread::sleep(Duration::from_secs(4));
                        log!("settings: closing with MisterHUB");
                        std::process::exit(0);
                    });
                }
                if proxy.send_event(UserEvent::Input(msg)).is_err() {
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// What MisterHUB says that holds until it says otherwise, and a window that opens later is to
/// know too: its profile and why it's on that one, what's up with it, and what last didn't work.
const KEPT: [&str; 4] = ["profile", "notice", "why", "failed"];

/// The last message of each of those kinds.
static SAID: Mutex<BTreeMap<String, Json>> = Mutex::new(BTreeMap::new());

/// Those messages, for the page when it loads.
pub fn said() -> Vec<Json> {
    let said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    said.values().cloned().collect()
}

/// Windows that have connected and wait for the writing thread to take them on.
type Pipes = Arc<Mutex<Vec<std::fs::File>>>;

/// What the writing thread is given: a line for every window, or the word that it's the last
/// one, to be answered once they have it.
enum Line {
    Say(String),
    Last(String, Sender<()>),
}

/// How many lines wait for a window that doesn't listen; after that, news is left out.
const WAITING: usize = 1000;
/// How long quitting waits for the windows to be told.
const QUIT_WAIT: Duration = Duration::from_millis(500);

/// The settings windows listening, and the pipes the service passes presses on to them
/// through. Writing happens on a thread of its own, so a window that stops listening never holds
/// up the hub.
#[derive(Clone)]
pub struct Watchers {
    lines: SyncSender<Line>,
    /// Whether any window listens.
    heard: Arc<AtomicBool>,
    /// The last message of each kind that a window that opens later is to have: the profile the
    /// hub is on, and those of [`KEPT`].
    hello: Hello,
}

type Hello = Arc<Mutex<BTreeMap<&'static str, Json>>>;

/// How long what didn't work is worth telling a window that opens later.
const RECENT: Duration = Duration::from_secs(120);

/// The lines a window that opens now is told first.
fn greeting(hello: &Hello) -> Vec<String> {
    let hello = hello.lock().unwrap_or_else(|e| e.into_inner());
    let old = |m: &Json| {
        let at = m["at"].as_u64().unwrap_or(0);
        m["t"] == "failed" && seconds_now().saturating_sub(at) > RECENT.as_secs()
    };
    hello
        .values()
        .filter(|m| !old(m))
        .map(Json::to_string)
        .collect()
}

/// Seconds since 1970.
fn seconds_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Watchers {
    /// Start listening for settings windows. What they ask for (such as `{"t": "show",
    /// "profile": ...}`) goes to `requests`.
    pub fn new(requests: impl Fn(Json) + Send + 'static) -> Self {
        let pipes: Pipes = Arc::default();
        let hello: Hello = Arc::default();
        let (to, first) = (pipes.clone(), hello.clone());
        let _ = std::thread::Builder::new()
            .name("settings-pipe".into())
            .spawn(move || pipe::serve(&to, &|| greeting(&first)));
        let _ = std::thread::Builder::new()
            .name("settings-requests".into())
            .spawn(move || pipe::serve_requests(&requests));
        let (lines, rx) = mpsc::sync_channel::<Line>(WAITING);
        let heard = Arc::new(AtomicBool::new(false));
        let listening = heard.clone();
        let _ = std::thread::Builder::new()
            .name("settings-watchers".into())
            .spawn(move || {
                // The windows are this thread's own: writing to one that hangs waits, and
                // nothing else may wait with it.
                let mut windows = Vec::new();
                loop {
                    let line = rx.recv_timeout(Duration::from_millis(250));
                    windows.append(&mut pipes.lock().unwrap_or_else(|e| e.into_inner()));
                    let mut say = |line: &str| {
                        // A window that has closed is let go.
                        windows.retain_mut(|p: &mut std::fs::File| {
                            writeln!(p, "{line}").and_then(|()| p.flush()).is_ok()
                        });
                    };
                    match line {
                        Ok(Line::Say(line)) => say(&line),
                        Ok(Line::Last(line, told)) => {
                            say(&line);
                            windows.clear();
                            let _ = told.send(());
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                    listening.store(!windows.is_empty(), Ordering::SeqCst);
                }
            });
        Self {
            lines,
            heard,
            hello,
        }
    }

    /// Something the windows should say about the hub, or None when it no longer applies.
    pub fn notice(&self, text: Option<&'static str>) {
        self.keep("notice", json!({ "t": "notice", "text": text }));
    }

    /// Why the hub is on its profile, as the service's status says.
    pub fn why(&self, why: &Json) {
        self.keep("why", json!({ "t": "why", "why": why }));
    }

    /// What `by` asked for (or a turn or a slider, without one) didn't work, and why.
    pub fn failed(&self, by: Option<Control>, why: &str) {
        let key = by.and_then(|c| match c {
            Control::Key(k) => Some(k),
            _ => None,
        });
        let msg = json!({ "t": "failed", "key": key, "text": why, "at": seconds_now() });
        self.keep("failed", msg);
    }

    /// Tell the windows `msg`, and those that open later.
    fn keep(&self, kind: &'static str, msg: Json) {
        let mut hello = self.hello.lock().unwrap_or_else(|e| e.into_inner());
        hello.insert(kind, msg.clone());
        drop(hello);
        self.send(msg);
    }

    /// Pass an event from the hub on to every settings window.
    pub fn tell(&self, e: &Event) {
        if let Some(msg) = event_json(e) {
            self.send(msg);
        }
    }

    /// MisterHUB is quitting: tell every window, and wait until they've been told, so they
    /// close with it. One that hangs isn't waited for.
    pub fn quit(&self) {
        let line = json!({ "t": "quit" }).to_string();
        let (told, wait) = mpsc::channel();
        if self.lines.try_send(Line::Last(line, told)).is_ok() {
            let _ = wait.recv_timeout(QUIT_WAIT);
        }
    }

    /// The hub went over to another profile: the windows show that one.
    pub fn profile(&self, name: &str) {
        self.keep("profile", json!({ "t": "profile", "name": name }));
    }

    /// The lights switch was flipped.
    pub fn lights(&self, s: crate::config::LightSwitch) {
        self.send(json!({ "t": "lights", "mode": s.name() }));
    }

    /// The hub turned to page `n` (from 0) of its profile.
    pub fn page(&self, n: usize) {
        self.send(json!({ "t": "page", "page": n }));
    }

    fn send(&self, msg: Json) {
        if !self.heard.load(Ordering::SeqCst) {
            return;
        }
        let _ = self.lines.try_send(Line::Say(msg.to_string()));
    }
}

/// Ask the running MisterHUB for something, such as showing a profile on the hub. False when
/// it isn't running in this session.
pub fn request(msg: &Json) -> bool {
    pipe::request(msg)
}

/// The sockets between the service and settings windows on macOS and Linux: one each way, in
/// a folder only this user can open (see [`crate::unix::runtime_dir`]).
#[cfg(unix)]
mod pipe {
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use crate::log;

    /// The socket for presses (service to windows), or for requests (windows to service).
    fn path(kind: &str) -> PathBuf {
        // Tests use sockets of their own, so a running MisterHUB isn't disturbed.
        let test = if cfg!(test) {
            format!("-test-{}", std::process::id())
        } else {
            String::new()
        };
        crate::unix::runtime_dir().join(format!("{kind}{test}.sock"))
    }

    pub fn name() -> Option<String> {
        Some(path("presses").to_string_lossy().into_owned())
    }

    /// Listen on the socket for `kind`. Only one service runs at a time, so one left from
    /// before is stale.
    fn listen(kind: &str) -> Option<UnixListener> {
        let p = path(kind);
        let _ = std::fs::remove_file(&p);
        match UnixListener::bind(&p) {
            Ok(l) => Some(l),
            Err(e) => {
                log!("settings socket {}: {e}", p.display());
                None
            }
        }
    }

    fn file(s: UnixStream) -> File {
        File::from(OwnedFd::from(s))
    }

    /// Hand each settings window that connects to `pipes`, after telling it how things stand.
    pub fn serve(pipes: &Arc<Mutex<Vec<File>>>, greeting: &dyn Fn() -> Vec<String>) {
        let Some(listener) = listen("presses") else {
            return;
        };
        for window in listener.incoming() {
            let Ok(window) = window else { continue };
            let mut window = file(window);
            let told = greeting()
                .iter()
                .try_for_each(|line| writeln!(window, "{line}"));
            if told.is_err() {
                continue;
            }
            pipes.lock().unwrap_or_else(|e| e.into_inner()).push(window);
        }
    }

    /// Take what settings windows ask for: one JSON line per connection.
    pub fn serve_requests(on: &dyn Fn(serde_json::Value)) {
        let Some(listener) = listen("requests") else {
            return;
        };
        for window in listener.incoming() {
            let Ok(window) = window else { continue };
            let mut text = String::new();
            if window.take(1 << 16).read_to_string(&mut text).is_err() {
                continue;
            }
            for line in text.lines() {
                if let Ok(msg) = serde_json::from_str(line) {
                    on(msg);
                }
            }
        }
    }

    pub fn request(msg: &serde_json::Value) -> bool {
        UnixStream::connect(path("requests")).is_ok_and(|mut s| writeln!(s, "{msg}").is_ok())
    }

    /// Connect to MisterHUB's socket, if it's running.
    pub fn open(name: &str) -> Option<File> {
        UnixStream::connect(name).ok().map(file)
    }
}

/// The pipes between the service and settings windows: one each way per Windows user and
/// session, which only that user can open, and only from this computer.
#[cfg(windows)]
mod pipe {
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use windows::Win32::Foundation::{
        CloseHandle, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, HLOCAL, LocalFree,
    };
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAGS_AND_ATTRIBUTES, PIPE_ACCESS_INBOUND,
        PIPE_ACCESS_OUTBOUND,
    };
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerSessionId,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{HSTRING, PWSTR};

    use crate::log;

    /// The pipe for presses (service to windows), or for requests (windows to service).
    fn pipe_name(kind: &str) -> Option<String> {
        // Tests get their own, so they run beside a MisterHUB that's running.
        let test = if cfg!(test) {
            format!("-test{}", std::process::id())
        } else {
            String::new()
        };
        Some(format!(
            r"\\.\pipe\misterhub-{kind}-{}-{}{test}",
            user_sid()?,
            session()?
        ))
    }

    pub fn name() -> Option<String> {
        pipe_name("presses")
    }

    /// Makes copies of a pipe that only this user, and nobody else (not even administrators),
    /// may open. The first copy must be ours: if something else made a pipe of this name,
    /// [`Self::next`] gives up.
    struct Maker {
        name: HSTRING,
        sa: SECURITY_ATTRIBUTES,
        access: FILE_FLAGS_AND_ATTRIBUTES,
        first: bool,
    }

    impl Maker {
        fn new(kind: &str, access: FILE_FLAGS_AND_ATTRIBUTES) -> Option<Self> {
            let (Some(name), Some(sid)) = (pipe_name(kind), user_sid()) else {
                log!("settings pipe: can't tell who this user is");
                return None;
            };
            let mut sd = PSECURITY_DESCRIPTOR::default();
            let sddl = HSTRING::from(format!("D:P(A;;GA;;;{sid})"));
            if let Err(e) = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    &sddl,
                    SDDL_REVISION_1,
                    &mut sd,
                    None,
                )
            } {
                log!("settings pipe: {e}");
                return None;
            }
            Some(Self {
                name: HSTRING::from(name),
                // The descriptor lives as long as the pipe, which is as long as MisterHUB.
                sa: SECURITY_ATTRIBUTES {
                    nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: sd.0,
                    bInheritHandle: false.into(),
                },
                access,
                first: true,
            })
        }

        /// The next window to connect, or None when the pipe can't be made at all.
        fn next(&mut self) -> Option<File> {
            loop {
                let flags = if self.first {
                    self.access | FILE_FLAG_FIRST_PIPE_INSTANCE
                } else {
                    self.access
                };
                let h = unsafe {
                    CreateNamedPipeW(
                        &self.name,
                        flags,
                        PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                        PIPE_UNLIMITED_INSTANCES,
                        1 << 16,
                        1 << 16,
                        0,
                        Some(&self.sa),
                    )
                };
                if h.is_invalid() {
                    let e = windows::core::Error::from_thread();
                    log!("settings pipe: {e}");
                    if self.first {
                        return None;
                    }
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
                self.first = false;
                let joined = unsafe { ConnectNamedPipe(h, None) }.is_ok()
                    || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
                if !joined {
                    let _ = unsafe { CloseHandle(h) };
                    continue;
                }
                return Some(unsafe { File::from_raw_handle(h.0) });
            }
        }
    }

    /// Hand each settings window that connects to `pipes`, after telling it how things stand.
    pub fn serve(pipes: &Arc<Mutex<Vec<File>>>, greeting: &dyn Fn() -> Vec<String>) {
        let Some(mut maker) = Maker::new("presses", PIPE_ACCESS_OUTBOUND) else {
            return;
        };
        while let Some(mut window) = maker.next() {
            let told = greeting()
                .iter()
                .try_for_each(|line| writeln!(window, "{line}"));
            if told.is_err() {
                continue;
            }
            pipes.lock().unwrap_or_else(|e| e.into_inner()).push(window);
        }
    }

    /// Take what settings windows ask for: one JSON line per connection.
    pub fn serve_requests(on: &dyn Fn(serde_json::Value)) {
        let Some(mut maker) = Maker::new("requests", PIPE_ACCESS_INBOUND) else {
            return;
        };
        while let Some(window) = maker.next() {
            let mut text = String::new();
            if window.take(1 << 16).read_to_string(&mut text).is_err() {
                continue;
            }
            for line in text.lines() {
                if let Ok(msg) = serde_json::from_str(line) {
                    on(msg);
                }
            }
        }
    }

    pub fn request(msg: &serde_json::Value) -> bool {
        let Some(name) = pipe_name("requests") else {
            return false;
        };
        let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(&name) else {
            return false;
        };
        let mut theirs = 0u32;
        let ours = unsafe { GetNamedPipeServerSessionId(HANDLE(f.as_raw_handle()), &mut theirs) }
            .is_ok()
            && Some(theirs) == session();
        ours && writeln!(f, "{msg}").is_ok()
    }

    /// Connect to MisterHUB's pipe, if it's running in this session.
    pub fn open(name: &str) -> Option<File> {
        let f = File::open(name).ok()?;
        let mut theirs = 0u32;
        unsafe { GetNamedPipeServerSessionId(HANDLE(f.as_raw_handle()), &mut theirs) }.ok()?;
        (Some(theirs) == session()).then_some(f)
    }

    fn session() -> Option<u32> {
        let mut s = 0u32;
        unsafe { ProcessIdToSessionId(std::process::id(), &mut s) }.ok()?;
        Some(s)
    }

    /// This user's security ID, such as `S-1-5-21-…-1001`.
    fn user_sid() -> Option<String> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
            let mut len = 0u32;
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
            // u64s, so the TOKEN_USER at the front is aligned.
            let mut buf = vec![0u64; (len as usize).div_ceil(8)];
            let got = GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr().cast()),
                len,
                &mut len,
            );
            let _ = CloseHandle(token);
            got.ok()?;
            let user = &*buf.as_ptr().cast::<TOKEN_USER>();
            let mut s = PWSTR::null();
            ConvertSidToStringSidW(user.User.Sid, &mut s).ok()?;
            let out = s.to_string().ok();
            let _ = LocalFree(Some(HLOCAL(s.0.cast())));
            out
        }
    }
}

/// An event from the hub, as the settings page takes it.
fn event_json(e: &Event) -> Option<Json> {
    let turn = |d: &Dir| if *d == Dir::Right { "right" } else { "left" };
    Some(match e {
        Event::Keys(held) => json!({
            "t": "keys",
            "held": (0..15).filter(|&k| held[k]).collect::<Vec<usize>>(),
        }),
        Event::DialPress => json!({ "t": "dial", "down": true }),
        Event::DialRelease => json!({ "t": "dial", "down": false }),
        Event::DialTurn(d) => json!({ "t": "dial", "turn": turn(d) }),
        Event::KnobPress { index } => json!({ "t": "knob", "pos": knob(*index), "down": true }),
        Event::KnobRelease { index } => json!({ "t": "knob", "pos": knob(*index), "down": false }),
        Event::KnobTurn { index, dir } => {
            json!({ "t": "knob", "pos": knob(*index), "turn": turn(dir) })
        }
        Event::Wheel { index, down } => json!({
            "t": "wheel",
            "side": if *index == 0 { "right" } else { "left" },
            "turn": if *down { "down" } else { "up" },
        }),
        // Where each slider stands, 0 (bottom) to 100, left to right.
        Event::Sliders(at) => json!({ "t": "faders", "at": at }),
        _ => return None,
    })
}

/// A knob's name, as the config writes it.
fn knob(index: u8) -> &'static str {
    match index {
        0 => "left",
        1 => "right",
        _ => "middle",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_read_as_the_page_takes_them() {
        let mut held = [false; 15];
        held[2] = true;
        held[14] = true;
        assert_eq!(
            event_json(&Event::Keys(held)).unwrap(),
            json!({ "t": "keys", "held": [2, 14] })
        );
        assert_eq!(
            event_json(&Event::KnobTurn {
                index: 2,
                dir: Dir::Left
            })
            .unwrap(),
            json!({ "t": "knob", "pos": "middle", "turn": "left" })
        );
        assert_eq!(
            event_json(&Event::Wheel {
                index: 1,
                down: true
            })
            .unwrap(),
            json!({ "t": "wheel", "side": "left", "turn": "down" })
        );
        assert!(event_json(&Event::Orientation { horizontal: true }).is_none());
        assert_eq!(
            event_json(&Event::Sliders([0, 25, 50, 75, 100])).unwrap(),
            json!({ "t": "faders", "at": [0, 25, 50, 75, 100] })
        );
    }

    #[test]
    fn the_pipe_carries_presses_to_a_window() {
        use std::io::{BufRead, BufReader};
        let (asked, got) = mpsc::channel();
        let w = Watchers::new(move |m| {
            let _ = asked.send(m);
        });
        w.profile("media");
        let name = pipe::name().unwrap();
        let mut from = None;
        for _ in 0..50 {
            from = pipe::open(&name);
            if from.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut lines = BufReader::new(from.expect("the pipe opens")).lines();
        let mut next = || serde_json::from_str::<Json>(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(next(), json!({ "t": "profile", "name": "media" }));
        // The window is listed once the service has told it the profile.
        for _ in 0..50 {
            if w.heard.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        w.tell(&Event::DialPress);
        assert_eq!(next(), json!({ "t": "dial", "down": true }));
        // And the other way: a window asks for a profile.
        let ask = json!({ "t": "show", "profile": "edit" });
        let mut sent = false;
        for _ in 0..50 {
            sent = request(&ask);
            if sent {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(sent);
        assert_eq!(got.recv_timeout(Duration::from_secs(5)).unwrap(), ask);
        // When MisterHUB quits, the window hears it at once.
        w.quit();
        assert_eq!(next(), json!({ "t": "quit" }));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!w.heard.load(Ordering::SeqCst));
    }
}
