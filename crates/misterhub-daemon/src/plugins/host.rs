//! The WebSocket server plugins and their settings pages connect to, and the plugin processes.
//!
//! Each connection gets a thread that reads its messages and passes them to the service's
//! thread as [`Incoming`]; the service answers through [`Host::send`]. A connection must
//! register first: a plugin with the one-off token it was started with, a settings page with
//! the secret the settings window read from `plugin-host.json`. Browser pages from elsewhere
//! are turned away by their `Origin`.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::net::{TcpListener, TcpStream};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context;
use serde_json::{Value as Json, json};
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::{Message, WebSocket};
#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, HANDLE};
#[cfg(windows)]
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
#[cfg(windows)]
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

use super::manifest::{Launch, Plugin};
use super::{DEVICE_ID, DEVICE_NAME, DEVICE_TYPE};

/// The Stream Deck version plugins are told they run in: 7.1 has the settings and resources
/// behaviour current plugins expect (answers carry their request's id), which MisterHUB keeps.
const APP_VERSION: &str = "7.1.0.21000";
use crate::log;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// A plugin that stops this many times within [`RESTART_WINDOW`] is left stopped.
const RESTARTS: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(60);

pub type ConnId = u64;

/// Who is at the other end of a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    /// A plugin, by its UUID.
    Plugin(String),
    /// A settings page, for the action `action` used under `id`.
    Inspector { id: String, action: String },
}

#[derive(Debug)]
pub enum Incoming {
    Open(ConnId, Who),
    Message(Who, Json),
    Closed(ConnId, Who),
}

/// Connections, shared with their threads.
#[derive(Default)]
struct Conns {
    next: ConnId,
    senders: HashMap<ConnId, Sender<String>>,
    /// Launch token → plugin UUID.
    tokens: HashMap<String, String>,
    /// Launch tokens with a connection open: a second one with the same token is refused, so
    /// nothing else can take a running plugin's place.
    open: HashSet<String>,
    /// Connections being served, registered or not.
    serving: usize,
}

/// Connections served at once, at most: far more than plugins and settings pages need.
const MAX_CONNS: usize = 64;
/// The largest message taken from a plugin: pictures are well under this.
const MAX_MESSAGE: usize = 16 << 20;
/// Messages from plugins waiting for the service, at most. A plugin that sends faster waits
/// its turn rather than fill the memory, so nothing it draws is lost, the last least of all.
const MAX_WAITING: usize = 64;
/// Messages the service takes at a time, at most: it has a hub to look after too.
const MAX_TAKEN: usize = 256;

struct Proc {
    child: Child,
    restarts: Vec<Instant>,
}

pub struct Host {
    pub port: u16,
    /// What settings pages register with.
    pub secret: String,
    conns: Arc<Mutex<Conns>>,
    incoming: Receiver<Incoming>,
    procs: HashMap<String, Proc>,
    /// Plugin UUID → why it isn't running (empty when it is).
    pub problems: HashMap<String, String>,
    job: Job,
}

/// A job object that ends every plugin when MisterHUB ends, however it ends.
#[cfg(windows)]
struct Job(HANDLE);

/// On macOS and Linux plugins end with MisterHUB's own stop (see [`Host::stop_all`]).
#[cfg(unix)]
struct Job;

#[cfg(unix)]
impl Job {
    fn new() -> anyhow::Result<Self> {
        Ok(Job)
    }

    fn add(&self, _child: &Child) {}
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

// The handle is only used to add processes; Windows allows that from any thread.
#[cfg(windows)]
unsafe impl Send for Job {}

#[cfg(windows)]
impl Job {
    fn new() -> anyhow::Result<Self> {
        let h = unsafe { CreateJobObjectW(None, None) }?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        unsafe {
            SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        }?;
        Ok(Self(h))
    }

    fn add(&self, child: &Child) {
        unsafe {
            if let Ok(p) = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, child.id()) {
                let _ = AssignProcessToJobObject(self.0, p);
                let _ = CloseHandle(p);
            }
        }
    }
}

