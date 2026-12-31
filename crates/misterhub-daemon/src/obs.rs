//! OBS Studio, through the WebSocket server built into OBS 28 and later (Tools › WebSocket
//! Server Settings), protocol version 5. One thread keeps the connection: it sends what keys
//! ask for and follows what's on in OBS (the scene, recording, a source shown), for keys that
//! show it. The server's password is kept in [`crate::secrets`].

use std::collections::{HashMap, HashSet};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{HandshakeError, Message, WebSocket};

use crate::config::{ObsDo, ObsVerb};
use crate::trouble;
use crate::{log, secrets};

pub const DEFAULT_ADDRESS: &str = "ws://127.0.0.1:4455";

/// What's on in OBS, as last heard. All off while there's no connection.
#[derive(Default)]
struct Seen {
    connected: bool,
    /// Whether it said since then whether it's recording, and streaming.
    told_recording: bool,
    told_streaming: bool,
    recording: bool,
    paused: bool,
    streaming: bool,
    virtualcam: bool,
    replay_buffer: bool,
    studio_mode: bool,
    /// The scene on air.
    scene: Option<String>,
    preview: Option<String>,
    transition: Option<String>,
    /// Whether each thing a key shows is on, and which of them OBS was asked about.
    on: HashMap<Thing, bool>,
    asked: HashSet<Thing>,
    /// Those to ask about next.
    wanted: Vec<Thing>,
    /// The source behind a scene's item, which is all that OBS's news names.
    items: HashMap<(String, i64), String>,
}

/// Something that's on or off by name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Thing {
    /// An input's mute.
    Mute(String),
    /// A source in a scene.
    Item {
        scene: String,
        source: String,
    },
    Filter {
        source: String,
        filter: String,
    },
}

static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Mutex::default);

fn seen() -> MutexGuard<'static, Seen> {
    SEEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether there's a connection to OBS and it said how things are, so what's said below is so.
pub fn connected() -> bool {
    let s = seen();
    s.connected && s.told_recording && s.told_streaming
}

/// Whether OBS is recording, as last heard.
pub fn recording() -> bool {
    seen().recording
}

/// Whether OBS is streaming, as last heard.
pub fn streaming() -> bool {
    seen().streaming
}

/// Whether what `what` does is on in OBS: the scene is on air, the source shows, the
/// microphone is muted. OBS is asked about what isn't known yet, for the next time.
pub fn on(what: &ObsDo) -> bool {
    seen().is_on(what)
}

impl Seen {
    fn is_on(&mut self, what: &ObsDo) -> bool {
        let is = |now: &Option<String>, name: &str| now.as_deref() == Some(name);
        let (thing, want) = match what {
            ObsDo::Verb(v) => {
                return match v {
                    ObsVerb::Record => self.recording,
                    ObsVerb::Stream => self.streaming,
                    ObsVerb::Pause => self.paused,
                    ObsVerb::Virtualcam => self.virtualcam,
                    ObsVerb::ReplayBuffer => self.replay_buffer,
                    ObsVerb::StudioMode => self.studio_mode,
                    ObsVerb::Replay | ObsVerb::Transition => false,
                };
            }
            ObsDo::Scene { scene } => return is(&self.scene, scene),
            ObsDo::Preview { preview } => return self.studio_mode && is(&self.preview, preview),
            ObsDo::Transition(t) => return is(&self.transition, &t.transition),
            ObsDo::Mute { mute } => (Thing::Mute(mute.clone()), true),
            ObsDo::Source(s) => {
                let Some(scene) = s.scene.clone().or_else(|| self.scene.clone()) else {
                    return false;
                };
                let source = s.source.clone();
                (Thing::Item { scene, source }, s.show.unwrap_or(true))
            }
            ObsDo::Filter(f) => (
                Thing::Filter {
                    source: f.source.clone(),
                    filter: f.filter.clone(),
                },
                f.on.unwrap_or(true),
            ),
        };
        if self.connected && self.asked.insert(thing.clone()) {
            self.wanted.push(thing.clone());
        }
        self.on.get(&thing) == Some(&want)
    }

    /// Something was added, removed or renamed: ask about everything again. Until the answers
    /// come it stands as it was, so keys don't blink.
    fn forget(&mut self) {
        self.asked.clear();
        self.wanted.clear();
        self.items.clear();
    }
}

enum Cmd {
    /// Where OBS is, or `None` to let go of it.
    Address(Option<String>),
    Do(ObsDo),
    /// A request whose answer no one waits for.
    Send(&'static str, Json),
    /// A request for Settings, answered on the sender.
    Ask(String, Json, Sender<anyhow::Result<Json>>),
}

fn worker() -> &'static Mutex<Sender<Cmd>> {
    static TX: OnceLock<Mutex<Sender<Cmd>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("obs".into())
            .spawn(move || run(rx))
            .expect("starting the OBS thread");
        Mutex::new(tx)
    })
}

fn send(c: Cmd) {
    let _ = worker().lock().unwrap_or_else(|e| e.into_inner()).send(c);
}

/// Follow OBS at `address` (from the config's `[obs]`), or stop (`None`).
pub fn watch(address: Option<&str>) {
    // Nothing to stop if the thread never started.
    if address.is_some() || WORKER_STARTED.load(Ordering::Relaxed) {
        WORKER_STARTED.store(true, Ordering::Relaxed);
        send(Cmd::Address(address.map(str::to_owned)));
    }
}
static WORKER_STARTED: AtomicBool = AtomicBool::new(false);

/// Carry out `what` in OBS at `address`.
pub fn act(address: &str, what: &ObsDo) {
    WORKER_STARTED.store(true, Ordering::Relaxed);
    send(Cmd::Address(Some(address.to_owned())));
    send(Cmd::Do(what.clone()));
}

/// Set source `input`'s volume in OBS at `address` to where a fader stands, 0..=100.
pub fn set_volume(address: &str, input: &str, level: u8) {
    WORKER_STARTED.store(true, Ordering::Relaxed);
    send(Cmd::Address(Some(address.to_owned())));
    send(Cmd::Send(
        "SetInputVolume",
        json!({ "inputName": input, "inputVolumeMul": volume_mul(level) }),
    ));
}

