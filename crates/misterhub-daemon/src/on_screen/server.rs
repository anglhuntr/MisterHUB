//! The page's web server: a few files, and one WebSocket for each page that's open.
//!
//! It listens on this computer only until phones are turned on. Nobody gets anywhere without
//! proving they have a key (see [`super::phones`]), and from then on everything both sides say
//! is sealed ([`super::seal`]). The page's own files aren't: someone able to change the network's
//! traffic could give out others in their place, so it's still for networks you trust, and the
//! guide says so.
//!
//! Over the WebSocket, both start in the open, with texts: the page gets `hello` with a number,
//! and answers with its own number and its proof, or gets `no`. The rest is binary, and sealed.
//! The page gets JSON (`in`, `full`, `no`, `state`, `sent`, `hi`, `bye`) and pictures: the place, the
//! kind (0 nothing, 1 a colour, 2 a JPEG), then the colour or JPEG. It sends JSON: `{"down":"key:3"}`, `{"up":"key:3"}`, `{"turn":"dial","by":1}`,
//! `{"fader":2,"level":40}`, `{"profile":"Media"}`, `{"page":1}`, `{"got":n}` and `{"t":"hi"}`,
//! which is answered with the same, so the page can tell the connection is alive.

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Context;
use serde_json::{Value as Json, json};
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::{Message, WebSocket};

use super::phones::{self, Store};
use super::seal::Seal;
use super::sheet::{Ask, Look, On, PLACES, Shared};
use crate::api::{random_hex, same};
use crate::log;

/// The longest message a page sends.
const MAX_MESSAGE: usize = 4096;
/// The most a request's headers take.
const MAX_HEAD: usize = 8192;
/// Connections from other computers that haven't proved who they are, at once, and how many of
/// them may be one computer's.
const MOST_WAITING: usize = 8;
const MOST_WAITING_EACH: usize = 3;
/// Pages open at once.
const MOST_VIEWERS: usize = 12;
/// A page says something every two seconds; one not heard from for this long is gone.
const SILENT: Duration = Duration::from_secs(8);
/// One not heard from for this long isn't holding anything down any more, as far as is known: a
/// key that repeats mustn't go on when a phone drops off the network. Two of what it says may be
/// late, as they can be on Wi-Fi, without a key held to talk going up.
const LETS_GO: Duration = Duration::from_secs(5);
/// How long someone has to send a request, or to prove who they are.
const PATIENCE: Duration = Duration::from_secs(10);

struct Ctx {
    shared: Arc<Shared>,
    phones: Store,
    /// Whether other computers may connect.
    open: bool,
    /// The key of the window on this computer, once there is one.
    window: Arc<std::sync::Mutex<Option<String>>>,
    stop: AtomicBool,
    /// It stops because MisterHUB is quitting, so there's no point in trying again.
    quitting: AtomicBool,
    /// Where the connections that haven't proved who they are come from.
    waiting: std::sync::Mutex<Vec<IpAddr>>,
}

