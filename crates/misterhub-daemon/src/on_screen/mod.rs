//! The hub on a screen: a page that shows the keys and the dial and can be pressed and turned
//! like them, in a window on this computer or on a phone.
//!
//! The service draws on the page as if it were one more keypad and dial ([`port::Port`]), so
//! live readings, animations, plugins, holds and messages all work there, with or without a
//! hub plugged in. They're attached only while a page is open.

pub mod phones;
pub mod port;
mod seal;
mod server;
pub mod sheet;
pub mod window;

use std::borrow::Cow;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context;
use misterhub_proto::Model;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::config::OnScreen;
use crate::log;
use port::Port;
use sheet::{Ask, Shared};

/// How long the page's keypad and dial stay once no page is open: one that reconnects at once
/// finds them as they were.
const LINGER: Duration = Duration::from_millis(700);

/// What the page says, in English. Each is in every language file (a test checks), and the
/// page's own text is only ever these.
const WORDS: &[&str] = &[
    "Connecting…",
    "MisterHUB isn’t answering. Trying again…",
    "This link no longer works. In MisterHUB’s Settings, under Phone & Screen, make a new one.",
    "Too many screens are showing the hub. Close one of them, then reload this page.",
    "The hub is dark while the computer sleeps or its monitors are off.",
    "Profile",
    "Previous page",
    "Next page",
    "Page {0} of {1}",
    "Key {0}",
    "Empty key",
    "Dial",
    "Press",
    "Left knob",
    "Middle knob",
    "Right knob",
    "Left wheel",
    "Right wheel",
    "Fader {0}",
    "Turn left",
    "Turn right",
];

/// The page's file at `path`, with its type.
fn file(path: &str) -> Option<(&'static str, Cow<'static, [u8]>)> {
    Some(match path {
        "/" => (
            "text/html; charset=utf-8",
            include_bytes!("ui/index.html").into(),
        ),
        "/app.css" => (
            "text/css; charset=utf-8",
            include_bytes!("ui/app.css").into(),
        ),
        "/app.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("ui/app.js").into(),
        ),
        "/seal.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("ui/seal.js").into(),
        ),
        "/words.json" => {
            let words: serde_json::Map<String, Json> = WORDS
                .iter()
                .map(|w| ((*w).to_owned(), crate::i18n::tr(w).into()))
                .collect();
            let all = json!({ "language": crate::i18n::current(), "words": words });
            ("application/json", all.to_string().into_bytes().into())
        }
        "/icon.png" => ("image/png", icon()?.into()),
        _ => return None,
    })
}

/// The page's icon, for a phone's home screen: the tray's on a tile without see-through
/// corners, which phones round themselves.
fn icon() -> Option<Vec<u8>> {
    const SIZE: u32 = 180;
    let mut img = image::RgbImage::from_pixel(SIZE, SIZE, image::Rgb([32, 36, 44]));
    let tile = image::RgbaImage::from_raw(SIZE, SIZE, crate::tray::icon_rgba(SIZE))?;
    for (x, y, p) in tile.enumerate_pixels() {
        if p.0[3] == 255 {
            img.put_pixel(x, y, image::Rgb([p.0[0], p.0[1], p.0[2]]));
        }
    }
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// What the service tells the Settings window and the on-screen window about the server.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notes {
    /// Where it listens; None while it doesn't.
    pub port: Option<u16>,
    /// Whether phones may connect.
    pub phones: bool,
    /// Why phones can't, though they're turned on.
    pub problem: Option<String>,
    /// The on-screen window's key, sealed for this account, and the number it asked with.
    key: Option<String>,
    ask: Option<String>,
}

impl Notes {
    fn path() -> Option<PathBuf> {
        crate::dirs::local().map(|d| d.join("on-screen.json"))
    }

    /// Where the window that asked with `ask` finds the page, and its key.
    fn answer_to(&self, ask: &str) -> Option<(u16, String)> {
        if self.ask.as_deref() != Some(ask) {
            return None;
        }
        Some((self.port?, crate::secrets::unseal(self.key.as_deref()?)?))
    }

    pub fn read() -> Notes {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn write(&self) {
        let Some(path) = Self::path() else { return };
        let tmp = path.with_extension("json.part");
        let text = serde_json::to_string(self).unwrap_or_default();
        let done = crate::desktop::write_private(&tmp, text.as_bytes())
            .and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(e) = done {
            log!("writing {}: {e}", path.display());
        }
    }
}

/// How long until trying a port that was taken again.
const AGAIN: Duration = Duration::from_secs(5);

/// The service's end: the server while it's needed, and what the pages share.
pub struct Hub {
    pub shared: Arc<Shared>,
    asked: Receiver<Ask>,
    server: Option<server::Server>,
    /// The config and window the server was last started for, whether or not it started.
    for_config: Option<(OnScreen, bool)>,
    /// When to try again for phones, whose port something else has.
    again: Option<Instant>,
    window: Arc<Mutex<Option<String>>>,
    notes: Notes,
    /// When no page was open any more, while the keypad and dial still are.
    left: Option<Instant>,
    told: Instant,
}

/// What the service should do about the page's keypad and dial.
#[derive(Debug, PartialEq)]
pub enum Need {
    Nothing,
    Attach,
    Remove,
}

impl Hub {
    pub fn new() -> Self {
        let (shared, asked) = Shared::new();
        Self {
            shared,
            asked,
            server: None,
            for_config: None,
            again: None,
            window: Arc::default(),
            notes: Notes::default(),
            left: None,
            told: Instant::now(),
        }
    }

