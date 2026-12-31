//! The local API: HTTP on 127.0.0.1, for scripts and for the MCP server (`MisterHUB --mcp`).
//!
//! Off unless `[api] enabled = true`. Every request needs `Authorization: Bearer <token>`; the
//! token and port are in `api.json` beside the config, which only the user can read. Requests
//! whose `Host` isn't this machine are refused, so a web page can't reach the API through a
//! name that points here.
//!
//! | Method | Path           | Body                                          |
//! |--------|----------------|-----------------------------------------------|
//! | GET    | /api/status    |                                               |
//! | POST   | /api/profile   | `{"name": "media"}`                           |
//! | POST   | /api/follow    | `{"on": true}`                                |
//! | POST   | /api/press     | `{"control": "key:3", "how": "hold"}`         |
//! | POST   | /api/action    | `{"action": {"media": "play_pause"}}`         |
//! | POST   | /api/stop      | (macros that run, or wait for their turn)     |
//! | POST   | /api/message   | `{"key": 3, "text": "Done", "seconds": 10}`   |
//! | GET    | /api/config    |                                               |
//! | PUT    | /api/config    | `{"config": {...}}`, the whole config         |
//! | POST   | /api/claude    | from Claude Code's hooks: [`crate::claude`]   |
//!
//! With `[api]` off and `[claude]` on, only the last is there.
//!
//! `GET /api/hello?nonce=<hex>` needs no token: the answer proves that whoever listens knows it
//! (see [`proof`]). MisterHUB's own callers ask that first, so another program that took the port
//! gets neither the token nor a say in what Claude Code may do.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use serde_json::{Value as Json, json};

use crate::claude::News;
use crate::config::{Action, Color, Config, KnobPos};
use crate::gestures::Control;
use crate::log;
use crate::service::Command;
use crate::settings;
use crate::web::{self, Head, error};

/// How long a request waits for the service to answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest a key message can last.
pub const MESSAGE_MAX_SECS: u32 = 3600;

/// What the API asks the service to do; the service answers through the channel.
#[derive(Debug)]
pub enum Call {
    Status,
    Profile(String),
    Follow(bool),
    Press {
        control: Control,
        how: How,
    },
    Run(Action),
    /// Stop every macro.
    Stop,
    Message(Message),
    /// Something happened in a Claude Code session.
    Claude(Box<News>),
    /// The hook waiting on this question asks for the answer.
    ClaudeAnswer(u64),
}

pub type Answer = Result<Json, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    Press,
    Hold,
    Double,
}

/// Text shown on a key for a while, over whatever it shows.
#[derive(Debug, Clone)]
pub struct Message {
    pub key: u8,
    /// None clears the key's message.
    pub text: Option<String>,
    /// 0: until cleared.
    pub seconds: u32,
    pub color: Option<Color>,
}

/// `api.json` beside the config: where the API listens and its token.
pub fn info_path(config: &Path) -> PathBuf {
    config.with_file_name("api.json")
}

/// Port and token, as the service last wrote them.
pub fn read_info(config: &Path) -> anyhow::Result<(u16, String)> {
    let path = info_path(config);
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let j: Json = serde_json::from_str(&text)?;
    let port = j["port"].as_u64().and_then(|p| u16::try_from(p).ok());
    let token = j["token"].as_str().filter(|t| !t.is_empty());
    match (port, token) {
        (Some(p), Some(t)) => Ok((p, t.to_owned())),
        _ => anyhow::bail!("{} has no port or token", path.display()),
    }
}

/// The token in `api.json`, or a new one: kept across restarts so a script set up once keeps
/// working.
fn token_for(config: &Path) -> anyhow::Result<String> {
    let kept = std::fs::read_to_string(info_path(config))
        .ok()
        .and_then(|t| serde_json::from_str::<Json>(&t).ok())
        .and_then(|j| j["token"].as_str().map(str::to_owned))
        .filter(|t| t.len() >= 32 && t.bytes().all(|b| b.is_ascii_hexdigit()));
    match kept {
        Some(t) => Ok(t),
        None => random_hex(24),
    }
}

