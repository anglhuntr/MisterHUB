//! OBS Studio, through the WebSocket server built into OBS 28 and later (Tools › WebSocket
//! Server Settings), protocol version 5. One thread keeps the connection: it sends what keys
//! ask for and follows whether OBS is recording or streaming, for keys that look different
//! then. The server's password is kept in [`crate::secrets`].

use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{HandshakeError, Message, WebSocket};

use crate::config::{ObsDo, ObsVerb};
use crate::{log, secrets};

pub const DEFAULT_ADDRESS: &str = "ws://127.0.0.1:4455";

static RECORDING: AtomicBool = AtomicBool::new(false);
static STREAMING: AtomicBool = AtomicBool::new(false);

/// Whether OBS is recording, as last heard.
pub fn recording() -> bool {
    RECORDING.load(Ordering::Relaxed)
}

/// Whether OBS is streaming, as last heard.
pub fn streaming() -> bool {
    STREAMING.load(Ordering::Relaxed)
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

/// The request and its data for `what`.
fn request_for(what: &ObsDo) -> (&'static str, Json) {
    match what {
        ObsDo::Verb(ObsVerb::Record) => ("ToggleRecord", Json::Null),
        ObsDo::Verb(ObsVerb::Stream) => ("ToggleStream", Json::Null),
        ObsDo::Verb(ObsVerb::Pause) => ("ToggleRecordPause", Json::Null),
        ObsDo::Verb(ObsVerb::Replay) => ("SaveReplayBuffer", Json::Null),
        ObsDo::Verb(ObsVerb::Virtualcam) => ("ToggleVirtualCam", Json::Null),
        ObsDo::Scene { scene } => ("SetCurrentProgramScene", json!({ "sceneName": scene })),
        ObsDo::Mute { mute } => ("ToggleInputMute", json!({ "inputName": mute })),
    }
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

struct Conn {
    ws: Socket,
    next_id: u64,
    /// Requests waiting for their answer, by id.
    waiting: Vec<(String, Option<Sender<anyhow::Result<Json>>>)>,
}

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
                    set_flags(false, false);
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
                                Cmd::Do(_) | Cmd::Send(..) if !said_down => {
                                    log!("OBS: {e:#}")
                                }
                                _ => {}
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
                Cmd::Do(what) => {
                    let (req, data) = request_for(&what);
                    c.request(req, data, None)
                }
                Cmd::Send(req, data) => c.request(req, data, None),
                Cmd::Ask(req, data, tx) => c.request(&req, data, Some(tx)),
                Cmd::Address(_) => Ok(()),
            };
            if sent.is_err() {
                break;
            }
        }
        if let Err(e) = sent.and_then(|()| c.pump()) {
            log!("OBS: connection closed ({e:#})");
            for (_, tx) in c.waiting.drain(..) {
                if let Some(tx) = tx {
                    let _ = tx.send(Err(anyhow!("OBS closed the connection")));
                }
            }
            conn = None;
            set_flags(false, false);
        }
    }
}

fn set_flags(recording: bool, streaming: bool) {
    RECORDING.store(recording, Ordering::Relaxed);
    STREAMING.store(streaming, Ordering::Relaxed);
}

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

fn base64(bytes: &[u8]) -> String {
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
    let mut identify = json!({ "rpcVersion": 1, "eventSubscriptions": 1 << 6 });
    let asks = &hello["d"]["authentication"];
    if !asks.is_null() {
        let password = secrets::get(secrets::OBS)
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
    let mut c = Conn {
        ws,
        next_id: 0,
        waiting: Vec::new(),
    };
    c.request("GetRecordStatus", Json::Null, None)?;
    c.request("GetStreamStatus", Json::Null, None)?;
    Ok(c)
}

impl Conn {
    fn request(
        &mut self,
        kind: &str,
        data: Json,
        reply: Option<Sender<anyhow::Result<Json>>>,
    ) -> anyhow::Result<()> {
        self.next_id += 1;
        let id = format!("{kind}#{}", self.next_id);
        let mut d = json!({ "requestType": kind, "requestId": id });
        if !data.is_null() {
            d["requestData"] = data;
        }
        self.ws
            .send(Message::Text(json!({ "op": 6, "d": d }).to_string().into()))?;
        self.waiting.push((id, reply));
        Ok(())
    }

    /// Read whatever OBS has sent.
    fn pump(&mut self) -> anyhow::Result<()> {
        while let Some(m) = read_json(&mut self.ws)? {
            let d = &m["d"];
            match m["op"].as_u64() {
                Some(5) => {
                    let active = d["eventData"]["outputActive"].as_bool();
                    match (d["eventType"].as_str(), active) {
                        (Some("RecordStateChanged"), Some(a)) => {
                            RECORDING.store(a, Ordering::Relaxed)
                        }
                        (Some("StreamStateChanged"), Some(a)) => {
                            STREAMING.store(a, Ordering::Relaxed)
                        }
                        (Some("ExitStarted"), _) => bail!("OBS is quitting"),
                        _ => {}
                    }
                }
                Some(7) => self.answered(d),
                _ => {}
            }
        }
        Ok(())
    }

    fn answered(&mut self, d: &Json) {
        let id = d["requestId"].as_str().unwrap_or("");
        let Some(i) = self.waiting.iter().position(|(w, _)| w == id) else {
            return;
        };
        let (_, reply) = self.waiting.remove(i);
        let ok = d["requestStatus"]["result"].as_bool() == Some(true);
        let kind = d["requestType"].as_str().unwrap_or("");
        if ok {
            let active = d["responseData"]["outputActive"].as_bool();
            match (kind, active) {
                ("GetRecordStatus", Some(a)) => RECORDING.store(a, Ordering::Relaxed),
                ("GetStreamStatus", Some(a)) => STREAMING.store(a, Ordering::Relaxed),
                _ => {}
            }
        }
        let comment = d["requestStatus"]["comment"]
            .as_str()
            .unwrap_or("it failed")
            .to_owned();
        match reply {
            Some(tx) => {
                let _ = tx.send(if ok {
                    Ok(d["responseData"].clone())
                } else {
                    Err(anyhow!(comment))
                });
            }
            None if !ok => log!("OBS {kind}: {comment}"),
            None => {}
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

    #[test]
    fn a_connection_outlives_the_time_it_had_to_connect() {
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
        c.request("ToggleRecord", Json::Null, None).unwrap();
        c.pump().unwrap();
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
            ("SetCurrentProgramScene", json!({ "sceneName": "Gaming" }))
        );
        let rec: ObsDo = toml::Value::String("record".into()).try_into().unwrap();
        assert_eq!(request_for(&rec).0, "ToggleRecord");
    }
}