/// The running server. Dropping it stops it; the pages then try again until there's another.
pub struct Server {
    ctx: Arc<Ctx>,
    pub port: u16,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Stop, and tell every page that MisterHUB is quitting.
    pub fn quit(self) {
        self.ctx.quitting.store(true, Ordering::SeqCst);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.ctx.stop.store(true, Ordering::SeqCst);
        // Wake the thread waiting for connections.
        let here = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let _ = TcpStream::connect_timeout(&here, Duration::from_millis(500));
        // Its port must be free again before the next one starts. The service waits here, so
        // never for long.
        let since = Instant::now();
        while self.thread.as_ref().is_some_and(|t| !t.is_finished())
            && since.elapsed() < Duration::from_millis(500)
        {
            std::thread::sleep(Duration::from_millis(2));
        }
        let since = Instant::now();
        while self.ctx.shared.viewers.load(Ordering::SeqCst) > 0
            && since.elapsed() < Duration::from_millis(400)
        {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Start listening on `port` (0: any that's free), for other computers too when `open`.
pub fn start(
    port: u16,
    open: bool,
    shared: Arc<Shared>,
    window: Arc<std::sync::Mutex<Option<String>>>,
    phones: Store,
) -> anyhow::Result<Server> {
    let at = if open {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    let listeners = bind(at, port).with_context(|| format!("listening on {at}:{port}"))?;
    start_on(listeners, open, shared, window, phones)
}

/// Listen on `port` for this program alone. Windows and macOS otherwise let one program have it on
/// every address and another on 127.0.0.1, where the on-screen window would then give the other
/// its key.
#[cfg(windows)]
fn bind(at: Ipv4Addr, port: u16) -> std::io::Result<Vec<TcpListener>> {
    use std::os::windows::io::FromRawSocket;
    use windows::Win32::Networking::WinSock::{
        AF_INET, IN_ADDR, IN_ADDR_0, INVALID_SOCKET, IPPROTO_TCP, SO_EXCLUSIVEADDRUSE, SOCK_STREAM,
        SOCKADDR, SOCKADDR_IN, SOL_SOCKET, WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED,
        WSAGetLastError, WSASocketW, bind, listen, setsockopt,
    };
    let last = || std::io::Error::from_raw_os_error(unsafe { WSAGetLastError() }.0);
    // The standard library gets Windows' sockets ready on its first one.
    drop(std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?);
    unsafe {
        let flags = WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT;
        let s = WSASocketW(
            AF_INET.0.into(),
            SOCK_STREAM.0,
            IPPROTO_TCP.0,
            None,
            0,
            flags,
        )
        .map_err(|_| last())?;
        if s == INVALID_SOCKET {
            return Err(last());
        }
        // Closes it if anything below fails.
        let listener = TcpListener::from_raw_socket(s.0 as _);
        let on = 1i32.to_ne_bytes();
        if setsockopt(s, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, Some(&on)) != 0 {
            return Err(last());
        }
        let addr = SOCKADDR_IN {
            sin_family: AF_INET,
            sin_port: port.to_be(),
            sin_addr: IN_ADDR {
                S_un: IN_ADDR_0 {
                    S_addr: u32::from_ne_bytes(at.octets()),
                },
            },
            sin_zero: [0; 8],
        };
        let len = size_of::<SOCKADDR_IN>() as i32;
        if bind(s, (&raw const addr).cast::<SOCKADDR>(), len) != 0 || listen(s, 64) != 0 {
            return Err(last());
        }
        Ok(vec![listener])
    }
}

/// macOS has no way to ask for a port alone, but nobody else can have 127.0.0.1 while this
/// program does: there it listens on that too. (Linux refuses the second, whoever asks.)
#[cfg(unix)]
fn bind(at: Ipv4Addr, port: u16) -> std::io::Result<Vec<TcpListener>> {
    if !cfg!(target_os = "macos") || !at.is_unspecified() {
        return Ok(vec![TcpListener::bind((at, port))?]);
    }
    let here = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    let all = TcpListener::bind((at, here.local_addr()?.port()))?;
    // Whoever connected may be gone by the time it's their turn: don't wait for them.
    here.set_nonblocking(true)?;
    all.set_nonblocking(true)?;
    Ok(vec![here, all])
}

/// The next connection to any of `listeners`.
#[cfg(unix)]
fn accept(listeners: &[TcpListener]) -> std::io::Result<TcpStream> {
    use std::os::fd::AsRawFd;
    if let [one] = listeners {
        return Ok(one.accept()?.0);
    }
    let mut fds: Vec<libc::pollfd> = listeners
        .iter()
        .map(|l| libc::pollfd {
            fd: l.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    loop {
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        for (l, _) in listeners.iter().zip(&fds).filter(|(_, f)| f.revents != 0) {
            match l.accept() {
                Ok((stream, _)) => {
                    // On macOS it takes after its listener.
                    stream.set_nonblocking(false)?;
                    return Ok(stream);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(windows)]
fn accept(listeners: &[TcpListener]) -> std::io::Result<TcpStream> {
    Ok(listeners[0].accept()?.0)
}

fn start_on(
    listeners: Vec<TcpListener>,
    open: bool,
    shared: Arc<Shared>,
    window: Arc<std::sync::Mutex<Option<String>>>,
    phones: Store,
) -> anyhow::Result<Server> {
    let port = listeners[0].local_addr()?.port();
    let ctx = Arc::new(Ctx {
        shared,
        phones,
        open,
        window,
        stop: AtomicBool::new(false),
        quitting: AtomicBool::new(false),
        waiting: std::sync::Mutex::default(),
    });
    let mine = ctx.clone();
    let thread = std::thread::Builder::new()
        .name("on-screen".into())
        .spawn(move || listen(&listeners, &mine))?;
    Ok(Server {
        ctx,
        port,
        thread: Some(thread),
    })
}

fn listen(listeners: &[TcpListener], ctx: &Arc<Ctx>) {
    loop {
        let stream = accept(listeners);
        if ctx.stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else {
            // Such as too many files open: don't spin.
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        let Ok(peer) = stream.peer_addr() else {
            continue;
        };
        let local = peer.ip().is_loopback();
        // Strangers on the network can't use up every thread, or keep this computer's own
        // window out.
        let Some(waiting) = Waiting::new(ctx, (!local).then_some(peer.ip())) else {
            continue;
        };
        let _ = std::thread::Builder::new()
            .name("on-screen-page".into())
            .spawn(move || serve(stream, peer.ip(), waiting));
    }
}

/// Counts a connection that hasn't proved who it is, until it does or ends.
struct Waiting {
    ctx: Arc<Ctx>,
    counted: Option<IpAddr>,
}

impl Waiting {
    /// None when too many wait already. This computer's own (`from` None) aren't counted.
    fn new(ctx: &Arc<Ctx>, from: Option<IpAddr>) -> Option<Self> {
        if let Some(ip) = from {
            let mut waiting = ctx.waiting.lock().unwrap_or_else(|e| e.into_inner());
            if waiting.len() >= MOST_WAITING
                || waiting.iter().filter(|w| **w == ip).count() >= MOST_WAITING_EACH
            {
                return None;
            }
            waiting.push(ip);
        }
        Some(Self {
            ctx: ctx.clone(),
            counted: from,
        })
    }

    fn done(&mut self) {
        if let Some(ip) = self.counted.take() {
            let mut waiting = self.ctx.waiting.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(i) = waiting.iter().position(|w| *w == ip) {
                waiting.swap_remove(i);
            }
        }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.done();
    }
}

fn serve(mut stream: TcpStream, peer: IpAddr, waiting: Waiting) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(PATIENCE));
    let _ = stream.set_write_timeout(Some(PATIENCE));
    let Some(head) = peek_head(&stream) else {
        return;
    };
    let head = String::from_utf8_lossy(&head).into_owned();
    let wants_socket =
        header(&head, "upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket"));
    if wants_socket {
        page(stream, peer, waiting);
        return;
    }
    // Read what was only looked at, so closing doesn't cut the answer off.
    let mut read = vec![0; head_len(&head)];
    if stream.read_exact(&mut read).is_err() {
        return;
    }
    let _ = stream.write_all(&answer(&head));
    let _ = stream.shutdown(std::net::Shutdown::Write);
    // The browser closes when it has it all.
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.read(&mut [0; 64]);
}

/// A request's first line and headers, left in the stream for whoever reads it next.
fn peek_head(stream: &TcpStream) -> Option<Vec<u8>> {
    let started = Instant::now();
    let mut buf = vec![0; MAX_HEAD];
    let mut had = 0;
    while started.elapsed() < PATIENCE {
        let n = stream.peek(&mut buf).ok().filter(|&n| n > 0)?;
        if buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
            buf.truncate(n);
            return Some(buf);
        }
        if n == MAX_HEAD {
            return None;
        }
        if n == had {
            std::thread::sleep(Duration::from_millis(20));
        }
        had = n;
    }
    None
}

fn head_len(head: &str) -> usize {
    head.find("\r\n\r\n").map_or(head.len(), |i| i + 4)
}

/// The header `name` (in lower case) of a request.
fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head[..head_len(head)]
        .lines()
        .skip(1)
        .filter_map(|l| l.split_once(':'))
        .find(|(n, _)| n.trim().eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim())
}

/// The answer to a plain request: one of the page's files.
fn answer(head: &str) -> Vec<u8> {
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let (method, path) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let path = path.split(['?', '#']).next().unwrap_or("");
    let host = header(head, "host")
        .filter(|h| {
            h.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".:-[]".contains(&b))
        })
        .unwrap_or("");
    let found = if method == "GET" {
        super::file(path)
    } else {
        None
    };
    let (status, mime, body) = match found {
        Some((mime, body)) => ("200 OK", mime, body),
        None => ("404 Not Found", "text/plain", (&b"Not here"[..]).into()),
    };
    // Only its own files, and its own socket (some browsers want that spelled out).
    let policy = format!(
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; \
         connect-src 'self' ws://{host}; base-uri 'none'; form-action 'none'; \
         frame-ancestors 'none'"
    );
    let mut out = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\
         Content-Security-Policy: {policy}\r\nX-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(&body);
    out
}

/// Whether a page at `origin` is one this server gave out, not some other site's.
fn own_page(origin: Option<&str>, host: Option<&str>) -> bool {
    match (origin, host) {
        (Some(o), Some(h)) => o.eq_ignore_ascii_case(&format!("http://{h}")),
        _ => false,
    }
}

type Socket = WebSocket<TcpStream>;

/// A page that has proved who it is.
struct Line {
    ws: Socket,
    /// To the page, and from it.
    to: Seal,
    from: Seal,
}

impl Line {
    fn send(&mut self, plain: &[u8]) -> bool {
        self.to
            .seal(plain)
            .is_some_and(|m| self.ws.send(Message::binary(m)).is_ok())
    }

    fn say(&mut self, j: &Json) -> bool {
        self.send(j.to_string().as_bytes())
    }
}

/// Closes a connection that hasn't proved who it is in time, however it's spending it: one that
/// sends a byte now and then never runs out a read's own time.
struct Deadline(std::sync::mpsc::Sender<()>);

impl Deadline {
    fn new(stream: &TcpStream, after: Duration) -> Option<Self> {
        let stream = stream.try_clone().ok()?;
        let (met, waits) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("on-screen-deadline".into())
            .spawn(move || {
                if waits.recv_timeout(after) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
            })
            .ok()?;
        Some(Self(met))
    }

    fn met(self) {
        let _ = self.0.send(());
    }
}

/// One page, from its handshake until it closes.
fn page(stream: TcpStream, peer: IpAddr, mut waiting: Waiting) {
    let ctx = waiting.ctx.clone();
    let check = |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
        let get = |n: &str| req.headers().get(n).and_then(|v| v.to_str().ok());
        if own_page(get("Origin"), get("Host")) {
            return Ok(resp);
        }
        let mut e = ErrorResponse::new(Some("not allowed".into()));
        *e.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
        Err(e)
    };
    let config = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let Some(deadline) = Deadline::new(&stream, PATIENCE) else {
        return;
    };
    let Ok(mut ws) = tungstenite::accept_hdr_with_config(stream, check, Some(config)) else {
        return;
    };
    let Some((who, to, from)) = let_in(&mut ws, peer, &ctx) else {
        let _ = ws.send(Message::text(json!({ "t": "no" }).to_string()));
        let _ = ws.close(None);
        return;
    };
    deadline.met();
    waiting.done();
    let mut line = Line { ws, to, from };
    let new = matches!(&who, Who::Phone(k) if k.new);
    if ctx.shared.viewers.load(Ordering::SeqCst) >= MOST_VIEWERS {
        line.say(&json!({ "t": "full", "new": new }));
        return;
    }
    let what = match &who {
        Who::Window => "the on-screen hub".to_owned(),
        Who::Phone(k) => format!("phone {:?}", k.name),
    };
    log!("{what}: connected");
    if line.say(&json!({ "t": "in", "new": new, "window": matches!(who, Who::Window) })) {
        let _viewer = Viewer::new(&ctx.shared);
        let mut held = Vec::new();
        show(&mut line, &who, &ctx, &mut held);
        // Whatever it held down is let go with it.
        for on in held {
            ctx.shared.press(on, false);
        }
    }
    log!("{what}: gone");
}

/// Counts a page while it's open.
struct Viewer<'a>(&'a Shared);

impl<'a> Viewer<'a> {
    fn new(s: &'a Shared) -> Self {
        s.viewers.fetch_add(1, Ordering::SeqCst);
        Self(s)
    }
}

impl Drop for Viewer<'_> {
    fn drop(&mut self) {
        self.0.viewers.fetch_sub(1, Ordering::SeqCst);
    }
}

enum Who {
    /// The window on this computer.
    Window,
    Phone(phones::Known),
}

/// Ask the page to prove it has a key, and work out what seals the rest: to it, and from it.
fn let_in(ws: &mut Socket, peer: IpAddr, ctx: &Ctx) -> Option<(Who, Seal, Seal)> {
    let nonce = random_hex(16).ok()?;
    let hello = json!({ "t": "hello", "nonce": nonce });
    ws.send(Message::text(hello.to_string())).ok()?;
    let asked = Instant::now();
    let text = loop {
        // Pings don't buy more time.
        if asked.elapsed() > PATIENCE {
            return None;
        }
        match ws.read().ok()? {
            Message::Text(t) => break t,
            Message::Ping(_) | Message::Pong(_) => {}
            _ => return None,
        }
    };
    let got: Json = serde_json::from_str(text.as_str()).ok()?;
    let proof = got["proof"].as_str()?;
    // Its number too, so nobody can play it what MisterHUB said to it another time.
    let both = format!("{nonce} {}", got["nonce"].as_str()?);
    let sealed = |who, key: &str| {
        let (to, from) = phones::session(key, &both);
        Some((who, Seal::new(&to), Seal::new(&from)))
    };
    if peer.is_loopback() {
        let key = ctx.window.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(k) = key.filter(|k| same(&phones::proof(k, &both), proof)) {
            return sealed(Who::Window, &k);
        }
    }
    if !ctx.open {
        return None;
    }
    match ctx
        .phones
        .check(&both, proof, got["name"].as_str().unwrap_or(""))
    {
        Ok(k) => k.and_then(|k| {
            let key = k.key.clone();
            sealed(Who::Phone(k), &key)
        }),
        Err(e) => {
            log!("letting a phone in: {e:#}");
            None
        }
    }
}

/// Send the page what changes and pass on what's pressed on it, until either side goes.
fn show(line: &mut Line, who: &Who, ctx: &Ctx, held: &mut Vec<On>) {
    let _ = line
        .ws
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(10)));
    // Whether a new phone has shown that it knows it's in.
    let mut settled = false;
    let mut seen = [None; PLACES];
    let mut state = 0;
    let mut heard = Instant::now();
    let mut checked = Instant::now();
    // Pictures go out in batches; the next waits until the page has the last, so on a slow
    // network it skips pictures rather than fall behind.
    let (mut batch, mut got) = (0u64, 0u64);
    loop {
        if ctx.stop.load(Ordering::SeqCst) {
            if ctx.quitting.load(Ordering::SeqCst) {
                line.say(&json!({ "t": "bye" }));
            }
            let _ = line.ws.close(None);
            return;
        }
        loop {
            match line.ws.read() {
                Ok(Message::Binary(b)) => {
                    // Not from the page, or not as it sent it.
                    let Some(said) = line.from.open(&b) else {
                        return;
                    };
                    heard = Instant::now();
                    if let Who::Phone(k) = who
                        && k.new
                        && !std::mem::replace(&mut settled, true)
                        && let Err(e) = ctx.phones.settle(&k.id)
                    {
                        log!("using up the invitation: {e:#}");
                    }
                    if let Ok(j) = serde_json::from_slice::<Json>(&said) {
                        if let Some(n) = j["got"].as_u64() {
                            got = n;
                        }
                        // `{"hi":1}` is how pages from before 0.3.8 say it.
                        if (j["t"] == "hi" || !j["hi"].is_null())
                            && !line.say(&json!({ "t": "hi" }))
                        {
                            return;
                        }
                        take(&j, &ctx.shared, held);
                    }
                }
                // Nothing is said in the open any more.
                Ok(Message::Close(_) | Message::Text(_)) => return,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    break;
                }
                Err(_) => return,
            }
            // Someone who never stops sending doesn't keep the pictures from going out.
            if checked.elapsed() > Duration::from_secs(2) {
                break;
            }
        }
        if heard.elapsed() > SILENT {
            return;
        }
        if heard.elapsed() > LETS_GO {
            for on in held.drain(..) {
                ctx.shared.press(on, false);
            }
        }
        if checked.elapsed() > Duration::from_secs(2) {
            checked = Instant::now();
            if let Who::Phone(k) = who
                && !ctx.phones.has(&k.id)
            {
                // Removed in Settings.
                line.say(&json!({ "t": "no" }));
                let _ = line.ws.close(None);
                return;
            }
        }
        if let Some(s) = ctx.shared.state(&mut state)
            && !line.send(s.as_bytes())
        {
            return;
        }
        if got < batch {
            continue;
        }
        let pictures = ctx.shared.changed(&mut seen);
        if pictures.is_empty() {
            continue;
        }
        for (place, look) in pictures {
            let mut data = vec![place];
            match look {
                Look::Clear => data.push(0),
                Look::Color(rgb) => {
                    data.push(1);
                    data.extend(rgb);
                }
                Look::Jpeg(jpeg) => {
                    data.push(2);
                    data.extend_from_slice(&jpeg);
                }
            }
            if !line.send(&data) {
                return;
            }
        }
        batch += 1;
        if !line.say(&json!({ "t": "sent", "n": batch })) {
            return;
        }
    }
}