/// The hex digits a caller made up for [`HELLO`], if they're enough and nothing else.
fn made_up(query: &str) -> Option<&str> {
    let n = query.strip_prefix("nonce=")?;
    let fine = (16..=64).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_hexdigit());
    fine.then_some(n)
}

/// What shows that the API on `port` knows `token`, to a caller that made up `nonce`.
pub fn proof(token: &str, port: u16, nonce: &str) -> String {
    crate::on_screen::phones::hmac(token, &format!("MisterHUB API {port} {nonce}"))
}

/// The API that runs, for [`gone`].
static RUNS: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

/// The computer is shutting down, which ends MisterHUB where it stands: its port is anyone's
/// from now on.
pub fn gone() {
    let runs = RUNS.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((config, token)) = runs {
        forget_port(&config, &token);
    }
}

/// While the API is off, `api.json` names no port: then a script (or `misterhub-cli mcp`) says
/// MisterHUB isn't running, instead of handing the token to whatever else took the port.
fn forget_port(config: &Path, token: &str) {
    let info = info_path(config);
    let _ = crate::desktop::write_private(&info, json!({ "token": token }).to_string().as_bytes());
}

/// `n` random bytes from the system's generator, as hex.
#[cfg(unix)]
pub fn random_hex(n: usize) -> anyhow::Result<String> {
    use std::io::Read;
    let mut bytes = vec![0u8; n];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .context("making a random token")?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// `n` random bytes from the system's generator, as hex.
#[cfg(windows)]
pub fn random_hex(n: usize) -> anyhow::Result<String> {
    let mut bytes = vec![0u8; n];
    unsafe {
        windows::Win32::Security::Cryptography::BCryptGenRandom(
            None,
            &mut bytes,
            windows::Win32::Security::Cryptography::BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    }
    .ok()
    .context("making a random token")?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The running API. Dropping it stops it.
pub struct Server {
    web: Option<web::Web>,
    pub port: u16,
    /// For scripts too, not only for Claude Code's hooks.
    pub open: bool,
    config: PathBuf,
    token: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.web.take());
        *RUNS.lock().unwrap_or_else(|e| e.into_inner()) = None;
        forget_port(&self.config, &self.token);
    }
}

/// Listen on 127.0.0.1:`port`, passing calls to the service through `commands`: all of them, or
/// unless `open`, only what Claude Code's hooks tell.
pub fn start(
    port: u16,
    open: bool,
    config: &Path,
    commands: Sender<Command>,
) -> anyhow::Result<Server> {
    let token = token_for(config)?;
    let site = Arc::new(Ctx {
        port,
        open,
        token: token.clone(),
        config: config.to_owned(),
        commands,
        backed_up: Mutex::new(false),
    });
    let web = web::start(port, site).map_err(|e| {
        // Something else has it.
        forget_port(config, &token);
        anyhow::anyhow!("listening on 127.0.0.1:{port}: {e}")
    })?;
    let info = info_path(config);
    crate::desktop::write_private(
        &info,
        serde_json::to_string_pretty(&json!({ "port": port, "token": token }))?.as_bytes(),
    )
    .with_context(|| format!("writing {}", info.display()))?;
    *RUNS.lock().unwrap_or_else(|e| e.into_inner()) = Some((config.to_owned(), token.clone()));
    Ok(Server {
        web: Some(web),
        port,
        open,
        config: config.to_owned(),
        token,
    })
}

struct Ctx {
    port: u16,
    open: bool,
    token: String,
    config: PathBuf,
    commands: Sender<Command>,
    /// Whether the config was backed up before the API first changed it. Held while it does.
    backed_up: Mutex<bool>,
}

/// Equal, taking as long whatever the difference.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

impl web::Site for Ctx {
    fn admit(&self, head: &Head) -> Result<(), web::Reply> {
        let host_ok = head.header("Host").is_some_and(|h| {
            let h = h.to_ascii_lowercase();
            h == format!("127.0.0.1:{}", self.port) || h == format!("localhost:{}", self.port)
        });
        if !host_ok {
            return Err(error(403, "only for programs on this computer"));
        }
        if head.path == HELLO {
            return Ok(());
        }
        let auth_ok = head
            .header("Authorization")
            .and_then(|a| a.strip_prefix("Bearer "))
            .is_some_and(|t| same(t.trim(), &self.token));
        if !auth_ok {
            return Err(error(
                401,
                "needs Authorization: Bearer <token>, from api.json beside the config",
            ));
        }
        Ok(())
    }

    fn answer(&self, head: &Head, body: &[u8]) -> web::Reply {
        if head.path == HELLO {
            let Some(nonce) = made_up(&head.query) else {
                return error(400, "needs ?nonce=, 16 to 64 hex digits");
            };
            return (
                200,
                json!({ "proof": proof(&self.token, self.port, nonce) }),
            );
        }
        let Ok(text) = std::str::from_utf8(body) else {
            return error(400, "the body isn't UTF-8 text");
        };
        let body: Json = if text.trim().is_empty() {
            Json::Null
        } else {
            match serde_json::from_str(text) {
                Ok(j) => j,
                Err(e) => return error(400, format!("the body isn't JSON: {e}")),
            }
        };
        if !self.open && head.path != CLAUDE {
            return error(
                403,
                "the local API is off: in MisterHUB Settings > Advanced, turn on \"Let scripts and \
                 AI assistants control MisterHUB\" and save",
            );
        }
        match route(self, &head.method, &head.path, &body) {
            Ok(Reply::Ok(j)) => (200, j),
            Ok(Reply::NotFound) => error(404, format!("no {} {}", head.method, head.path)),
            Err(e) => error(400, e),
        }
    }
}

/// Where a caller has whoever listens prove that it's MisterHUB.
pub const HELLO: &str = "/api/hello";
const CLAUDE: &str = "/api/claude";

enum Reply {
    Ok(Json),
    NotFound,
}

fn route(ctx: &Ctx, method: &str, path: &str, body: &Json) -> Result<Reply, String> {
    let call = match (method, path) {
        ("GET", "/api/status") => Call::Status,
        ("POST", "/api/profile") => Call::Profile(string(body, "name")?),
        ("POST", "/api/follow") => {
            Call::Follow(body["on"].as_bool().ok_or("needs \"on\": true or false")?)
        }
        ("POST", "/api/press") => Call::Press {
            control: parse_control(&string(body, "control")?)?,
            how: match body["how"].as_str().unwrap_or("press") {
                "press" => How::Press,
                "hold" => How::Hold,
                "double" => How::Double,
                other => return Err(format!("\"how\" is {other:?}: use press, hold or double")),
            },
        },
        ("POST", "/api/action") => Call::Run(parse_action(&body["action"])?),
        ("POST", "/api/stop") => Call::Stop,
        ("POST", "/api/message") => Call::Message(parse_message(body)?),
        ("POST", CLAUDE) => match body["answer_for"].as_u64() {
            Some(id) => Call::ClaudeAnswer(id),
            None => Call::Claude(
                serde_json::from_value(body["news"].clone()).map_err(|e| format!("news: {e}"))?,
            ),
        },
        ("GET", "/api/config") => return read_config(&ctx.config).map(Reply::Ok),
        ("PUT", "/api/config") => return write_config(ctx, &body["config"]).map(Reply::Ok),
        _ => return Ok(Reply::NotFound),
    };
    ask(&ctx.commands, call).map(Reply::Ok)
}

/// Pass `call` to the service and wait for its answer.
fn ask(commands: &Sender<Command>, call: Call) -> Answer {
    let (tx, rx) = mpsc::channel();
    commands
        .send(Command::Api(call, tx))
        .map_err(|_| "MisterHUB is stopping".to_owned())?;
    rx.recv_timeout(ANSWER_TIMEOUT)
        .map_err(|_| "MisterHUB didn't answer in time".to_owned())?
}

fn string(body: &Json, field: &str) -> Result<String, String> {
    body[field]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("needs \"{field}\": a string"))
}