    /// The on-screen window is opening (it asks with the number `ask`): listen, if nothing does
    /// yet, and leave it a key.
    pub fn open_window(&mut self, ask: &str, cfg: &OnScreen) {
        let key = match crate::api::random_hex(16) {
            Ok(k) => k,
            Err(e) => return log!("on-screen hub: {e:#}"),
        };
        let sealed = match crate::secrets::seal(&key) {
            Ok(s) => s,
            Err(e) => return log!("on-screen hub: {e:#}"),
        };
        *self.window.lock().unwrap_or_else(|e| e.into_inner()) = Some(key);
        self.notes.key = Some(sealed);
        self.notes.ask = Some(ask.to_owned());
        self.sync(cfg);
        self.notes.write();
    }

    /// Listen as the config says and the window needs.
    pub fn sync(&mut self, cfg: &OnScreen) {
        let want = (*cfg, self.notes.key.is_some());
        if self.for_config == Some(want) {
            if self.again.is_some_and(|at| Instant::now() >= at) {
                self.try_again(cfg);
            }
            return;
        }
        self.for_config = Some(want);
        self.again = None;
        let (cfg, window) = want;
        // Pages that are open find the next one by themselves.
        if self.server.take().is_some() {
            log!("on-screen hub: stopped listening");
        }
        self.notes.port = None;
        self.notes.phones = false;
        self.notes.problem = None;
        if cfg.phones {
            match self.start(cfg.port(), true) {
                Ok(()) => self.notes.phones = true,
                Err(e) => {
                    log!("phones: {e:#}");
                    self.notes.problem = Some(format!("{e:#}"));
                    self.again = Some(Instant::now() + AGAIN);
                }
            }
        }
        if window && self.server.is_none() {
            // On its usual port, so the window finds it again after a restart; or any other. Never
            // on the one the phones wait for, which it would keep from them.
            let usual = if cfg.phones { 0 } else { cfg.port() };
            let here = self.start(usual, false).or_else(|_| self.start(0, false));
            if let Err(e) = here {
                log!("on-screen hub: {e:#}");
            }
        }
        self.notes.write();
    }

    /// Something else had the phones' port, such as the connections of the server before: see
    /// whether it's free by now. The window's own server has another port and goes on till then.
    fn try_again(&mut self, cfg: &OnScreen) {
        self.again = Some(Instant::now() + AGAIN);
        let before = self.server.take();
        match self.start(cfg.port(), true) {
            Ok(()) => {
                self.again = None;
                self.notes.phones = true;
                self.notes.problem = None;
                self.notes.write();
            }
            Err(_) => self.server = before,
        }
    }

    fn start(&mut self, port: u16, open: bool) -> anyhow::Result<()> {
        let s = server::start(
            port,
            open,
            self.shared.clone(),
            self.window.clone(),
            phones::Store::Secret,
        )?;
        let who = if open { "phones and " } else { "" };
        log!(
            "on-screen hub: listening for {who}this computer on port {}",
            s.port
        );
        self.notes.port = Some(s.port);
        self.server = Some(s);
        Ok(())
    }

    /// Whether the page's keypad and dial (which are `here`, or not) are to come or go.
    pub fn need(&mut self, here: bool) -> Need {
        if self.shared.viewers.load(Ordering::SeqCst) > 0 {
            self.left = None;
            return if here { Need::Nothing } else { Need::Attach };
        }
        if here && self.left.get_or_insert_with(Instant::now).elapsed() >= LINGER {
            self.left = None;
            return Need::Remove;
        }
        Need::Nothing
    }

    /// The page's keypad and dial, for the service to draw on.
    pub fn plug_in(&self) -> [Port; 2] {
        let (pad, dial) = self.shared.plug_in();
        [
            Port::page(Model::Keypad15, self.shared.clone(), pad),
            Port::page(Model::DialEncoder, self.shared.clone(), dial),
        ]
    }

    pub fn asks(&self) -> Vec<Ask> {
        self.asked.try_iter().collect()
    }

    /// Whether to look at what the pages should say again: ten times a second while one's open.
    pub fn due(&mut self) -> bool {
        let due = self.shared.viewers.load(Ordering::SeqCst) > 0
            && self.told.elapsed() >= Duration::from_millis(100);
        if due {
            self.told = Instant::now();
        }
        due
    }