/// A fader's place as an OBS volume multiplier: cubed, so its travel follows loudness as an
/// ear hears it (half way is about -18 dB) rather than piling it all at the top.
fn volume_mul(level: u8) -> f64 {
    (f64::from(level.min(100)) / 100.0).powi(3)
}

/// Ask OBS at `address` for `request`, waiting for the answer. For Settings.
pub fn ask(address: &str, request: &str, data: Json) -> anyhow::Result<Json> {
    WORKER_STARTED.store(true, Ordering::Relaxed);
    send(Cmd::Address(Some(address.to_owned())));
    let (tx, rx) = channel();
    send(Cmd::Ask(request.to_owned(), data, tx));
    rx.recv_timeout(Duration::from_secs(10))
        .map_err(|_| anyhow!("OBS didn't answer"))?
}

/// Ask OBS at `address` for `request` with `password` instead of the saved one, over a
/// connection of its own. For Settings, to try a password that's typed.
pub fn ask_with(address: &str, password: &str, request: &str) -> anyhow::Result<Json> {
    let mut c = shake_hands(address, Some(password), CONNECT_LIMIT)?;
    let (tx, rx) = channel();
    c.request(request, Json::Null, After::Reply(tx))?;
    let asked = Instant::now();
    while asked.elapsed() < CONNECT_LIMIT {
        let Some(m) = read_json(&mut c.ws)? else {
            continue;
        };
        if m["op"] == 7 {
            c.answered(&m["d"])?;
        }
        if let Ok(answer) = rx.try_recv() {
            return answer;
        }
    }
    bail!("OBS didn't answer")
}

/// The request and its data for `what`, when it takes only one.
fn request_for(what: &ObsDo) -> Option<(&'static str, Json)> {
    Some(match what {
        ObsDo::Verb(ObsVerb::Record) => ("ToggleRecord", Json::Null),
        ObsDo::Verb(ObsVerb::Stream) => ("ToggleStream", Json::Null),
        ObsDo::Verb(ObsVerb::Pause) => ("ToggleRecordPause", Json::Null),
        ObsDo::Verb(ObsVerb::Replay) => ("SaveReplayBuffer", Json::Null),
        ObsDo::Verb(ObsVerb::Virtualcam) => ("ToggleVirtualCam", Json::Null),
        ObsDo::Scene { scene } => ("SetCurrentProgramScene", json!({ "sceneName": scene })),
        ObsDo::Mute { mute } => ("ToggleInputMute", json!({ "inputName": mute })),
        ObsDo::Preview { preview } => ("SetCurrentPreviewScene", json!({ "sceneName": preview })),
        ObsDo::Verb(ObsVerb::ReplayBuffer) => ("ToggleReplayBuffer", Json::Null),
        ObsDo::Verb(ObsVerb::Transition) => ("TriggerStudioModeTransition", Json::Null),
        ObsDo::Verb(ObsVerb::StudioMode)
        | ObsDo::Source(_)
        | ObsDo::Filter(_)
        | ObsDo::Transition(_) => return None,
    })
}

/// What to do with OBS's answer to a request.
enum After {
    /// Nothing, but say so when it went wrong.
    Nothing,
    /// How things stand, taken note of. Not having it is no trouble.
    Status,
    Reply(Sender<anyhow::Result<Json>>),
    /// Now that the scene on air is known, do this.
    Do(ObsDo),
    /// A scene's item for a source: see whether it shows, or have it show.
    Item {
        scene: String,
        source: String,
        then: Then,
    },
    /// Whether that item shows.
    Shown {
        scene: String,
        source: String,
        id: i64,
        flip: bool,
    },
    /// Whether a filter is on.
    Filter {
        source: String,
        filter: String,
        flip: bool,
    },
    /// Whether an input is muted.
    Mute(String),
    /// Whether studio mode is on, to flip it.
    Studio,
}

#[derive(Clone, Copy)]
enum Then {
    Look,
    Flip,
    Set(bool),
}