impl Host {
    /// Listen on a free port on 127.0.0.1.
    pub fn start() -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").context("opening the plugin socket")?;
        let port = listener.local_addr()?.port();
        let conns = Arc::new(Mutex::new(Conns::default()));
        let secret = crate::api::random_hex(16)?;
        let (tx, incoming) = mpsc::sync_channel(MAX_WAITING);
        {
            let conns = conns.clone();
            let secret = secret.clone();
            std::thread::Builder::new()
                .name("plugin socket".into())
                .spawn(move || {
                    for stream in listener.incoming().flatten() {
                        {
                            let mut c = conns.lock().unwrap_or_else(|e| e.into_inner());
                            if c.serving >= MAX_CONNS {
                                continue;
                            }
                            c.serving += 1;
                        }
                        let (each, secret, tx) = (conns.clone(), secret.clone(), tx.clone());
                        let spawned = std::thread::Builder::new()
                            .name("plugin conn".into())
                            .spawn(move || {
                                serve(stream, &each, &secret, &tx);
                                each.lock().unwrap_or_else(|e| e.into_inner()).serving -= 1;
                            });
                        if spawned.is_err() {
                            conns.lock().unwrap_or_else(|e| e.into_inner()).serving -= 1;
                        }
                    }
                })?;
        }
        Ok(Self {
            port,
            secret,
            conns,
            incoming,
            procs: HashMap::new(),
            problems: HashMap::new(),
            job: Job::new()?,
        })
    }

    /// Messages waiting from plugins and settings pages.
    pub fn poll(&self) -> Vec<Incoming> {
        self.incoming.try_iter().take(MAX_TAKEN).collect()
    }

    /// Send `msg` down one connection.
    pub fn send(&self, conn: ConnId, msg: &Json) {
        let conns = self.conns.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = conns.senders.get(&conn) {
            let _ = s.send(msg.to_string());
        }
    }

    pub fn running(&self, uuid: &str) -> bool {
        self.procs.contains_key(uuid)
    }

    /// Start `plugin` with Node.js at `node` when it needs it.
    pub fn launch(&mut self, plugin: &Plugin, node: Option<&Path>) {
        let restarts = self
            .procs
            .remove(&plugin.uuid)
            .map(|p| p.restarts)
            .unwrap_or_default();
        self.launch_with(plugin, node, restarts);
    }

    fn launch_with(&mut self, plugin: &Plugin, node: Option<&Path>, restarts: Vec<Instant>) {
        let uuid = plugin.uuid.clone();
        match self.spawn(plugin, node) {
            Ok(child) => {
                log!("plugin {uuid}: started (process {})", child.id());
                self.problems.remove(&uuid);
                self.procs.insert(uuid, Proc { child, restarts });
            }
            Err(e) => {
                log!("plugin {uuid}: {e:#}");
                self.problems.insert(uuid, format!("{e:#}"));
            }
        }
    }

    fn spawn(&self, plugin: &Plugin, node: Option<&Path>) -> anyhow::Result<Child> {
        let mut cmd = match plugin.launch() {
            Launch::Exe(exe) => Command::new(exe),
            Launch::Node(script) => {
                let node = node.context("needs Node.js, which isn't set up yet")?;
                let mut c = Command::new(node);
                c.arg(script);
                c
            }
            Launch::Page(page) => {
                // A copy of MisterHUB shows the page in a hidden browser window; the arguments
                // after the page are the ones Stream Deck passes, as for any plugin.
                let exe = std::env::current_exe().context("finding MisterHUB's own program")?;
                let mut c = Command::new(exe);
                c.arg(crate::settings::page::FLAG)
                    .arg(&plugin.dir)
                    .arg(page);
                c
            }
            Launch::No(why) => anyhow::bail!("can't run here: {why}"),
        };
        let token = crate::api::random_hex(16)?;
        let info = info(plugin);
        cmd.args(["-port", &self.port.to_string(), "-pluginUUID", &token])
            .args([
                "-registerEvent",
                "registerPlugin",
                "-info",
                &info.to_string(),
            ])
            .current_dir(&plugin.dir)
            .stdin(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        match log_file(&plugin.uuid) {
            Some(f) => cmd
                .stdout(f.try_clone().map(Stdio::from).unwrap_or(Stdio::null()))
                .stderr(Stdio::from(f)),
            None => cmd.stdout(Stdio::null()).stderr(Stdio::null()),
        };
        self.conns
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tokens
            .insert(token, plugin.uuid.clone());
        let child = cmd.spawn().context("starting its program")?;
        self.job.add(&child);
        Ok(child)
    }

    /// Stop the plugin `uuid` and close its connections.
    pub fn stop(&mut self, uuid: &str) {
        if let Some(mut p) = self.procs.remove(uuid) {
            let _ = p.child.kill();
            let _ = p.child.wait();
            log!("plugin {uuid}: stopped");
        }
        let mut conns = self.conns.lock().unwrap_or_else(|e| e.into_inner());
        conns.tokens.retain(|_, u| u != uuid);
    }

    /// Plugins whose process ended: restarted unless they keep stopping. Returns the UUIDs
    /// that ended.
    pub fn reap(&mut self, plugins: &[Plugin], node: Option<&Path>) -> Vec<String> {
        let mut ended = Vec::new();
        for (uuid, p) in &mut self.procs {
            if let Ok(Some(status)) = p.child.try_wait() {
                log!("plugin {uuid}: its program ended ({status})");
                ended.push(uuid.clone());
            }
        }
        for uuid in &ended {
            let now = Instant::now();
            let mut restarts = self
                .procs
                .remove(uuid)
                .map(|p| p.restarts)
                .unwrap_or_default();
            restarts.retain(|t| now.duration_since(*t) < RESTART_WINDOW);
            if restarts.len() >= RESTARTS {
                self.problems.insert(
                    uuid.clone(),
                    "it keeps stopping; see its log in %LOCALAPPDATA%\\MisterHUB\\plugins".into(),
                );
                continue;
            }
            restarts.push(now);
            if let Some(plugin) = plugins.iter().find(|p| &p.uuid == uuid) {
                self.launch_with(plugin, node, restarts);
            }
        }
        ended
    }

    /// Stop every plugin.
    pub fn stop_all(&mut self) {
        let all: Vec<String> = self.procs.keys().cloned().collect();
        for uuid in all {
            self.stop(&uuid);
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// Where a plugin's output goes.
fn log_file(uuid: &str) -> Option<File> {
    let dir = super::log_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{uuid}.log"));
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = std::fs::rename(&path, path.with_extension("log.old"));
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

/// The `-info` a plugin is started with.
pub fn info(plugin: &Plugin) -> Json {
    json!({
        "application": {
            "font": FONT,
            "language": "en",
            "platform": PLATFORM,
            "platformVersion": os_version(),
            "version": APP_VERSION,
        },
        "plugin": { "uuid": plugin.uuid, "version": plugin.manifest.version },
        "devicePixelRatio": 1,
        "colors": {
            "buttonPressedBackgroundColor": "#303030FF",
            "buttonPressedBorderColor": "#646464FF",
            "buttonPressedTextColor": "#969696FF",
            "disabledColor": "#007AFF59",
            "highlightColor": "#007AFFFF",
            "mouseDownColor": "#2EA8FFFF",
        },
        "devices": [device()],
    })
}

/// This deck as plugins see it.
pub fn device() -> Json {
    json!({
        "id": DEVICE_ID,
        "name": DEVICE_NAME,
        "size": { "columns": 5, "rows": 3 },
        "type": DEVICE_TYPE,
    })
}

/// The system as Stream Deck names it to plugins, and its interface font.
#[cfg(windows)]
const PLATFORM: &str = "windows";
#[cfg(windows)]
const FONT: &str = "Segoe UI";
#[cfg(target_os = "macos")]
const PLATFORM: &str = "mac";
#[cfg(target_os = "macos")]
const FONT: &str = "Helvetica Neue";
#[cfg(all(unix, not(target_os = "macos")))]
const PLATFORM: &str = "linux";
#[cfg(all(unix, not(target_os = "macos")))]
const FONT: &str = "sans-serif";

/// `15.1`: macOS's version, as Stream Deck gives it.
#[cfg(target_os = "macos")]
fn os_version() -> String {
    crate::unix::output("sw_vers", &["-productVersion"])
        .map(|v| v.trim().to_owned())
        .unwrap_or_else(|_| "15.0".into())
}

/// The kernel's version, `6.8.0`: Linux has no version of its own.
#[cfg(all(unix, not(target_os = "macos")))]
fn os_version() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .ok()
        .and_then(|v| v.split(['-', '+']).next().map(|v| v.trim().to_owned()))
        .unwrap_or_else(|| "6.0.0".into())
}

/// `10.0.26100`: some plugins read it as a version and stop when it isn't one.
#[cfg(windows)]
fn os_version() -> String {
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    let mut v = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // RtlGetVersion tells the truth where GetVersionEx is shimmed.
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32;
    }
    if unsafe { RtlGetVersion(&mut v) } == 0 {
        format!(
            "{}.{}.{}",
            v.dwMajorVersion, v.dwMinorVersion, v.dwBuildNumber
        )
    } else {
        "10.0.19045".into()
    }
}

/// Pages from other sites may not connect; plugins send no `Origin`, and settings pages come
/// from the settings window's own `misterhub` pages.
fn origin_allowed(origin: Option<&str>) -> bool {
    match origin {
        None => true,
        Some(o) => {
            let o = o.to_ascii_lowercase();
            o == "null"
                || o.starts_with("file://")
                || o.starts_with("misterhub://")
                || o == "http://misterhub.localhost"
                || o == "http://mhplugin.localhost"
                || o == "https://misterhub.localhost"
                || o == "mhplugin://localhost"
        }
    }
}

/// Settings pages register as `pi:<secret>:<id>:<action>`.
fn parse_inspector(uuid: &str, secret: &str) -> Option<Who> {
    let rest = uuid.strip_prefix("pi:")?;
    let (s, rest) = rest.split_once(':')?;
    if s != secret {
        return None;
    }
    let (id, action) = rest.split_once(':')?;
    Some(Who::Inspector {
        id: id.to_owned(),
        action: action.to_owned(),
    })
}

/// One connection, from the handshake to its close.
fn serve(stream: TcpStream, conns: &Mutex<Conns>, secret: &str, tx: &SyncSender<Incoming>) {
    let _ = stream.set_nodelay(true);
    let check = |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
        let origin = req.headers().get("Origin").and_then(|v| v.to_str().ok());
        if origin_allowed(origin) {
            Ok(resp)
        } else {
            let mut e = ErrorResponse::new(Some("not allowed".into()));
            *e.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
            Err(e)
        }
    };
    // The handshake and registration first, within a few seconds.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let config = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let Ok(mut ws) = tungstenite::accept_hdr_with_config(stream, check, Some(config)) else {
        return;
    };
    let Some(first) = read_json(&mut ws) else {
        return;
    };
    let event = first["event"].as_str().unwrap_or("");
    let uuid = first["uuid"].as_str().unwrap_or("");
    let who = {
        let mut c = conns.lock().unwrap_or_else(|e| e.into_inner());
        match event {
            "registerPlugin" => match c.tokens.get(uuid).cloned() {
                Some(plugin) if c.open.insert(uuid.to_owned()) => Some(Who::Plugin(plugin)),
                Some(plugin) => {
                    log!("plugin {plugin}: refused a second connection");
                    None
                }
                None => None,
            },
            "registerPropertyInspector" => parse_inspector(uuid, secret),
            _ => None,
        }
    };
    let Some(who) = who else {
        let _ = ws.close(None);
        return;
    };
    let (out_tx, out_rx) = mpsc::channel::<String>();
    let id = {
        let mut c = conns.lock().unwrap_or_else(|e| e.into_inner());
        c.next += 1;
        let id = c.next;
        c.senders.insert(id, out_tx);
        id
    };
    let _ = tx.send(Incoming::Open(id, who.clone()));
    let _ = ws
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(15)));
    'conn: loop {
        loop {
            match ws.read() {
                Ok(Message::Text(t)) => {
                    if let Ok(j) = serde_json::from_str::<Json>(t.as_str()) {
                        let _ = tx.send(Incoming::Message(who.clone(), j));
                    }
                }
                // Some plugins send their JSON as binary frames.
                Ok(Message::Binary(b)) => {
                    if let Ok(j) = serde_json::from_slice::<Json>(&b) {
                        let _ = tx.send(Incoming::Message(who.clone(), j));
                    }
                }
                Ok(Message::Close(_)) => break 'conn,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    break;
                }
                Err(_) => break 'conn,
            }
        }
        loop {
            match out_rx.try_recv() {
                Ok(text) => {
                    if ws.send(Message::text(text)).is_err() {
                        break 'conn;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'conn,
            }
        }
        if ws.flush().is_err_and(|e| {
            !matches!(&e, tungstenite::Error::Io(io)
                if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
        }) {
            break;
        }
    }
    {
        let mut c = conns.lock().unwrap_or_else(|e| e.into_inner());
        c.senders.remove(&id);
        if matches!(who, Who::Plugin(_)) {
            c.open.remove(uuid);
        }
    }
    let _ = tx.send(Incoming::Closed(id, who));
}

fn read_json(ws: &mut WebSocket<TcpStream>) -> Option<Json> {
    loop {
        match ws.read().ok()? {
            Message::Text(t) => return serde_json::from_str(t.as_str()).ok(),
            Message::Binary(b) => return serde_json::from_slice(&b).ok(),
            Message::Close(_) => return None,
            _ => {}
        }
    }
}

/// What the settings window needs to know, written beside the config.
pub fn write_status(
    path: &Path,
    host: &Host,
    plugins: &[Plugin],
    node: Option<&(PathBuf, String)>,
) {
    let states: serde_json::Map<String, Json> = plugins
        .iter()
        .map(|p| {
            let state = match host.problems.get(&p.uuid) {
                Some(why) => json!({ "running": false, "problem": why }),
                None => json!({ "running": host.running(&p.uuid) }),
            };
            (p.uuid.clone(), state)
        })
        .collect();
    let doc = json!({
        "port": host.port,
        "secret": host.secret,
        "pid": std::process::id(),
        "node": node.map(|(p, v)| json!({ "path": p.display().to_string(), "version": v })),
        "plugins": states,
    });
    // It holds the secret settings pages register with: only this account may read it.
    let tmp = path.with_extension("json.part");
    if crate::desktop::write_private(&tmp, doc.to_string().as_bytes()).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_may_connect() {
        assert!(origin_allowed(None));
        assert!(origin_allowed(Some("http://misterhub.localhost")));
        assert!(origin_allowed(Some("null")));
        assert!(!origin_allowed(Some("https://evil.example")));
        assert!(!origin_allowed(Some("http://localhost:3000")));
        assert_eq!(
            parse_inspector("pi:s3:abc:com.x.act", "s3"),
            Some(Who::Inspector {
                id: "abc".into(),
                action: "com.x.act".into()
            })
        );
        assert_eq!(parse_inspector("pi:wrong:abc:com.x.act", "s3"), None);
        assert_eq!(parse_inspector("abc", "s3"), None);
    }

    #[test]
    fn a_plugin_that_draws_all_the_time_waits_and_loses_nothing() {
        const SENT: u64 = 500;
        let h = Host::start().unwrap();
        let tokens = |c: &mut Conns| c.tokens.insert("token".into(), "com.t".into());
        tokens(&mut h.conns.lock().unwrap());
        let (mut ws, _) = tungstenite::connect(format!("ws://127.0.0.1:{}", h.port)).unwrap();
        let plugin = std::thread::spawn(move || {
            let mut say = |j: Json| ws.send(Message::text(j.to_string())).unwrap();
            say(json!({ "event": "registerPlugin", "uuid": "token" }));
            for n in 0..SENT {
                say(json!({ "event": "setImage", "n": n }));
            }
            ws
        });
        // Nobody listens for a while, as when the service is busy.
        std::thread::sleep(Duration::from_millis(300));
        let first = h.poll();
        assert!(first.len() <= MAX_TAKEN);
        let mut got = Vec::new();
        let since = Instant::now();
        let mut now = first;
        while got.len() < SENT as usize {
            assert!(since.elapsed() < Duration::from_secs(20), "{}", got.len());
            for m in now {
                if let Incoming::Message(_, j) = m {
                    got.push(j["n"].as_u64().unwrap());
                }
            }
            std::thread::sleep(Duration::from_millis(1));
            now = h.poll();
        }
        assert_eq!(got, (0..SENT).collect::<Vec<_>>());
        drop(plugin.join().unwrap());
    }
}