    /// MisterHUB is quitting.
    pub fn stop(&mut self) {
        if let Some(s) = self.server.take() {
            s.quit();
        }
        Notes::default().write();
    }
}

/// This computer's addresses on its networks, the likeliest first. Nothing is sent: picking a
/// way to an address only looks at the routes.
pub fn addresses() -> Vec<Ipv4Addr> {
    let mut out: Vec<Ipv4Addr> = Vec::new();
    let mut add = |ip: IpAddr| {
        if let IpAddr::V4(ip) = ip
            && ip.is_private()
            && !out.contains(&ip)
        {
            out.push(ip);
        }
    };
    // The way out to the internet first (192.0.2.1 is nobody's), then to the usual home nets.
    for far in ["192.0.2.1", "192.168.0.1", "192.168.1.1", "10.0.0.1"] {
        let way = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            .and_then(|s| s.connect((far, 9)).and_then(|()| s.local_addr()));
        if let Ok(at) = way {
            add(at.ip());
        }
    }
    #[cfg(windows)]
    if let Some(name) = std::env::var_os("COMPUTERNAME") {
        use std::net::ToSocketAddrs;
        let name = name.to_string_lossy().into_owned();
        for at in (name.as_str(), 0).to_socket_addrs().into_iter().flatten() {
            add(at.ip());
        }
    }
    out
}

/// Whether a MisterHUB listens on `port` here.
fn answers(port: u16) -> bool {
    let at = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    std::net::TcpStream::connect_timeout(&at, Duration::from_millis(300)).is_ok()
}

/// What Settings shows about phones.
pub fn for_settings() -> Json {
    let notes = Notes::read();
    json!({
        "phones": phones::Store::Secret.read().phones.iter().map(|p| json!({
            "id": p.id, "name": p.name, "added": p.added, "seen": p.seen,
        })).collect::<Vec<_>>(),
        "addresses": addresses(),
        "listening": notes.phones && notes.port.is_some_and(answers),
        "problem": notes.problem,
    })
}

/// A link for a new phone, by way of `address`, and its QR code: the side in squares and an SVG
/// path of the dark ones.
pub fn invite(address: &str) -> anyhow::Result<Json> {
    let address: Ipv4Addr = address.parse().context("not one of this PC's addresses")?;
    let port = Notes::read()
        .port
        .context("MisterHUB isn't listening for phones yet: try again in a moment")?;
    let key = phones::Store::Secret.invite()?;
    let url = format!("http://{address}:{port}/#{key}");
    let (size, path) = qr(&url)?;
    Ok(json!({ "url": url, "size": size, "path": path, "seconds": phones::GOOD_FOR }))
}

fn qr(text: &str) -> anyhow::Result<(i32, String)> {
    use std::fmt::Write;
    let code = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium)?;
    let mut path = String::new();
    for y in 0..code.size() {
        for x in 0..code.size() {
            if code.get_module(x, y) {
                let _ = write!(path, "M{x} {y}h1v1h-1z");
            }
        }
    }
    Ok((code.size(), path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_words_are_in_every_language() {
        for (code, _, text) in crate::i18n::LANGUAGES {
            let j: Json = serde_json::from_str(text).unwrap();
            for w in WORDS {
                assert!(
                    j["strings"][*w].as_str().is_some_and(|t| !t.is_empty()),
                    "{code} has no {w:?}"
                );
            }
        }
    }

    #[test]
    fn the_page_says_only_words_it_is_given() {
        let js = include_str!("ui/app.js");
        let mut said = 0;
        for part in js.split("say('").skip(1) {
            let word = part.split("')").next().unwrap().split("',").next().unwrap();
            let word = word.replace("\\'", "'");
            assert!(WORDS.contains(&word.as_str()), "not in WORDS: {word:?}");
            said += 1;
        }
        assert!(said > 10);
    }

    #[test]
    fn a_qr_code_has_its_corner_squares() {
        let (size, path) =
            qr("http://192.168.1.20:4748/#0123456789abcdef0123456789abcdef").unwrap();
        assert!((21..60).contains(&size), "{size}");
        // The finder pattern's corner is dark; the ring inside it is light.
        assert!(path.starts_with("M0 0h1v1h-1z"));
        assert!(!path.contains("M1 1h1v1h-1z"));
    }

    #[test]
    fn the_icon_is_a_picture() {
        let png = icon().unwrap();
        let img = image::load_from_memory(&png).unwrap();
        assert_eq!((img.width(), img.height()), (180, 180));
    }

    #[test]
    fn the_keypad_stays_a_moment_after_the_last_page() {
        let mut h = Hub::new();
        assert_eq!(h.need(false), Need::Nothing);
        h.shared.viewers.store(1, Ordering::SeqCst);
        assert_eq!(h.need(false), Need::Attach);
        assert_eq!(h.need(true), Need::Nothing);
        h.shared.viewers.store(0, Ordering::SeqCst);
        assert_eq!(h.need(true), Need::Nothing);
        std::thread::sleep(LINGER);
        assert_eq!(h.need(true), Need::Remove);
    }
}