/// Do what a message from the page says.
fn take(j: &Json, shared: &Shared, held: &mut Vec<On>) {
    let on = |field: &str| j[field].as_str().and_then(On::parse);
    if let Some(on) = on("down")
        && !held.contains(&on)
        && shared.press(on, true)
    {
        held.push(on);
    }
    if let Some(on) = on("up")
        && let Some(i) = held.iter().position(|h| *h == on)
    {
        held.remove(i);
        shared.press(on, false);
    }
    if let Some(on) = on("turn")
        && let Some(by) = j["by"].as_i64()
    {
        shared.turn(on, by);
    }
    if let (Some(n), Some(level)) = (j["fader"].as_u64(), j["level"].as_u64())
        && (1..=5).contains(&n)
    {
        shared.slide(n as usize - 1, level.min(100) as u8);
    }
    if let Some(name) = j["profile"].as_str() {
        shared.ask(Ask::Profile(name.to_owned()));
    }
    if let Some(n) = j["page"].as_u64() {
        shared.ask(Ask::Page(n.min(1000) as usize));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use misterhub_proto::input::Event;
    use tungstenite::client::IntoClientRequest;
    use tungstenite::stream::MaybeTlsStream;

    /// A page, and what seals its messages once it's proved itself.
    struct Client {
        ws: WebSocket<MaybeTlsStream<TcpStream>>,
        ways: Option<(Seal, Seal)>,
    }

    impl Client {
        /// The next message, opened, and whether it was sealed.
        fn hear(&mut self) -> (Vec<u8>, bool) {
            loop {
                match self.ws.read().unwrap() {
                    Message::Text(t) => return (t.as_str().into(), false),
                    Message::Binary(b) => {
                        let (to, _) = self.ways.as_mut().unwrap();
                        return (to.open(&b).unwrap(), true);
                    }
                    Message::Close(_) => panic!("closed"),
                    _ => {}
                }
            }
        }

        fn say(&mut self, text: &str) {
            let (_, from) = self.ways.as_mut().unwrap();
            let sealed = from.seal(text.as_bytes()).unwrap();
            self.ws.send(Message::binary(sealed)).unwrap();
        }
    }

    /// On this computer only: phones aren't let in.
    fn server(window: Option<&str>) -> (Server, Arc<Shared>) {
        let (shared, _asks) = Shared::new();
        let window = Arc::new(std::sync::Mutex::new(window.map(str::to_owned)));
        let phones = Store::Memory(Default::default());
        let s = start(0, false, shared.clone(), window, phones).unwrap();
        (s, shared)
    }

    fn connect(port: u16, origin: &str) -> Option<Client> {
        let mut req = format!("ws://127.0.0.1:{port}/ws")
            .into_client_request()
            .unwrap();
        req.headers_mut().insert("Origin", origin.parse().unwrap());
        let (ws, _) = tungstenite::connect(req).ok()?;
        if let MaybeTlsStream::Plain(s) = ws.get_ref() {
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        }
        Some(Client { ws, ways: None })
    }

    fn json_of(ws: &mut Client) -> Json {
        loop {
            let (said, _) = ws.hear();
            // Not a picture.
            if said[0] == b'{' {
                return serde_json::from_slice(&said).unwrap();
            }
        }
    }

    fn prove(ws: &mut Client, key: &str) -> Json {
        let hello = json_of(ws);
        let mine = random_hex(16).unwrap();
        let both = format!("{} {mine}", hello["nonce"].as_str().unwrap());
        let answer = json!({ "proof": phones::proof(key, &both), "nonce": mine, "name": "Test" });
        ws.ws.send(Message::text(answer.to_string())).unwrap();
        let (to, from) = phones::session(key, &both);
        ws.ways = Some((Seal::new(&to), Seal::new(&from)));
        let (said, sealed) = ws.hear();
        let said: Json = serde_json::from_slice(&said).unwrap();
        // Only being turned away is said in the open.
        assert_eq!(sealed, said["t"] != "no", "{said}");
        said
    }

    fn get(port: u16, path: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes())
            .unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).unwrap();
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn gives_out_its_own_files_only() {
        let (s, _) = server(None);
        let home = get(s.port, "/?x");
        assert!(home.starts_with("HTTP/1.1 200"), "{home}");
        assert!(home.contains("<html"));
        assert!(home.contains(&format!("ws://127.0.0.1:{}", s.port)));
        assert!(get(s.port, "/app.js").contains("text/javascript"));
        assert!(get(s.port, "/../Cargo.toml").starts_with("HTTP/1.1 404"));
        assert!(get(s.port, "/config.toml").starts_with("HTTP/1.1 404"));
    }

    #[test]
    fn a_phone_is_let_in_until_it_is_removed() {
        // Listening on this computer only, which is all a test may do without a firewall asking.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (shared, _asks) = Shared::new();
        let phones = Store::Memory(Default::default());
        let s = start_on(vec![listener], true, shared, Default::default(), phones).unwrap();
        let origin = format!("http://127.0.0.1:{}", s.port);
        let link = s.ctx.phones.invite().unwrap();
        let mut phone = connect(s.port, &origin).unwrap();
        let answer = prove(&mut phone, &link);
        assert_eq!(answer["t"], "in", "{answer}");
        assert_eq!(answer["new"], true);
        assert_eq!(answer["window"], false);
        // The link was for one phone, once that has shown that it's in.
        phone.say(r#"{"t":"hi"}"#);
        while json_of(&mut phone)["t"] != "hi" {}
        let mut other = connect(s.port, &origin).unwrap();
        assert_eq!(prove(&mut other, &link)["t"], "no");
        let Store::Memory(book) = &s.ctx.phones else {
            unreachable!()
        };
        let id = book.lock().unwrap().phones[0].id.clone();
        s.ctx.phones.remove(&id).unwrap();
        while json_of(&mut phone)["t"] != "no" {}
    }

    #[test]
    fn one_computer_cant_keep_others_waiting() {
        let (s, _) = server(None);
        let (a, b) = (IpAddr::from([10, 0, 0, 1]), IpAddr::from([10, 0, 0, 2]));
        let mut from_a: Vec<_> = (0..5).map(|_| Waiting::new(&s.ctx, Some(a))).collect();
        assert_eq!(from_a.iter().flatten().count(), MOST_WAITING_EACH);
        assert!(Waiting::new(&s.ctx, Some(b)).is_some());
        from_a.clear();
        assert!(Waiting::new(&s.ctx, Some(a)).is_some());
        assert!(s.ctx.waiting.lock().unwrap().is_empty());
    }

    /// Not on Windows, whose firewall would ask about it.
    #[cfg(unix)]
    #[test]
    fn open_to_the_network_it_still_answers_here_and_stops() {
        let (shared, _asks) = Shared::new();
        let phones = Store::Memory(Default::default());
        let window = Arc::new(std::sync::Mutex::new(Some("k".to_owned())));
        let s = start(0, true, shared, window, phones).unwrap();
        let port = s.port;
        assert!(get(port, "/").starts_with("HTTP/1.1 200"));
        let mut ws = connect(port, &format!("http://127.0.0.1:{port}")).unwrap();
        assert_eq!(prove(&mut ws, "k")["t"], "in");
        // Nobody else gets it on 127.0.0.1 meanwhile.
        assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err());
        drop(ws);
        let since = Instant::now();
        drop(s);
        assert!(since.elapsed() < Duration::from_millis(500));
        // The connections just closed may hold on to the port for a moment.
        while let Err(e) = bind(Ipv4Addr::UNSPECIFIED, port) {
            assert!(since.elapsed() < Duration::from_secs(20), "{e}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_port_someone_else_has_isnt_shared() {
        let theirs = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = theirs.local_addr().unwrap().port();
        // Refused before it listens, so no firewall asks about it.
        assert!(bind(Ipv4Addr::UNSPECIFIED, port).is_err());
        assert!(bind(Ipv4Addr::LOCALHOST, port).is_err());
    }

    #[test]
    fn another_sites_page_is_turned_away() {
        assert!(own_page(Some("http://10.0.0.2:1"), Some("10.0.0.2:1")));
        assert!(!own_page(Some("https://10.0.0.2:1"), Some("10.0.0.2:1")));
        assert!(!own_page(None, Some("10.0.0.2:1")));
        let (s, _) = server(Some("k"));
        assert!(connect(s.port, "https://evil.example").is_none());
        assert!(connect(s.port, &format!("http://127.0.0.1:{}", s.port)).is_some());
    }

    #[test]
    fn the_window_needs_its_key() {
        let (s, _) = server(Some("right"));
        let origin = format!("http://127.0.0.1:{}", s.port);
        let mut ws = connect(s.port, &origin).unwrap();
        assert_eq!(prove(&mut ws, "wrong")["t"], "no");
        let mut ws = connect(s.port, &origin).unwrap();
        assert_eq!(
            prove(&mut ws, "right"),
            json!({ "t": "in", "new": false, "window": true })
        );
    }

    #[test]
    fn a_page_sees_and_presses_and_lets_go_when_it_closes() {
        let (s, shared) = server(Some("k"));
        let (pad, _dial) = shared.plug_in();
        shared.draw(2, Look::Jpeg((*b"jpeg").into()));
        shared.set_state(json!({ "t": "state" }).to_string());
        let mut ws = connect(s.port, &format!("http://127.0.0.1:{}", s.port)).unwrap();
        assert_eq!(prove(&mut ws, "k")["t"], "in");
        assert_eq!(json_of(&mut ws)["t"], "state");
        let mut pictures = Vec::new();
        loop {
            let (said, sealed) = ws.hear();
            assert!(sealed);
            if said[0] != b'{' {
                pictures.push(said);
            } else if String::from_utf8(said).unwrap().contains("sent") {
                break;
            }
        }
        assert!(pictures.contains(&b"\x02\x02jpeg".to_vec()));
        assert_eq!(shared.viewers.load(Ordering::SeqCst), 1);
        ws.say(r#"{"down":"key:2"}  "#);
        let mut down = [false; 15];
        down[2] = true;
        let wait = Duration::from_secs(5);
        assert_eq!(pad.recv_timeout(wait).unwrap(), Event::Keys(down));
        // Gone without letting go: the key comes up.
        drop(ws);
        assert_eq!(pad.recv_timeout(wait).unwrap(), Event::Keys([false; 15]));
    }

    #[test]
    fn a_page_gone_quiet_holds_nothing_down() {
        let (s, shared) = server(Some("k"));
        let (pad, _dial) = shared.plug_in();
        let mut ws = connect(s.port, &format!("http://127.0.0.1:{}", s.port)).unwrap();
        assert_eq!(prove(&mut ws, "k")["t"], "in");
        ws.say(r#"{"down":"key:2"}"#);
        let wait = LETS_GO * 2;
        assert_ne!(pad.recv_timeout(wait).unwrap(), Event::Keys([false; 15]));
        assert_eq!(pad.recv_timeout(wait).unwrap(), Event::Keys([false; 15]));
        // It may be back: letting go then is nothing new, and pressing works.
        ws.say(r#"{"up":"key:2"}"#);
        ws.say(r#"{"down":"key:2"}"#);
        assert_ne!(pad.recv_timeout(wait).unwrap(), Event::Keys([false; 15]));
    }

    #[test]
    fn every_hi_is_answered() {
        let (s, _shared) = server(Some("k"));
        let mut ws = connect(s.port, &format!("http://127.0.0.1:{}", s.port)).unwrap();
        assert_eq!(prove(&mut ws, "k")["t"], "in");
        for hi in [r#"{"t":"hi"}"#, r#"{"hi":1}"#, r#"{"t":"hi"}      "#] {
            ws.say(hi);
        }
        // Among whatever else there is, sealed as everything is, and no more than were said.
        let mut his = 0;
        while his < 3 {
            his += usize::from(json_of(&mut ws)["t"] == "hi");
        }
        ws.say(r#"{"got":1}"#);
        if let MaybeTlsStream::Plain(s) = ws.ws.get_ref() {
            let wait = Some(Duration::from_millis(300));
            s.set_read_timeout(wait).unwrap();
        }
        while let Ok(m) = ws.ws.read() {
            if let Message::Binary(b) = m {
                let said = ws.ways.as_mut().unwrap().0.open(&b).unwrap();
                assert_ne!(said, br#"{"t":"hi"}"#);
            }
        }
    }

    #[test]
    fn what_isnt_sealed_as_it_should_be_presses_nothing() {
        let (s, shared) = server(Some("k"));
        let (pad, _dial) = shared.plug_in();
        let origin = format!("http://127.0.0.1:{}", s.port);
        let press = r#"{"down":"key:2"}"#;
        let ways: [fn(&mut Client, &str) -> Message; 3] = [
            |_, press| Message::text(press),
            |_, press| Message::binary(press.as_bytes().to_vec()),
            // One bit of it changed on the way.
            |ws, press| {
                let mut m = ws.ways.as_mut().unwrap().1.seal(press.as_bytes()).unwrap();
                m[9] ^= 1;
                Message::binary(m)
            },
        ];
        for bad in ways {
            let mut ws = connect(s.port, &origin).unwrap();
            assert_eq!(prove(&mut ws, "k")["t"], "in");
            let m = bad(&mut ws, press);
            ws.ws.send(m).unwrap();
            // It hangs up, rather than wait for something better.
            let since = Instant::now();
            while ws.ws.read().is_ok() {}
            assert!(since.elapsed() < Duration::from_secs(3));
        }
        assert!(pad.recv_timeout(Duration::from_millis(100)).is_err());
        // The same press said twice over counts once: the copy ends it.
        let mut ws = connect(s.port, &origin).unwrap();
        prove(&mut ws, "k");
        let m = ws.ways.as_mut().unwrap().1.seal(press.as_bytes()).unwrap();
        ws.ws.send(Message::binary(m.clone())).unwrap();
        let wait = Duration::from_secs(5);
        assert_ne!(pad.recv_timeout(wait).unwrap(), Event::Keys([false; 15]));
        ws.ws.send(Message::binary(m)).unwrap();
        assert_eq!(pad.recv_timeout(wait).unwrap(), Event::Keys([false; 15]));
        while ws.ws.read().is_ok() {}
    }

    #[test]
    fn quitting_says_goodbye() {
        let (s, _shared) = server(Some("k"));
        let mut ws = connect(s.port, &format!("http://127.0.0.1:{}", s.port)).unwrap();
        assert_eq!(prove(&mut ws, "k")["t"], "in");
        s.quit();
        loop {
            if json_of(&mut ws)["t"] == "bye" {
                break;
            }
        }
    }

    #[test]
    fn a_connection_that_dawdles_is_closed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut slow = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let deadline = Deadline::new(&stream, Duration::from_millis(200)).unwrap();
        let started = Instant::now();
        let sends = std::thread::spawn(move || {
            // A byte now and then, for as long as anyone listens.
            while started.elapsed() < Duration::from_secs(5) && slow.write_all(b"x").is_ok() {
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let mut one = [0];
        while (&stream).read(&mut one).is_ok_and(|n| n > 0) {}
        assert!(started.elapsed() < Duration::from_secs(4));
        drop((deadline, stream));
        sends.join().unwrap();

        // One that proved itself in time stays.
        let _other = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        Deadline::new(&stream, Duration::from_millis(50))
            .unwrap()
            .met();
        std::thread::sleep(Duration::from_millis(150));
        assert!((&stream).write_all(b"x").is_ok());
    }

    #[test]
    fn phones_are_let_in_only_when_they_may_be() {
        let (shared, _asks) = Shared::new();
        let phones = Store::Memory(Default::default());
        let key = phones.invite().unwrap();
        let ctx = |open| Ctx {
            shared: shared.clone(),
            phones: Store::Memory(std::sync::Mutex::new(phones.read())),
            open,
            window: Default::default(),
            stop: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
            waiting: std::sync::Mutex::default(),
        };
        for (open, answer) in [(false, "no"), (true, "in")] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let ctx = Arc::new(ctx(open));
            let thread = std::thread::spawn(move || {
                let (stream, peer) = listener.accept().unwrap();
                let waiting = Waiting::new(&ctx, Some(peer.ip())).unwrap();
                serve(stream, peer.ip(), waiting);
            });
            let mut ws = connect(port, &format!("http://127.0.0.1:{port}")).unwrap();
            assert_eq!(prove(&mut ws, &key)["t"], answer, "open: {open}");
            drop(ws);
            thread.join().unwrap();
        }
    }
}
