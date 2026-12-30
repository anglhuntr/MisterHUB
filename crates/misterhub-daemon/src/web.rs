//! A small HTTP server for this computer only, for the local API: each connection on a thread of
//! its own, with a limit on everything a caller sends and on how long it takes, so one that's
//! slow, stuck or up to no good holds up neither the others nor MisterHUB.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

/// The most the request line and headers may take.
const HEAD_MAX: usize = 16 << 10;
/// Biggest request body accepted.
const BODY_MAX: usize = 1 << 20;
/// How long a caller has to send its request.
const PATIENCE: Duration = Duration::from_secs(5);
/// The most callers at once. More are turned away.
const CALLERS: usize = 32;
/// The most requests on one connection.
const IN_A_ROW: usize = 100;

/// A request without its body.
#[derive(Debug)]
pub struct Head {
    pub method: String,
    /// The path, and what comes after a `?`.
    pub path: String,
    pub query: String,
    headers: Vec<(String, String)>,
}

impl Head {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let (method, target, version) = (first.next()?, first.next()?, first.next()?);
        if first.next().is_some() || !version.starts_with("HTTP/1.") || !target.starts_with('/') {
            return None;
        }
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut headers = vec![(":version".to_owned(), version.to_owned())];
        for l in lines.filter(|l| !l.is_empty()) {
            let (k, v) = l.split_once(':')?;
            headers.push((k.to_owned(), v.trim().to_owned()));
        }
        Some(Self {
            method: method.to_ascii_uppercase(),
            path: path.to_owned(),
            query: query.to_owned(),
            headers,
        })
    }
}

/// Status code and JSON body.
pub type Reply = (u16, Json);

pub fn error(code: u16, msg: impl Into<String>) -> Reply {
    (code, json!({ "error": msg.into() }))
}

pub trait Site: Send + Sync + 'static {
    /// Whether the caller may ask this at all: looked at before its body is read.
    fn admit(&self, head: &Head) -> Result<(), Reply>;
    fn answer(&self, head: &Head, body: &[u8]) -> Reply;
}