/// `key:0`..`key:14`, `dial`, `knob:left`, `knob:middle`, `knob:right`.
pub fn parse_control(s: &str) -> Result<Control, String> {
    let s = s.trim().to_ascii_lowercase();
    let bad = || {
        format!("control {s:?}: use key:0 to key:14, dial, knob:left, knob:middle or knob:right")
    };
    if s == "dial" {
        return Ok(Control::Dial);
    }
    if let Some(n) = s.strip_prefix("key:") {
        return match n.trim().parse::<u8>() {
            Ok(k) if k < 15 => Ok(Control::Key(k)),
            _ => Err(bad()),
        };
    }
    if let Some(pos) = s.strip_prefix("knob:") {
        return serde_json::from_value::<KnobPos>(json!(pos.trim()))
            .map(Control::Knob)
            .map_err(|_| bad());
    }
    Err(bad())
}

fn parse_action(j: &Json) -> Result<Action, String> {
    if j.is_null() {
        return Err(
            "needs \"action\": an action as in the config, e.g. {\"media\": \"play_pause\"}".into(),
        );
    }
    serde_json::from_value(j.clone()).map_err(|e| format!("action: {e}"))
}

fn parse_message(body: &Json) -> Result<Message, String> {
    let key = body["key"]
        .as_u64()
        .filter(|&k| k < 15)
        .ok_or("needs \"key\": 0 to 14")? as u8;
    let text = match &body["text"] {
        Json::Null => None,
        Json::String(s) if s.trim().is_empty() => None,
        Json::String(s) => Some(s.chars().take(200).collect()),
        _ => return Err("\"text\" must be a string".into()),
    };
    let seconds = match &body["seconds"] {
        Json::Null => 10,
        j => j
            .as_u64()
            .filter(|&s| s <= u64::from(MESSAGE_MAX_SECS))
            .ok_or(format!("\"seconds\" must be 0 to {MESSAGE_MAX_SECS}"))? as u32,
    };
    let color = match &body["color"] {
        Json::Null => None,
        j => Some(serde_json::from_value::<Color>(j.clone()).map_err(|e| format!("color: {e}"))?),
    };
    Ok(Message {
        key,
        text,
        seconds,
        color,
    })
}