impl After {
    /// Whether its failing is worth a line in the log: a key asked for it.
    fn matters(&self) -> bool {
        !matches!(
            self,
            After::Status
                | After::Mute(_)
                | After::Item {
                    then: Then::Look,
                    ..
                }
                | After::Shown { flip: false, .. }
                | After::Filter { flip: false, .. }
        )
    }
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

struct Conn {
    ws: Socket,
    next_id: u64,
    /// Requests waiting for their answer, by id.
    waiting: Vec<(String, After)>,
    /// When OBS last said something, and when it was asked whether it's still there since.
    heard: Instant,
    asked: Option<Instant>,
}

/// After this long without a word OBS is asked for one, and given this long to answer: a
/// computer that lost its power or network never says that the connection is gone.
const QUIET: Duration = Duration::from_secs(20);
const GONE: Duration = Duration::from_secs(15);

fn run(rx: Receiver<Cmd>) {
    let mut address: Option<String> = None;
    let mut conn: Option<Conn> = None;
    let mut last_try: Option<Instant> = None;
    let mut queued: Vec<Cmd> = Vec::new();
    let mut said_down = false;
    loop {
        // Commands first; without a connection, a short wait.
        let wait = if conn.is_some() {
            Duration::from_millis(30)
        } else {
            Duration::from_millis(500)
        };
        match rx.recv_timeout(wait) {
            Ok(Cmd::Address(a)) => {
                if a != address {
                    address = a;
                    conn = None;
                    last_try = None;
                    *seen() = Seen::default();
                }
            }
            Ok(c) => queued.push(c),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let Some(addr) = address.clone() else {
            for c in queued.drain(..) {
                if let Cmd::Ask(_, _, tx) = c {
                    let _ = tx.send(Err(anyhow!("OBS isn't set up")));
                }
            }
            continue;
        };
        // Connect when there's something to send, or every 5 s to follow OBS's state.
        if conn.is_none() {
            let due = last_try.is_none_or(|t| t.elapsed() >= Duration::from_secs(5));
            if due
                || !queued.is_empty()
                    && last_try.is_none_or(|t| t.elapsed() >= Duration::from_millis(500))
            {
                last_try = Some(Instant::now());
                match connect(&addr) {
                    Ok(c) => {
                        log!("OBS: connected at {addr}");
                        said_down = false;
                        conn = Some(c);
                    }
                    Err(e) => {
                        for c in queued.drain(..) {
                            match c {
                                Cmd::Ask(_, _, tx) => {
                                    let _ = tx.send(Err(anyhow!("{e:#}")));
                                }
                                Cmd::Do(_) | Cmd::Send(..) => {
                                    trouble::tell(trouble::OBS, format!("{e:#}"));
                                    if !said_down {
                                        log!("OBS: {e:#}");
                                    }
                                }
                                Cmd::Address(_) => {}
                            }
                        }
                        said_down = true;
                    }
                }
            }
        }
        let Some(c) = conn.as_mut() else { continue };
        let mut sent = Ok(());
        for cmd in queued.drain(..) {
            sent = match cmd {
                Cmd::Do(what) => c.perform(&what),
                Cmd::Send(req, data) => c.request(req, data, After::Nothing),
                Cmd::Ask(req, data, tx) => c.request(&req, data, After::Reply(tx)),
                Cmd::Address(_) => Ok(()),
            };
            if sent.is_err() {
                break;
            }
        }
        if let Err(e) = sent.and_then(|()| c.pump()) {
            log!("OBS: connection closed ({e:#})");
            for (_, after) in c.waiting.drain(..) {
                if let After::Reply(tx) = after {
                    let _ = tx.send(Err(anyhow!("OBS closed the connection")));
                }
            }
            conn = None;
            *seen() = Seen::default();
        }
    }
}

/// The news MisterHUB asks OBS for: everything but the kinds that come many times a second.
/// General, Config, Scenes, Inputs, Transitions, Filters, Outputs, SceneItems and Ui.
const NEWS: u32 = 0b100_1111_1111;

/// The answer to the `authentication` part of a Hello. Without OBS's own salt and challenge
/// there is nothing safe to answer, so that is an error rather than an empty salt.
fn answer(asks: &Json, password: &str) -> anyhow::Result<String> {
    let part = |k| asks.get(k).and_then(Json::as_str).filter(|s| !s.is_empty());
    match (part("salt"), part("challenge")) {
        (Some(salt), Some(challenge)) => Ok(auth(password, salt, challenge)),
        _ => bail!("OBS asked for a password without sending its salt and challenge"),
    }
}

/// The answer to a Hello's challenge: base64(sha256(base64(sha256(password + salt)) +
/// challenge)).
fn auth(password: &str, salt: &str, challenge: &str) -> String {
    let secret = base64(&Sha256::digest(format!("{password}{salt}").as_bytes()));
    base64(&Sha256::digest(format!("{secret}{challenge}").as_bytes()))
}

pub(crate) fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// What OBS sends: `op` 0 Hello, 2 Identified, 5 Event, 7 RequestResponse.
fn read_json(ws: &mut Socket) -> anyhow::Result<Option<Json>> {
    match ws.read() {
        Ok(Message::Text(t)) => Ok(Some(
            serde_json::from_str(t.as_str()).context("OBS sent bad JSON")?,
        )),
        Ok(Message::Close(_)) => bail!("OBS is closing"),
        Ok(_) => Ok(None),
        Err(tungstenite::Error::Io(e))
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

/// How long a read waits for OBS once connected.
const READ_WAIT: Duration = Duration::from_millis(20);

/// Let a read on `ws` wait this long, whether it's plain or encrypted: wss:// (OBS behind a TLS
/// proxy) goes through the system's own TLS, over the same kind of socket.
fn set_read_wait(ws: &Socket, wait: Duration) -> std::io::Result<()> {
    let tcp = match ws.get_ref() {
        MaybeTlsStream::Plain(s) => s,
        MaybeTlsStream::NativeTls(s) => s.get_ref(),
        _ => return Ok(()),
    };
    tcp.set_read_timeout(Some(wait))
}

/// How long OBS's computer gets to answer at all, then how long OBS gets to say hello and let
/// MisterHUB in. Without a limit, something at that address that takes the connection and then
/// says nothing would hold this thread for good, a new address in Settings included.
const CONNECT_LIMIT: Duration = Duration::from_secs(5);

/// Closes a connection that isn't set up in time, whatever step it's stuck at (TLS included),
/// so that the step fails. Dropping it calls it off.
struct Limit {
    ends: Instant,
    _call_off: Sender<()>,
}

impl Limit {
    fn on(socket: &TcpStream, within: Duration) -> std::io::Result<Self> {
        let socket = socket.try_clone()?;
        let ends = Instant::now() + within;
        let (_call_off, called_off) = channel::<()>();
        std::thread::Builder::new()
            .name("obs limit".into())
            .spawn(move || {
                if called_off.recv_timeout(within) == Err(RecvTimeoutError::Timeout) {
                    let _ = socket.shutdown(Shutdown::Both);
                }
            })?;
        Ok(Self { ends, _call_off })
    }

    /// Whether the time is up. By the clock, not by what the thread above has done: a read that
    /// ran out of time by itself can get here before it.
    fn hit(&self) -> bool {
        Instant::now() >= self.ends
    }
}

/// A TCP connection to `address` (ws:// or wss://), given up on after `within`.
fn dial(address: &str, within: Duration) -> anyhow::Result<TcpStream> {
    let uri: tungstenite::http::Uri = address.parse().context("that isn't an address")?;
    let port = match uri.scheme_str() {
        Some("ws") => 80,
        Some("wss") => 443,
        _ => bail!("give OBS's address with ws:// or wss://"),
    };
    let host = uri.host().context("the address names no computer")?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let mut last = None;
    for a in (host, uri.port_u16().unwrap_or(port)).to_socket_addrs()? {
        match TcpStream::connect_timeout(&a, within) {
            Ok(s) => return Ok(s),
            Err(e) => last = Some(e),
        }
    }
    Err(last.map_or_else(|| anyhow!("no computer has that name"), Into::into))
}

fn connect(address: &str) -> anyhow::Result<Conn> {
    connect_within(address, CONNECT_LIMIT)
}

fn connect_within(address: &str, within: Duration) -> anyhow::Result<Conn> {
    let mut c = shake_hands(address, None, within)?;
    *seen() = Seen {
        connected: true,
        ..Seen::default()
    };
    for status in [
        "GetRecordStatus",
        "GetStreamStatus",
        "GetVirtualCamStatus",
        "GetReplayBufferStatus",
        "GetCurrentProgramScene",
        "GetStudioModeEnabled",
        "GetCurrentPreviewScene",
        "GetSceneTransitionList",
    ] {
        c.request(status, Json::Null, After::Status)?;
    }
    Ok(c)
}

/// Connect to OBS at `address` and be let in, with `typed` or else the saved password.
fn shake_hands(address: &str, typed: Option<&str>, within: Duration) -> anyhow::Result<Conn> {
    let silent =
        || anyhow!("OBS isn't answering at {address}: is it open, with its WebSocket server on?");
    let tcp = dial(address, within).map_err(|e| {
        if e.is::<std::io::Error>() {
            silent()
        } else {
            e.context(format!("connecting to {address}"))
        }
    })?;
    tcp.set_nodelay(true)?;
    // A frozen OBS stops reading: don't wait on it for good when sending, either.
    tcp.set_write_timeout(Some(within))?;
    // On Windows closing a socket doesn't wake a read that's already waiting, so reads end by
    // themselves too, just after the limit. Elsewhere it does, and a read ending early would trip
    // up TLS's handshake.
    #[cfg(windows)]
    tcp.set_read_timeout(Some(within + Duration::from_millis(50)))?;
    let limit = Limit::on(&tcp, within)?;
    let (mut ws, _) = tungstenite::client_tls(address, tcp).map_err(|e| match e {
        _ if limit.hit() => silent(),
        HandshakeError::Failure(tungstenite::Error::Io(_)) => silent(),
        HandshakeError::Failure(e) => anyhow!("connecting to {address}: {e}"),
        HandshakeError::Interrupted(_) => silent(),
    })?;
    let hello = match read_json(&mut ws) {
        _ if limit.hit() => return Err(silent()),
        hello => hello?.context("OBS didn't say hello")?,
    };
    if hello["op"] != 0 {
        bail!("that isn't an OBS WebSocket server (version 5)");
    }
    let mut identify = json!({ "rpcVersion": 1, "eventSubscriptions": NEWS });
    let asks = &hello["d"]["authentication"];
    if !asks.is_null() {
        let password = typed
            .map(str::to_owned)
            .or_else(|| secrets::get(secrets::OBS))
            .context("OBS wants a password: add it in Settings › Connections")?;
        identify["authentication"] = json!(answer(asks, &password)?);
    }
    ws.send(Message::Text(
        json!({ "op": 1, "d": identify }).to_string().into(),
    ))?;
    let identified = loop {
        match read_json(&mut ws) {
            Ok(Some(m)) => break m,
            _ if limit.hit() => bail!("OBS said hello, then stopped answering"),
            Ok(None) => continue,
            // OBS closes the connection on a wrong password.
            Err(_) => bail!("OBS turned the password down"),
        }
    };
    drop(limit);
    if identified["op"] != 2 {
        bail!("OBS didn't accept MisterHUB");
    }
    // Short from here on: what keys ask for waits while a read does.
    set_read_wait(&ws, READ_WAIT)?;
    Ok(Conn {
        ws,
        next_id: 0,
        waiting: Vec::new(),
        heard: Instant::now(),
        asked: None,
    })
}

impl Conn {
    fn request(&mut self, kind: &str, data: Json, after: After) -> anyhow::Result<()> {
        self.next_id += 1;
        let id = format!("{kind}#{}", self.next_id);
        let mut d = json!({ "requestType": kind, "requestId": id });
        if !data.is_null() {
            d["requestData"] = data;
        }
        self.ws
            .send(Message::Text(json!({ "op": 6, "d": d }).to_string().into()))?;
        self.waiting.push((id, after));
        Ok(())
    }

    /// Do what a key asks for.
    fn perform(&mut self, what: &ObsDo) -> anyhow::Result<()> {
        match what {
            ObsDo::Verb(ObsVerb::StudioMode) => {
                self.request("GetStudioModeEnabled", Json::Null, After::Studio)
            }
            ObsDo::Source(s) => {
                let on_air = seen().scene.clone();
                let Some(scene) = s.scene.clone().or(on_air) else {
                    let after = After::Do(what.clone());
                    return self.request("GetCurrentProgramScene", Json::Null, after);
                };
                let then = s.show.map_or(Then::Flip, Then::Set);
                self.item(scene, s.source.clone(), then)
            }
            ObsDo::Filter(f) => match f.on {
                Some(on) => self.set_filter(&f.source, &f.filter, on),
                None => self.filter(f.source.clone(), f.filter.clone(), true),
            },
            ObsDo::Transition(t) => {
                self.request(
                    "SetCurrentSceneTransition",
                    json!({ "transitionName": t.transition }),
                    After::Nothing,
                )?;
                let Some(ms) = t.duration else { return Ok(()) };
                self.request(
                    "SetCurrentSceneTransitionDuration",
                    json!({ "transitionDuration": ms }),
                    After::Nothing,
                )
            }
            _ => match request_for(what) {
                Some((kind, data)) => self.request(kind, data, After::Nothing),
                None => Ok(()),
            },
        }
    }

    fn item(&mut self, scene: String, source: String, then: Then) -> anyhow::Result<()> {
        self.request(
            "GetSceneItemId",
            json!({ "sceneName": scene, "sourceName": source }),
            After::Item {
                scene,
                source,
                then,
            },
        )
    }

    fn filter(&mut self, source: String, filter: String, flip: bool) -> anyhow::Result<()> {
        self.request(
            "GetSourceFilter",
            json!({ "sourceName": source, "filterName": filter }),
            After::Filter {
                source,
                filter,
                flip,
            },
        )
    }

    fn set_item(&mut self, scene: &str, id: i64, show: bool) -> anyhow::Result<()> {
        self.request(
            "SetSceneItemEnabled",
            json!({ "sceneName": scene, "sceneItemId": id, "sceneItemEnabled": show }),
            After::Nothing,
        )
    }

    fn set_filter(&mut self, source: &str, filter: &str, on: bool) -> anyhow::Result<()> {
        self.request(
            "SetSourceFilterEnabled",
            json!({ "sourceName": source, "filterName": filter, "filterEnabled": on }),
            After::Nothing,
        )
    }

    /// Ask about the things keys show that aren't known yet.
    fn look(&mut self) -> anyhow::Result<()> {
        let wanted = std::mem::take(&mut seen().wanted);
        for thing in wanted {
            match thing {
                Thing::Mute(name) => {
                    let data = json!({ "inputName": name });
                    self.request("GetInputMute", data, After::Mute(name))?;
                }
                Thing::Item { scene, source } => self.item(scene, source, Then::Look)?,
                Thing::Filter { source, filter } => self.filter(source, filter, false)?,
            }
        }
        Ok(())
    }

    /// Read whatever OBS has sent.
    fn pump(&mut self) -> anyhow::Result<()> {
        self.look()?;
        while let Some(m) = read_json(&mut self.ws)? {
            (self.heard, self.asked) = (Instant::now(), None);
            let d = &m["d"];
            match m["op"].as_u64() {
                Some(5) => {
                    let kind = d["eventType"].as_str().unwrap_or("");
                    if kind == "ExitStarted" {
                        bail!("OBS is quitting");
                    }
                    seen().news(kind, &d["eventData"]);
                    if kind == "StudioModeStateChanged" {
                        self.request("GetCurrentPreviewScene", Json::Null, After::Status)?;
                    }
                }
                Some(7) => self.answered(d)?,
                _ => {}
            }
        }
        match self.asked {
            Some(at) if at.elapsed() >= GONE => bail!("OBS stopped answering"),
            None if self.heard.elapsed() >= QUIET => {
                self.asked = Some(Instant::now());
                self.request("GetVersion", Json::Null, After::Nothing)
            }
            _ => Ok(()),
        }
    }

    fn answered(&mut self, d: &Json) -> anyhow::Result<()> {
        let id = d["requestId"].as_str().unwrap_or("");
        let Some(i) = self.waiting.iter().position(|(w, _)| w == id) else {
            return Ok(());
        };
        let (_, after) = self.waiting.remove(i);
        let kind = d["requestType"].as_str().unwrap_or("");
        let got = &d["responseData"];
        // Even if it can't say: then it's as good as off.
        match kind {
            "GetRecordStatus" => seen().told_recording = true,
            "GetStreamStatus" => seen().told_streaming = true,
            _ => {}
        }
        if d["requestStatus"]["result"].as_bool() != Some(true) {
            let comment = d["requestStatus"]["comment"]
                .as_str()
                .unwrap_or("it failed");
            match after {
                After::Reply(tx) => {
                    let _ = tx.send(Err(anyhow!(comment.to_owned())));
                }
                a if a.matters() => {
                    log!("OBS {kind}: {comment}");
                    trouble::tell(trouble::OBS, comment);
                }
                // It isn't there (any more).
                After::Mute(name) => {
                    seen().on.remove(&Thing::Mute(name));
                }
                After::Item { scene, source, .. } | After::Shown { scene, source, .. } => {
                    seen().on.remove(&Thing::Item { scene, source });
                }
                After::Filter { source, filter, .. } => {
                    seen().on.remove(&Thing::Filter { source, filter });
                }
                _ => {}
            }
            return Ok(());
        }
        match after {
            After::Nothing => {}
            After::Status => seen().status(kind, got),
            After::Reply(tx) => {
                let _ = tx.send(Ok(got.clone()));
            }
            After::Do(what) => {
                let mut s = seen();
                s.status(kind, got);
                let known = s.scene.is_some();
                drop(s);
                if known {
                    self.perform(&what)?;
                }
            }
            After::Item {
                scene,
                source,
                then,
            } => {
                let Some(id) = got["sceneItemId"].as_i64() else {
                    return Ok(());
                };
                seen().items.insert((scene.clone(), id), source.clone());
                if let Then::Set(show) = then {
                    return self.set_item(&scene, id, show);
                }
                let data = json!({ "sceneName": scene, "sceneItemId": id });
                let flip = matches!(then, Then::Flip);
                self.request(
                    "GetSceneItemEnabled",
                    data,
                    After::Shown {
                        scene,
                        source,
                        id,
                        flip,
                    },
                )?;
            }
            After::Shown {
                scene,
                source,
                id,
                flip,
            } => {
                let Some(on) = got["sceneItemEnabled"].as_bool() else {
                    return Ok(());
                };
                if flip {
                    self.set_item(&scene, id, !on)?;
                } else {
                    seen().on.insert(Thing::Item { scene, source }, on);
                }
            }
            After::Filter {
                source,
                filter,
                flip,
            } => {
                let Some(on) = got["filterEnabled"].as_bool() else {
                    return Ok(());
                };
                if flip {
                    self.set_filter(&source, &filter, !on)?;
                } else {
                    seen().on.insert(Thing::Filter { source, filter }, on);
                }
            }
            After::Mute(name) => {
                if let Some(on) = got["inputMuted"].as_bool() {
                    seen().on.insert(Thing::Mute(name), on);
                }
            }
            After::Studio => {
                if let Some(on) = got["studioModeEnabled"].as_bool() {
                    self.request(
                        "SetStudioModeEnabled",
                        json!({ "studioModeEnabled": !on }),
                        After::Nothing,
                    )?;
                }
            }
        }
        Ok(())
    }
}

impl Seen {
    /// The answer to one of the questions asked on connecting.
    fn status(&mut self, kind: &str, d: &Json) {
        let active = d["outputActive"].as_bool() == Some(true);
        let text = |k: &str| d[k].as_str().map(str::to_owned);
        match kind {
            "GetRecordStatus" => {
                self.recording = active;
                self.paused = d["outputPaused"].as_bool() == Some(true);
            }
            "GetStreamStatus" => self.streaming = active,
            "GetVirtualCamStatus" => self.virtualcam = active,
            "GetReplayBufferStatus" => self.replay_buffer = active,
            "GetStudioModeEnabled" => {
                self.studio_mode = d["studioModeEnabled"].as_bool() == Some(true);
            }
            // The second names are those of OBS 28 and 29.
            "GetCurrentProgramScene" => {
                self.scene = text("sceneName").or_else(|| text("currentProgramSceneName"));
            }
            "GetCurrentPreviewScene" => {
                self.preview = text("sceneName").or_else(|| text("currentPreviewSceneName"));
            }
            "GetSceneTransitionList" => self.transition = text("currentSceneTransitionName"),
            _ => {}
        }
    }

    /// Something changed in OBS.
    fn news(&mut self, kind: &str, d: &Json) {
        let active = d["outputActive"].as_bool() == Some(true);
        let text = |k: &str| d[k].as_str().map(str::to_owned);
        match kind {
            "RecordStateChanged" => {
                // A paused recording isn't "active", but it's still a recording.
                self.paused = d["outputState"] == "OBS_WEBSOCKET_OUTPUT_PAUSED";
                self.recording = active || self.paused;
            }
            "StreamStateChanged" => self.streaming = active,
            "VirtualcamStateChanged" => self.virtualcam = active,
            "ReplayBufferStateChanged" => self.replay_buffer = active,
            "StudioModeStateChanged" => {
                self.studio_mode = d["studioModeEnabled"].as_bool() == Some(true);
            }
            "CurrentProgramSceneChanged" => self.scene = text("sceneName"),
            "CurrentPreviewSceneChanged" => self.preview = text("sceneName"),
            "CurrentSceneTransitionChanged" => self.transition = text("transitionName"),
            "InputMuteStateChanged" => {
                if let (Some(name), Some(on)) = (text("inputName"), d["inputMuted"].as_bool()) {
                    self.on.insert(Thing::Mute(name), on);
                }
            }
            "SourceFilterEnableStateChanged" => {
                if let (Some(source), Some(filter), Some(on)) = (
                    text("sourceName"),
                    text("filterName"),
                    d["filterEnabled"].as_bool(),
                ) {
                    self.on.insert(Thing::Filter { source, filter }, on);
                }
            }
            "SceneItemEnableStateChanged" => {
                if let (Some(scene), Some(id), Some(on)) = (
                    text("sceneName"),
                    d["sceneItemId"].as_i64(),
                    d["sceneItemEnabled"].as_bool(),
                ) && let Some(source) = self.items.get(&(scene.clone(), id)).cloned()
                {
                    self.on.insert(Thing::Item { scene, source }, on);
                }
            }
            "SceneNameChanged" => {
                if self.scene == text("oldSceneName") {
                    self.scene = text("sceneName");
                }
                self.forget();
            }
            "SceneItemCreated"
            | "SceneItemRemoved"
            | "InputCreated"
            | "InputRemoved"
            | "InputNameChanged"
            | "SourceFilterCreated"
            | "SourceFilterRemoved"
            | "SourceFilterNameChanged"
            | "CurrentSceneCollectionChanged" => self.forget(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs the internet: wss:// gets through TLS (to a server that isn't OBS).
    #[test]
    #[ignore]
    fn wss_is_encrypted_with_the_systems_tls() {
        let e = connect("wss://echo.websocket.org")
            .err()
            .expect("not OBS")
            .to_string();
        assert!(!e.contains("TLS") && !e.contains("isn't answering"), "{e}");
    }

    /// Needs the internet: a quiet wss:// connection doesn't hold up what keys ask for.
    #[test]
    #[ignore]
    fn reads_over_wss_wait_only_briefly() {
        let (mut ws, _) = tungstenite::connect("wss://echo.websocket.org").unwrap();
        // The server may greet first; let that go by.
        set_read_wait(&ws, Duration::from_secs(2)).unwrap();
        while ws.read().is_ok() {}
        set_read_wait(&ws, READ_WAIT).unwrap();
        let asked = Instant::now();
        assert!(read_json(&mut ws).unwrap().is_none());
        assert!(asked.elapsed() < Duration::from_secs(1));
    }

    /// A server that takes one connection and hands it to `then`, and its address.
    fn server(then: impl FnOnce(TcpStream) + Send + 'static) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || then(l.accept().unwrap().0));
        format!("127.0.0.1:{port}")
    }

    /// Why connecting to `address` failed, which mustn't take long.
    fn gives_up(address: &str) -> String {
        let asked = Instant::now();
        let e = connect_within(address, Duration::from_millis(300))
            .err()
            .expect("no OBS there")
            .to_string();
        assert!(asked.elapsed() < Duration::from_secs(5), "{e}");
        e
    }

    #[test]
    fn obs_that_went_without_a_word_is_noticed() {
        let at = server(|s| {
            let mut ws = tungstenite::accept(s).unwrap();
            let say = |ws: &mut WebSocket<TcpStream>, op: u8, d: Json| {
                let text = json!({ "op": op, "d": d }).to_string();
                ws.send(Message::text(text)).unwrap();
            };
            say(&mut ws, 0, json!({}));
            ws.read().unwrap();
            say(&mut ws, 2, json!({}));
            // It answers once, then never again.
            let m = ws.read().unwrap();
            let m: Json = serde_json::from_str(m.to_text().unwrap()).unwrap();
            let id = &m["d"]["requestId"];
            let d = json!({ "requestId": id, "requestStatus": { "result": true } });
            say(&mut ws, 7, d);
            while ws.read().is_ok() {}
        });
        let mut c = shake_hands(&format!("ws://{at}"), None, Duration::from_secs(5)).unwrap();
        let ago = |d: Duration| Instant::now().checked_sub(d).unwrap();
        c.pump().unwrap();
        assert!(c.asked.is_none());
        c.heard = ago(QUIET);
        let since = Instant::now();
        c.pump().unwrap();
        assert!(c.asked.is_some());
        while c.asked.is_some() && since.elapsed() < Duration::from_secs(5) {
            c.pump().unwrap();
        }
        assert!(c.asked.is_none() && c.waiting.is_empty());
        c.heard = ago(QUIET);
        c.pump().unwrap();
        c.asked = Some(ago(GONE));
        assert!(c.pump().is_err());
    }

    #[test]
    fn a_silent_server_is_given_up_on() {
        let hold = |s: TcpStream| {
            std::thread::sleep(Duration::from_secs(10));
            drop(s);
        };
        // Before the WebSocket handshake, and before TLS's.
        for scheme in ["ws", "wss"] {
            let e = gives_up(&format!("{scheme}://{}", server(hold)));
            assert!(e.contains("isn't answering"), "{e}");
        }
        // Before the hello.
        let at = server(move |s| {
            hold(
                tungstenite::accept(s)
                    .unwrap()
                    .get_ref()
                    .try_clone()
                    .unwrap(),
            )
        });
        let e = gives_up(&format!("ws://{at}"));
        assert!(e.contains("isn't answering"), "{e}");
        // After it.
        let at = server(|s| {
            let mut ws = tungstenite::accept(s).unwrap();
            ws.send(Message::text(json!({ "op": 0, "d": {} }).to_string()))
                .unwrap();
            std::thread::sleep(Duration::from_secs(10));
        });
        let e = gives_up(&format!("ws://{at}"));
        assert!(e.contains("stopped answering"), "{e}");
    }

    /// For the tests that connect, one at a time: connecting starts what's on in OBS over, and
    /// that is kept in one place.
    static ONE_CONNECTION: Mutex<()> = Mutex::new(());

    #[test]
    fn a_connection_outlives_the_time_it_had_to_connect() {
        let _turn = ONE_CONNECTION.lock().unwrap_or_else(|e| e.into_inner());
        let at = server(|s| {
            let mut ws = tungstenite::accept(s).unwrap();
            for m in [json!({ "op": 0, "d": {} }), json!({ "op": 2, "d": {} })] {
                ws.send(Message::text(m.to_string())).unwrap();
            }
            while ws.read().is_ok() {}
        });
        let mut c = connect_within(&format!("ws://{at}"), Duration::from_millis(300)).unwrap();
        std::thread::sleep(Duration::from_millis(600));
        c.pump().unwrap();
        c.request("ToggleRecord", Json::Null, After::Nothing)
            .unwrap();
        c.pump().unwrap();
    }

    #[test]
    fn a_typed_password_is_the_one_tried() {
        let some = || crate::api::random_hex(8).unwrap();
        let (typed, salt, challenge) = (some(), some(), some());
        let at = || {
            let (typed, salt, challenge) = (typed.clone(), salt.clone(), challenge.clone());
            server(move |s| {
                let mut ws = tungstenite::accept(s).unwrap();
                let say = |ws: &mut WebSocket<TcpStream>, m: Json| {
                    ws.send(Message::text(m.to_string())).unwrap();
                };
                let asks = json!({ "salt": salt, "challenge": challenge });
                say(&mut ws, json!({ "op": 0, "d": { "authentication": asks } }));
                let read = |ws: &mut WebSocket<TcpStream>| -> Json {
                    serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
                };
                if read(&mut ws)["d"]["authentication"] != auth(&typed, &salt, &challenge) {
                    let _ = ws.close(None);
                    while ws.read().is_ok() {}
                    return;
                }
                say(&mut ws, json!({ "op": 2, "d": {} }));
                let id = read(&mut ws)["d"]["requestId"].clone();
                say(
                    &mut ws,
                    json!({ "op": 7, "d": { "requestType": "GetVersion", "requestId": id,
                        "requestStatus": { "result": true, "code": 100 },
                        "responseData": { "obsVersion": "31.0" } } }),
                );
                while ws.read().is_ok() {}
            })
        };
        let v = ask_with(&format!("ws://{}", at()), &typed, "GetVersion").unwrap();
        assert_eq!(v["obsVersion"], "31.0");
        let e = ask_with(&format!("ws://{}", at()), &some(), "GetVersion").unwrap_err();
        assert!(e.to_string().contains("turned the password down"), "{e}");
    }

    /// A stand-in for OBS with one webcam: answers what MisterHUB asks and tells its news.
    fn fake_obs(s: TcpStream) {
        let mut ws = tungstenite::accept(s).unwrap();
        let say = |ws: &mut WebSocket<TcpStream>, op: u8, d: Json| {
            ws.send(Message::text(json!({ "op": op, "d": d }).to_string()))
                .unwrap();
        };
        say(&mut ws, 0, json!({}));
        let (mut shown, mut blur, mut muted, mut studio) = (true, false, false, false);
        let mut scene = "Desk".to_owned();
        while let Ok(m) = ws.read() {
            let Ok(text) = m.to_text() else { continue };
            let Ok(m) = serde_json::from_str::<Json>(text) else {
                continue;
            };
            if m["op"] == 1 {
                assert_eq!(m["d"]["eventSubscriptions"], NEWS);
                say(&mut ws, 2, json!({}));
                continue;
            }
            let (kind, q) = (
                m["d"]["requestType"].as_str().unwrap().to_owned(),
                &m["d"]["requestData"],
            );
            let cam = q["sourceName"] == "Webcam";
            let mut news = None;
            let got = match kind.as_str() {
                "GetCurrentProgramScene" => Some(json!({ "sceneName": scene })),
                "GetSceneItemId" if cam && q["sceneName"] == "Desk" => {
                    Some(json!({ "sceneItemId": 7 }))
                }
                "GetSceneItemEnabled" if q["sceneItemId"] == 7 => {
                    Some(json!({ "sceneItemEnabled": shown }))
                }
                "SetSceneItemEnabled" if q["sceneItemId"] == 7 => {
                    shown = q["sceneItemEnabled"].as_bool().unwrap();
                    news = Some(("SceneItemEnableStateChanged", q.clone()));
                    Some(json!({}))
                }
                "GetSourceFilter" if cam && q["filterName"] == "Blur" => {
                    Some(json!({ "filterEnabled": blur }))
                }
                "SetSourceFilterEnabled" if cam => {
                    blur = q["filterEnabled"].as_bool().unwrap();
                    news = Some(("SourceFilterEnableStateChanged", q.clone()));
                    Some(json!({}))
                }
                "GetInputMute" => Some(json!({ "inputMuted": muted })),
                "ToggleInputMute" => {
                    muted = !muted;
                    news = Some((
                        "InputMuteStateChanged",
                        json!({ "inputName": q["inputName"], "inputMuted": muted }),
                    ));
                    Some(json!({ "inputMuted": muted }))
                }
                "GetStudioModeEnabled" => Some(json!({ "studioModeEnabled": studio })),
                "SetStudioModeEnabled" => {
                    studio = q["studioModeEnabled"].as_bool().unwrap();
                    news = Some(("StudioModeStateChanged", q.clone()));
                    Some(json!({}))
                }
                "SetCurrentProgramScene" => {
                    scene = q["sceneName"].as_str().unwrap().to_owned();
                    news = Some(("CurrentProgramSceneChanged", q.clone()));
                    Some(json!({}))
                }
                "ToggleRecordPause" => {
                    news = Some((
                        "RecordStateChanged",
                        json!({ "outputActive": false, "outputState": "OBS_WEBSOCKET_OUTPUT_PAUSED" }),
                    ));
                    Some(json!({}))
                }
                _ => None,
            };
            let status = json!({ "result": got.is_some(), "code": 100 });
            let id = &m["d"]["requestId"];
            say(
                &mut ws,
                7,
                json!({ "requestType": kind, "requestId": id, "requestStatus": status, "responseData": got }),
            );
            if let Some((kind, data)) = news {
                say(&mut ws, 5, json!({ "eventType": kind, "eventData": data }));
            }
        }
    }

    #[test]
    fn keys_change_and_follow_what_is_on() {
        let _turn = ONE_CONNECTION.lock().unwrap_or_else(|e| e.into_inner());
        let act = |t: &str| -> ObsDo {
            toml::from_str::<toml::Table>(&format!("v = {t}")).unwrap()["v"]
                .clone()
                .try_into()
                .unwrap()
        };
        let at = server(fake_obs);
        let mut c = connect_within(&format!("ws://{at}"), Duration::from_secs(5)).unwrap();
        let until = |c: &mut Conn, what: &ObsDo, want: bool| {
            let from = Instant::now();
            while on(what) != want {
                assert!(from.elapsed() < Duration::from_secs(5), "{what:?}: {want}");
                c.pump().unwrap();
            }
        };
        let desk = act(r#"{ scene = "Desk" }"#);
        let game = act(r#"{ scene = "Game" }"#);
        assert!(!connected(), "it hasn't said whether it's streaming yet");
        until(&mut c, &desk, true);
        assert!(connected());
        assert!(!on(&game));

        // Asked about, as nothing has changed yet; then followed as it's flipped.
        let cam = act(r#"{ source = "Webcam" }"#);
        let hide = act(r#"{ source = "Webcam", scene = "Desk", show = false }"#);
        until(&mut c, &cam, true);
        for shown in [false, true] {
            c.perform(&cam).unwrap();
            until(&mut c, &cam, shown);
            assert_eq!(on(&hide), !shown);
        }
        c.perform(&hide).unwrap();
        until(&mut c, &hide, true);
        assert!(!on(&cam));

        let blur = act(r#"{ filter = "Blur", source = "Webcam" }"#);
        assert!(matches!(blur, ObsDo::Filter(_)));
        c.perform(&blur).unwrap();
        until(&mut c, &blur, true);
        c.perform(&blur).unwrap();
        until(&mut c, &blur, false);

        let mute = act(r#"{ mute = "Mic/Aux" }"#);
        c.perform(&mute).unwrap();
        until(&mut c, &mute, true);
        let studio = act(r#""studio_mode""#);
        c.perform(&studio).unwrap();
        until(&mut c, &studio, true);

        // A paused recording is still one.
        let pause = act(r#""pause""#);
        c.perform(&pause).unwrap();
        until(&mut c, &pause, true);
        assert!(recording());

        // In another scene, a source that isn't there.
        c.perform(&game).unwrap();
        until(&mut c, &game, true);
        assert!(!on(&desk));
        assert!(!on(&cam));
        // Renaming things asks about them again.
        seen().news("InputNameChanged", &json!({}));
        assert!(on(&mute));
        assert_eq!(seen().wanted, [Thing::Mute("Mic/Aux".into())]);
        *seen() = Seen::default();
        assert!(!on(&mute));
    }

    #[test]
    fn addresses_need_a_scheme() {
        assert!(dial("127.0.0.1:4455", CONNECT_LIMIT).is_err());
        assert!(dial("http://127.0.0.1:4455", CONNECT_LIMIT).is_err());
    }

    #[test]
    fn base64_as_obs_expects() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn the_challenge_answer_depends_on_every_part() {
        let a = auth("password", "salt", "challenge");
        // A SHA-256 in base64.
        assert_eq!(a.len(), 44);
        assert!(a.ends_with('='));
        assert_ne!(a, auth("passwore", "salt", "challenge"));
        assert_ne!(a, auth("password", "salu", "challenge"));
        assert_ne!(a, auth("password", "salt", "challengf"));
        assert_eq!(a, auth("password", "salt", "challenge"));
    }

    #[test]
    fn no_answer_without_obs_salt_and_challenge() {
        let full = json!({ "salt": "salt", "challenge": "challenge" });
        assert_eq!(
            answer(&full, "password").unwrap(),
            auth("password", "salt", "challenge")
        );
        for asks in [
            json!({ "challenge": "challenge" }),
            json!({ "salt": "salt" }),
            json!({ "salt": "", "challenge": "challenge" }),
            json!({ "salt": 1, "challenge": "challenge" }),
            json!({}),
            json!(true),
        ] {
            assert!(answer(&asks, "password").is_err(), "{asks}");
        }
    }

    #[test]
    fn keys_ask_for_the_right_requests() {
        let scene: ObsDo = toml::from_str::<toml::Table>("v = { scene = 'Gaming' }").unwrap()["v"]
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(
            request_for(&scene),
            Some(("SetCurrentProgramScene", json!({ "sceneName": "Gaming" })))
        );
        let rec: ObsDo = toml::Value::String("record".into()).try_into().unwrap();
        assert_eq!(request_for(&rec).unwrap().0, "ToggleRecord");
    }
}