/// The running server. Dropping it stops it and frees its port, without waiting for a caller.
pub struct Web {
    stop: Arc<AtomicBool>,
    port: u16,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Web {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the thread waiting for callers.
        let here = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let _ = TcpStream::connect_timeout(&here, Duration::from_millis(500));
        let since = Instant::now();
        while self.thread.as_ref().is_some_and(|t| !t.is_finished())
            && since.elapsed() < Duration::from_millis(500)
        {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// Answer for `site` on 127.0.0.1:`port`.
pub fn start(port: u16, site: Arc<dyn Site>) -> std::io::Result<Web> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    let port = listener.local_addr()?.port();
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let thread = std::thread::Builder::new()
        .name("api".into())
        .spawn(move || listen(&listener, &site, &stopping))?;
    Ok(Web {
        stop,
        port,
        thread: Some(thread),
    })
}

/// Counts a caller for as long as it's served.
struct Caller(Arc<AtomicUsize>);

impl Drop for Caller {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn listen(listener: &TcpListener, site: &Arc<dyn Site>, stop: &Arc<AtomicBool>) {
    let callers = Arc::new(AtomicUsize::new(0));
    loop {
        let stream = listener.accept();
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok((stream, _)) = stream else {
            // Such as too many files open: it may pass.
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        callers.fetch_add(1, Ordering::SeqCst);
        let caller = Caller(callers.clone());
        if callers.load(Ordering::SeqCst) > CALLERS {
            continue;
        }
        let (site, stop) = (site.clone(), stop.clone());
        let _ = std::thread::Builder::new()
            .name("api-caller".into())
            .spawn(move || {
                let _caller = caller;
                serve(&mut Line::new(stream), &*site, &stop);
            });
    }
}

/// A connection, and what came over it that hasn't been used yet.
struct Line {
    stream: TcpStream,
    came: Vec<u8>,
    until: Instant,
}

/// Why a request can't be read. None: the caller is gone, or said nothing in time.
type Bad = Option<Reply>;

impl Line {
    fn new(stream: TcpStream) -> Self {
        let _ = stream.set_nodelay(true);
        let _ = stream.set_write_timeout(Some(PATIENCE));
        Self {
            stream,
            came: Vec::new(),
            until: Instant::now() + PATIENCE,
        }
    }

    /// Wait for more. An error once the caller is gone or its time is up.
    fn more(&mut self) -> Result<(), Bad> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() || self.stream.set_read_timeout(Some(left)).is_err() {
            return Err(None);
        }
        let mut buf = [0u8; 8192];
        match self.stream.read(&mut buf) {
            Ok(0) => Err(None),
            Ok(n) => {
                self.came.extend_from_slice(&buf[..n]);
                Ok(())
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => Ok(()),
            Err(_) => Err(None),
        }
    }

    /// Everything up to `end`, which is left out, or an error past `max` bytes.
    fn up_to(&mut self, end: &[u8], max: usize) -> Result<Vec<u8>, Bad> {
        let too_long = || Some(error(431, "the request's headers are too long"));
        let mut from = 0;
        loop {
            if let Some(i) = self.came[from..]
                .windows(end.len())
                .position(|w| w == end)
                .map(|i| i + from)
            {
                if i > max {
                    return Err(too_long());
                }
                let mut part: Vec<u8> = self.came.drain(..i + end.len()).collect();
                part.truncate(i);
                return Ok(part);
            }
            if self.came.len() > max {
                return Err(too_long());
            }
            from = self.came.len().saturating_sub(end.len() - 1);
            self.more()?;
        }
    }

    fn exactly(&mut self, n: usize) -> Result<Vec<u8>, Bad> {
        while self.came.len() < n {
            self.more()?;
        }
        Ok(self.came.drain(..n).collect())
    }

    fn head(&mut self) -> Result<Head, Bad> {
        let head = self.up_to(b"\r\n\r\n", HEAD_MAX)?;
        std::str::from_utf8(&head)
            .ok()
            .and_then(Head::parse)
            .ok_or_else(|| Some(error(400, "that isn't an HTTP request")))
    }

    fn body(&mut self, head: &Head) -> Result<Vec<u8>, Bad> {
        let too_big = || Some(error(413, "the body is over 1 MiB"));
        if head
            .header("Expect")
            .is_some_and(|e| e.eq_ignore_ascii_case("100-continue"))
        {
            self.stream
                .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                .map_err(|_| None)?;
        }
        let bad = || Some(error(400, "the request doesn't say how long its body is"));
        let mut lengths = head
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("Content-Length"));
        let length = lengths.next().map(|(_, v)| v.as_str());
        if lengths.next().is_some() {
            return Err(bad());
        }
        match (length, head.header("Transfer-Encoding")) {
            (None, None) => Ok(Vec::new()),
            (Some(n), None) => {
                if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(bad());
                }
                match n.parse::<usize>() {
                    Ok(n) if n <= BODY_MAX => self.exactly(n),
                    _ => Err(too_big()),
                }
            }
            (None, Some(t)) if t.eq_ignore_ascii_case("chunked") => {
                let mut body = Vec::new();
                loop {
                    let size = self.up_to(b"\r\n", 1024)?;
                    let size = std::str::from_utf8(&size).map_err(|_| bad())?;
                    let size = size.split(';').next().unwrap_or("").trim();
                    let n = usize::from_str_radix(size, 16).map_err(|_| bad())?;
                    if n == 0 {
                        // What may follow the last piece, up to an empty line.
                        while !self.up_to(b"\r\n", 1024)?.is_empty() {}
                        return Ok(body);
                    }
                    if n > BODY_MAX || body.len() + n > BODY_MAX {
                        return Err(too_big());
                    }
                    body.append(&mut self.exactly(n)?);
                    if self.exactly(2)? != b"\r\n" {
                        return Err(bad());
                    }
                }
            }
            _ => Err(bad()),
        }
    }

    fn say(&mut self, (code, body): &Reply, stays: bool) -> std::io::Result<()> {
        let reason = match code {
            200 => "OK",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            413 => "Content Too Large",
            431 => "Request Header Fields Too Large",
            _ => "Error",
        };
        let body = body.to_string();
        let stays = if stays { "keep-alive" } else { "close" };
        let text = format!(
            "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json; charset=utf-8\r\n\
             Content-Length: {}\r\nConnection: {stays}\r\n\r\n{body}",
            body.len()
        );
        self.stream.write_all(text.as_bytes())?;
        self.stream.flush()
    }

    /// Hang up. What the caller is still sending is read for a moment, or the answer could be
    /// lost with it.
    fn close(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Write);
        let _ = self
            .stream
            .set_read_timeout(Some(Duration::from_millis(100)));
        let (since, mut buf) = (Instant::now(), [0u8; 8192]);
        while since.elapsed() < Duration::from_millis(500)
            && self.stream.read(&mut buf).is_ok_and(|n| n > 0)
        {}
    }
}

fn serve(line: &mut Line, site: &dyn Site, stop: &AtomicBool) {
    for _ in 0..IN_A_ROW {
        line.until = Instant::now() + PATIENCE;
        let mut stays = false;
        let reply = (|| {
            let head = line.head()?;
            site.admit(&head).map_err(Some)?;
            let body = line.body(&head)?;
            stays = head.header(":version") == Some("HTTP/1.1")
                && !head
                    .header("Connection")
                    .is_some_and(|c| c.to_ascii_lowercase().contains("close"));
            if stop.load(Ordering::SeqCst) {
                return Err(None);
            }
            Ok(site.answer(&head, &body))
        })();
        let reply = match reply {
            Ok(r) | Err(Some(r)) => r,
            Err(None) => return,
        };
        if line.say(&reply, stays).is_err() {
            return;
        }
        if !stays {
            return line.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Says back how long the body was; `/no` isn't admitted.
    struct Echo;

    impl Site for Echo {
        fn admit(&self, head: &Head) -> Result<(), Reply> {
            if head.path == "/no" {
                return Err(error(401, "no"));
            }
            Ok(())
        }

        fn answer(&self, head: &Head, body: &[u8]) -> Reply {
            let text = String::from_utf8_lossy(body);
            (200, json!([head.method, head.path, head.query, text]))
        }
    }

    fn call(port: u16, text: &str) -> String {
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
        s.write_all(text.as_bytes()).unwrap();
        let mut got = String::new();
        let _ = s.read_to_string(&mut got);
        got
    }

    #[test]
    fn answers_what_it_should_and_nothing_else() {
        let web = start(0, Arc::new(Echo)).unwrap();
        let ask = |text: &str| call(web.port, text);
        let end = "Connection: close\r\n";
        let got = ask(&format!(
            "post /a?b=1 HTTP/1.1\r\n{end}Content-Length: 2\r\n\r\nhi"
        ));
        assert!(got.starts_with("HTTP/1.1 200 OK\r\n"), "{got}");
        assert!(got.ends_with(r#"["POST","/a","b=1","hi"]"#), "{got}");
        // In pieces, and one that asks before it sends.
        let got = ask(&format!(
            "POST / HTTP/1.1\r\n{end}Transfer-Encoding: chunked\r\nExpect: 100-continue\r\n\r\n\
             2\r\nhe\r\n3;x=y\r\nllo\r\n0\r\n\r\n"
        ));
        assert!(got.starts_with("HTTP/1.1 100 Continue\r\n\r\n"), "{got}");
        assert!(got.ends_with(r#""hello"]"#), "{got}");
        // Two in a row on one connection.
        let got = ask(&format!(
            "GET /1 HTTP/1.1\r\n\r\nGET /2 HTTP/1.1\r\n{end}\r\n"
        ));
        assert!(got.contains("/1") && got.contains("/2"), "{got}");
        for (bad, code) in [
            ("hello\r\n\r\n".to_owned(), 400),
            ("GET / HTTP/1.1\r\nno colon\r\n\r\n".into(), 400),
            ("GET http://x/ HTTP/1.1\r\n\r\n".into(), 400),
            (format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(20_000)), 431),
            ("POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n".into(), 400),
            (
                "POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nhi".into(),
                400,
            ),
            (
                "POST / HTTP/1.1\r\nContent-Length: 18446744073709551615\r\n\r\n".into(),
                413,
            ),
            (
                "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\n".into(),
                413,
            ),
            (
                "POST /no HTTP/1.1\r\nContent-Length: 900000\r\n\r\n".into(),
                401,
            ),
        ] {
            let got = ask(&bad);
            let start = format!("HTTP/1.1 {code} ");
            assert!(got.starts_with(&start), "{bad:.60} got {got:.200}");
        }
    }

    /// One that sends half a request and waits keeps nobody else out, and stopping doesn't wait
    /// for it.
    #[test]
    fn one_that_hangs_holds_up_nobody() {
        let web = start(0, Arc::new(Echo)).unwrap();
        let mut stuck = Vec::new();
        for text in [
            "",
            "POST /",
            "POST /no HTTP/1.1\r\nContent-Length: 5000\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: 5000\r\n\r\n",
        ] {
            let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, web.port)).unwrap();
            s.write_all(text.as_bytes()).unwrap();
            stuck.push(s);
        }
        std::thread::sleep(Duration::from_millis(50));
        let since = Instant::now();
        let got = call(web.port, "GET / HTTP/1.1\r\nConnection: close\r\n\r\n");
        assert!(got.contains("200 OK"), "{got}");
        let port = web.port;
        drop(web);
        assert!(
            since.elapsed() < Duration::from_secs(1),
            "{:?}",
            since.elapsed()
        );
        // And the port is free for the next.
        start(port, Arc::new(Echo)).unwrap();
        drop(stuck);
    }
}