fn read_config(path: &Path) -> Result<Json, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let config = settings::doc::to_json(&text).map_err(|e| format!("{e:#}"))?;
    let problem = Config::parse(&text).err().map(|e| format!("{e:#}"));
    Ok(json!({ "path": path.display().to_string(), "config": config, "problem": problem }))
}

/// Replace the config with `edit` (the whole of it, as `GET /api/config` gives it), keeping
/// comments where the layout allows. Refused if the result isn't a valid config.
fn write_config(ctx: &Ctx, edit: &Json) -> Result<Json, String> {
    if !edit.is_object() {
        return Err("needs \"config\": the whole config, as GET /api/config gives it".into());
    }
    // One change at a time, each on top of the last.
    let mut backed_up = ctx.backed_up.lock().unwrap_or_else(|e| e.into_inner());
    let path = &ctx.config;
    let current = std::fs::read_to_string(path).unwrap_or_default();
    let (text, kept_comments) =
        settings::doc::apply(&current, edit).map_err(|e| format!("{e:#}"))?;
    Config::parse(&text).map_err(|e| format!("not saved: {e:#}"))?;
    if text == current {
        return Ok(json!({ "saved": false, "unchanged": true }));
    }
    if !*backed_up && !current.is_empty() {
        settings::backups::keep_last(path, &current).map_err(|e| format!("{e:#}"))?;
        *backed_up = true;
    }
    settings::write_atomically(path, &text).map_err(|e| format!("{e:#}"))?;
    log!("api: saved {}", path.display());
    let _ = ctx.commands.send(Command::Reload);
    Ok(json!({ "saved": true, "keptComments": kept_comments }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls() {
        assert_eq!(parse_control("key:0"), Ok(Control::Key(0)));
        assert_eq!(parse_control(" Key:14 "), Ok(Control::Key(14)));
        assert!(parse_control("key:15").is_err());
        assert_eq!(parse_control("dial"), Ok(Control::Dial));
        assert_eq!(
            parse_control("knob:middle"),
            Ok(Control::Knob(KnobPos::Middle))
        );
        assert!(parse_control("knob:top").is_err());
        assert!(parse_control("slider").is_err());
    }

    #[test]
    fn actions_and_messages() {
        assert_eq!(
            parse_action(&json!({ "media": "play_pause" })),
            Ok(Action::Media(crate::config::Media::PlayPause))
        );
        assert!(parse_action(&json!({ "fly": 1 })).is_err());
        assert!(parse_action(&Json::Null).is_err());
        let m = parse_message(&json!({ "key": 3, "text": "Done", "color": "#112233" })).unwrap();
        assert_eq!((m.key, m.text.as_deref(), m.seconds), (3, Some("Done"), 10));
        assert!(m.color.is_some());
        assert!(
            parse_message(&json!({ "key": 3, "text": "" }))
                .unwrap()
                .text
                .is_none()
        );
        assert!(parse_message(&json!({ "key": 15, "text": "x" })).is_err());
        assert!(parse_message(&json!({ "key": 1, "seconds": 99999 })).is_err());
    }

    #[test]
    fn with_the_api_off_only_claude_code_gets_in() {
        let dir = std::env::temp_dir().join(format!("misterhub-api-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config.toml");
        // A port nobody has, given back just before.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .unwrap()
            .port();
        let (tx, rx) = mpsc::channel();
        let server = start(port, false, &config, tx).unwrap();
        let service = std::thread::spawn(move || {
            let Ok(Command::Api(Call::Claude(news), reply)) = rx.recv() else {
                panic!("not news");
            };
            reply.send(Ok(json!({ "wait": news.session }))).unwrap();
        });
        let call =
            |method, path, body: &Json| crate::mcp::api_call(&config, method, path, Some(body));
        let refused = call("GET", "/api/status", &Json::Null).unwrap_err();
        assert!(refused.contains("the local API is off"), "{refused}");
        assert!(call("PUT", "/api/config", &json!({ "config": {} })).is_err());
        let news = json!({ "news": { "event": "Stop", "session": "s", "later": 1 } });
        assert_eq!(call("POST", CLAUDE, &news), Ok(json!({ "wait": "s" })));
        service.join().unwrap();
        drop(server);
        assert!(call("POST", CLAUDE, &news).is_err());
        // While something else has the port, it isn't named: nobody hands it the token.
        let other = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
        let write = |j: Json| std::fs::write(info_path(&config), j.to_string()).unwrap();
        let token = "ab".repeat(24);
        write(json!({ "port": port, "token": token }));
        let (tx, _rx) = mpsc::channel();
        assert!(start(port, true, &config, tx).is_err());
        assert!(read_info(&config).is_err());
        // Even if it still is, as after a crash: one that can't prove itself gets no token, and
        // no answer of its is believed.
        write(json!({ "port": port, "token": token }));
        let heard = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut s, _) = other.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            let yes = r#"{"allow":true,"wait":1,"proof":"00"}"#;
            write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{yes}",
                yes.len()
            )
            .unwrap();
            let mut all = String::from_utf8_lossy(&buf[..n]).into_owned();
            let _ = s.read_to_string(&mut all);
            all
        });
        assert!(call("POST", CLAUDE, &news).is_err());
        let heard = heard.join().unwrap();
        assert!(heard.contains(HELLO) && !heard.contains(&token), "{heard}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_enough_hex_digits_are_answered() {
        let digits = random_hex(16).unwrap();
        assert_eq!(made_up(&format!("nonce={digits}")), Some(&*digits));
        let long = digits.repeat(3);
        for bad in ["", "ab", &format!("{digits} 1"), &long] {
            assert_eq!(made_up(&format!("nonce={bad}")), None, "{bad}");
        }
        assert_eq!(made_up(&digits), None);
    }

    #[test]
    fn tokens_compare() {
        assert!(same("abc", "abc"));
        assert!(!same("abc", "abd"));
        assert!(!same("abc", "abcd"));
    }
}
