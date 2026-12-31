//! Discord's voice controls, through the connection its desktop app opens to programs on the
//! same computer (its RPC, over a named pipe or a Unix socket): mute, deafen, push to talk and
//! voice channels. It lets in only an app its user has allowed, which is asked in Discord
//! itself (see [`sign_in`]).
//!
//! Discord puts the voice settings a program changed back once that program disconnects, so
//! the connection is kept for as long as Discord is turned on in the config.

use std::io::{Read, Write};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

use crate::config::{DiscordDo, DiscordVerb};
use crate::link::{Keeper, Link, Refused};
use crate::oauth::{Login, Store, post_form, reason, renew};
use crate::secrets;

const TOKEN_URL: &str = "https://discord.com/api/oauth2/token";
/// What MisterHUB asks to be let do, and nothing else.
const SCOPES: [&str; 4] = ["identify", "rpc", "rpc.voice.read", "rpc.voice.write"];

/// How long Discord gets to answer, to join a channel, and its user to allow MisterHUB.
const ANSWER: Duration = Duration::from_secs(5);
const JOIN: Duration = Duration::from_secs(15);
const ALLOW: Duration = Duration::from_secs(180);
/// The longest message taken.
const MAX: usize = 16 << 20;

static STORE: Store = Store::Secret(secrets::DISCORD);

#[derive(Debug, Default, Clone, PartialEq)]
struct Seen {
    connected: bool,
    muted: bool,
    deafened: bool,
    push_to_talk: bool,
    noise_suppression: bool,
    /// The voice channel joined.
    channel: Option<String>,
}

pub const NAME: &str = "Discord";

static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Mutex::default);
static KEEPER: Keeper<Conn> = Keeper::new();

fn seen() -> MutexGuard<'static, Seen> {
    SEEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the microphone is off in Discord: deafened, nothing is sent either.
pub fn muted() -> bool {
    let s = seen();
    s.muted || s.deafened
}

pub fn deafened() -> bool {
    seen().deafened
}

/// Whether there's a connection to Discord, so what's said here is so.
pub fn connected() -> bool {
    seen().connected
}

pub fn in_voice() -> bool {
    seen().channel.is_some()
}

/// Whether what `what` does is on.
pub fn on(what: &DiscordDo) -> bool {
    seen().is_on(what)
}

/// Follow Discord through the app `client_id`, or stop (`None`).
pub fn watch(client_id: Option<&str>) {
    KEEPER.watch(client_id.map(str::trim).filter(|c| !c.is_empty()));
}

pub fn act(what: &DiscordDo) {
    KEEPER.act(what.clone());
}

impl Seen {
    fn is_on(&self, what: &DiscordDo) -> bool {
        match what {
            DiscordDo::Verb(v) => match v {
                DiscordVerb::Mute => self.muted || self.deafened,
                DiscordVerb::Deafen => self.deafened,
                DiscordVerb::PushToTalk => self.push_to_talk,
                DiscordVerb::NoiseSuppression => self.noise_suppression,
                DiscordVerb::Leave => false,
            },
            DiscordDo::Join(j) => self.channel.as_deref() == Some(j.join.as_str()),
            DiscordDo::Sound(_) => false,
        }
    }

    /// Take in voice settings; news of them leaves out what it doesn't know.
    fn voice(&mut self, d: &Json) {
        for (k, on) in [
            ("mute", &mut self.muted),
            ("deaf", &mut self.deafened),
            ("noise_suppression", &mut self.noise_suppression),
        ] {
            if let Some(b) = d[k].as_bool() {
                *on = b;
            }
        }
        if let Some(mode) = d["mode"]["type"].as_str() {
            self.push_to_talk = mode == "PUSH_TO_TALK";
        }
    }
}

/* ------------------------------------------------------------ the pipe */

/// The way to Discord and back.
trait Wire: Read + Write + Send {
    /// Whether a read would find something now, or soon.
    fn ready(&mut self) -> std::io::Result<bool>;
}

/// Windows' named pipe. A read that waits would hold up writes on the same pipe, so it's only
/// read once something has come.
#[cfg(windows)]
impl Wire for std::fs::File {
    fn ready(&mut self) -> std::io::Result<bool> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        let mut there = 0u32;
        // SAFETY: the handle is this file's own, and `there` outlives the call.
        unsafe {
            windows::Win32::System::Pipes::PeekNamedPipe(
                HANDLE(self.as_raw_handle()),
                None,
                0,
                None,
                Some(&mut there),
                None,
            )
        }
        .map_err(std::io::Error::other)?;
        Ok(there > 0)
    }
}

#[cfg(unix)]
impl Wire for std::os::unix::net::UnixStream {
    fn ready(&mut self) -> std::io::Result<bool> {
        use std::os::fd::AsRawFd;
        let mut p = libc::pollfd {
            fd: self.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid entry, which outlives the call.
        match unsafe { libc::poll(&mut p, 1, 0) } {
            n if n < 0 => Err(std::io::Error::last_os_error()),
            // Closed counts: the read then says so.
            n => Ok(n > 0),
        }
    }
}

/// Discord's pipe: the first there is, as each running Discord (the usual one, PTB, Canary)
/// takes the next number.
#[cfg(windows)]
fn dial() -> Option<Box<dyn Wire>> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT};
    (0..10).find_map(|n| {
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            // Whoever has the pipe may see who MisterHUB is, not act as it.
            .security_qos_flags(SECURITY_SQOS_PRESENT.0 | SECURITY_IDENTIFICATION.0)
            .open(format!(r"\\.\pipe\discord-ipc-{n}"))
            .ok()?;
        ours(&f).then(|| Box::new(f) as Box<dyn Wire>)
    })
}

/// Whether the program behind the pipe runs for whoever is signed in here: anyone else on this
/// computer could have made one by that name first, and would be given the sign-in.
#[cfg(windows)]
fn ours(pipe: &std::fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::GetNamedPipeServerSessionId;
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    let (mut theirs, mut mine) = (0u32, 0u32);
    // SAFETY: the handle is the file's own, and both numbers outlive the calls.
    unsafe {
        GetNamedPipeServerSessionId(HANDLE(pipe.as_raw_handle()), &mut theirs).is_ok()
            && ProcessIdToSessionId(std::process::id(), &mut mine).is_ok()
            && theirs == mine
    }
}

#[cfg(unix)]
fn dial() -> Option<Box<dyn Wire>> {
    let dir = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(std::env::var_os)
        .map_or_else(|| "/tmp".into(), std::path::PathBuf::from);
    // Installed from Flathub or the Snap Store, it has a folder of its own there.
    ["", "app/com.discordapp.Discord", "snap.discord"]
        .iter()
        .flat_map(|sub| (0..10).map(move |n| (sub, n)))
        .find_map(|(sub, n)| {
            let at = dir.join(sub).join(format!("discord-ipc-{n}"));
            let s = std::os::unix::net::UnixStream::connect(at).ok()?;
            s.set_write_timeout(Some(ANSWER)).ok()?;
            Some(Box::new(s) as Box<dyn Wire>)
        })
}

/* ------------------------------------------------------------ the connection */

/// Kinds of frame: a message's first four bytes.
const HELLO: u32 = 0;
const MESSAGE: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

struct Conn {
    client_id: String,
    /// When it was last checked that whoever allowed this still does.
    checked: Instant,
    wire: Box<dyn Wire>,
    buf: Vec<u8>,
    next_id: u64,
    state: Seen,
    changed: bool,
}

impl Conn {
    /// Connect as the app `client_id`.
    fn open(client_id: &str) -> anyhow::Result<Self> {
        if !client_id.bytes().all(|b| b.is_ascii_digit()) {
            bail!("the application ID is a long number, from Discord's developer page");
        }
        let wire = dial().context("Discord isn't answering: is its desktop app open?")?;
        Self::hello(wire, client_id)
    }

    fn hello(wire: Box<dyn Wire>, client_id: &str) -> anyhow::Result<Self> {
        let mut c = Self {
            client_id: client_id.to_owned(),
            checked: Instant::now(),
            wire,
            buf: Vec::new(),
            next_id: 0,
            state: Seen {
                connected: true,
                ..Seen::default()
            },
            changed: true,
        };
        c.send(HELLO, &json!({ "v": 1, "client_id": client_id }))?;
        let until = Instant::now() + ANSWER;
        while Instant::now() < until {
            if let Some(m) = c.message()?
                && m["evt"] == "READY"
            {
                return Ok(c);
            }
        }
        bail!("it didn't say hello");
    }

    fn send(&mut self, kind: u32, m: &Json) -> anyhow::Result<()> {
        let text = m.to_string();
        // In one go: Discord takes each write as a whole message.
        let mut out = Vec::with_capacity(8 + text.len());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&(text.len() as u32).to_le_bytes());
        out.extend_from_slice(text.as_bytes());
        self.wire.write_all(&out)?;
        Ok(self.wire.flush()?)
    }

    /// The next message, or `None` when none has come in a moment.
    fn message(&mut self) -> anyhow::Result<Option<Json>> {
        loop {
            let word = |at: usize| {
                let b = self.buf.get(at..at + 4)?;
                Some(u32::from_le_bytes(b.try_into().ok()?))
            };
            if let (Some(kind), Some(len)) = (word(0), word(4)) {
                let end = 8 + len as usize;
                if end > MAX {
                    bail!("it sent more than expected");
                }
                if self.buf.len() >= end {
                    let frame: Vec<u8> = self.buf.drain(..end).collect();
                    let m: Json =
                        serde_json::from_slice(&frame[8..]).context("it sent bad JSON")?;
                    match kind {
                        MESSAGE => return Ok(Some(m)),
                        PING => self.send(PONG, &m)?,
                        CLOSE => {
                            let why = m["message"].as_str().filter(|s| !s.is_empty());
                            bail!(
                                "Discord closed the connection: {}",
                                why.unwrap_or("no reason given")
                            );
                        }
                        _ => {}
                    }
                    continue;
                }
            }
            if !self.wire.ready()? {
                std::thread::sleep(Duration::from_millis(5));
                if !self.wire.ready()? {
                    return Ok(None);
                }
            }
            let mut some = [0u8; 16 << 10];
            match self.wire.read(&mut some) {
                Ok(0) => bail!("it closed"),
                Ok(n) => self.buf.extend_from_slice(&some[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Give `cmd` and wait for the answer, taking in news meanwhile.
    fn call(&mut self, cmd: &str, args: Json, within: Duration) -> anyhow::Result<Json> {
        self.ask(json!({ "cmd": cmd, "args": args }), within)
    }

    fn ask(&mut self, mut m: Json, within: Duration) -> anyhow::Result<Json> {
        self.next_id += 1;
        let nonce = format!("misterhub-{}", self.next_id);
        m["nonce"] = json!(nonce);
        self.send(MESSAGE, &m)?;
        let until = Instant::now() + within;
        while Instant::now() < until {
            let Some(mut got) = self.message()? else {
                continue;
            };
            if got["nonce"].as_str() != Some(&nonce) {
                self.news(&got);
                continue;
            }
            if got["evt"] == "ERROR" {
                let said = got["data"]["message"].as_str().unwrap_or("it failed");
                return Err(Refused(said.to_owned()).into());
            }
            return Ok(got["data"].take());
        }
        bail!("it stopped answering");
    }

    fn news(&mut self, m: &Json) {
        let d = &m["data"];
        match m["evt"].as_str() {
            Some("VOICE_SETTINGS_UPDATE") => self.state.voice(d),
            Some("VOICE_CHANNEL_SELECT") => {
                self.state.channel = d["channel_id"].as_str().map(str::to_owned);
            }
            _ => return,
        }
        self.changed = true;
    }

    /// Show who allowed this app, with a new login when the old one has run out. Returns their
    /// name.
    fn authenticate(
        &mut self,
        store: &Store,
        client_id: &str,
        url: &str,
    ) -> anyhow::Result<String> {
        let login = store
            .get(client_id)
            .context("sign in to it first, in Settings › Connections")?;
        let with = |l: &Login| json!({ "access_token": l.access });
        let who = match self.call("AUTHENTICATE", with(&login), ANSWER) {
            Err(e) if e.is::<Refused>() => {
                let new = renew(store, url, &login)?;
                self.call("AUTHENTICATE", with(&new), ANSWER)?
            }
            other => other?,
        };
        Ok(who["user"]["username"].as_str().unwrap_or("").to_owned())
    }

    /// Ask how things stand, and to be told when they change.
    fn follow(&mut self) -> anyhow::Result<()> {
        for evt in ["VOICE_SETTINGS_UPDATE", "VOICE_CHANNEL_SELECT"] {
            self.ask(
                json!({ "cmd": "SUBSCRIBE", "args": {}, "evt": evt }),
                ANSWER,
            )?;
        }
        let voice = self.call("GET_VOICE_SETTINGS", json!({}), ANSWER)?;
        self.state.voice(&voice);
        let channel = self.call("GET_SELECTED_VOICE_CHANNEL", json!({}), ANSWER)?;
        self.state.channel = channel["id"].as_str().map(str::to_owned);
        self.changed = true;
        Ok(())
    }

    fn set_voice(&mut self, change: Json) -> anyhow::Result<()> {
        let now = self.call("SET_VOICE_SETTINGS", change, ANSWER)?;
        self.state.voice(&now);
        self.changed = true;
        Ok(())
    }

    fn select(&mut self, channel: Option<&str>) -> anyhow::Result<()> {
        let mut args = json!({ "channel_id": channel });
        if channel.is_some() {
            // Pressing the key is their yes to leaving the channel they're in for this one.
            args["force"] = json!(true);
        }
        self.call("SELECT_VOICE_CHANNEL", args, JOIN)?;
        self.state.channel = channel.map(str::to_owned);
        self.changed = true;
        Ok(())
    }

    fn key(&mut self, what: &DiscordDo) -> anyhow::Result<()> {
        let s = &self.state;
        match what {
            DiscordDo::Verb(v) => match v {
                // As Discord's own button does: talking again also ends being deafened.
                DiscordVerb::Mute if s.deafened => {
                    self.set_voice(json!({ "deaf": false }))?;
                    if self.state.muted {
                        self.set_voice(json!({ "mute": false }))?;
                    }
                    Ok(())
                }
                DiscordVerb::Mute => self.set_voice(json!({ "mute": !s.muted })),
                DiscordVerb::Deafen => self.set_voice(json!({ "deaf": !s.deafened })),
                DiscordVerb::PushToTalk => {
                    let mode = if s.push_to_talk {
                        "VOICE_ACTIVITY"
                    } else {
                        "PUSH_TO_TALK"
                    };
                    self.set_voice(json!({ "mode": { "type": mode } }))
                }
                DiscordVerb::NoiseSuppression => {
                    self.set_voice(json!({ "noise_suppression": !s.noise_suppression }))
                }
                DiscordVerb::Leave => self.select(None),
            },
            // The same again leaves it.
            DiscordDo::Join(_) if s.is_on(what) => self.select(None),
            DiscordDo::Join(j) => self.select(Some(&j.join)),
            // Discord plays it to whoever is in the channel, so without one there's nobody.
            DiscordDo::Sound(_) if s.channel.is_none() => {
                Err(Refused("join a voice channel first".into()).into())
            }
            DiscordDo::Sound(sound) => {
                let mut args = json!({ "sound_id": sound.soundboard });
                if let Some(server) = &sound.server {
                    args["guild_id"] = json!(server);
                }
                self.call("PLAY_SOUNDBOARD_SOUND", args, ANSWER).map(|_| ())
            }
        }
    }

    fn show(&mut self) {
        if std::mem::take(&mut self.changed) {
            *seen() = self.state.clone();
        }
    }
}

impl Link for Conn {
    type Do = DiscordDo;
    const NAME: &'static str = NAME;

    fn connect(client_id: &str) -> anyhow::Result<Self> {
        // Nothing to connect for until someone has signed in.
        STORE
            .get(client_id)
            .context("sign in to it first, in Settings › Connections")?;
        let mut c = Self::open(client_id)?;
        c.authenticate(&STORE, client_id, TOKEN_URL)?;
        c.follow()?;
        c.show();
        Ok(c)
    }

    fn perform(&mut self, what: &DiscordDo) -> anyhow::Result<()> {
        self.key(what)
    }

    fn pump(&mut self) -> anyhow::Result<()> {
        while let Some(m) = self.message()? {
            self.news(&m);
        }
        // Signing out is done in the Settings window, a program of its own.
        if self.checked.elapsed() >= Duration::from_secs(5) {
            self.checked = Instant::now();
            if STORE.get(&self.client_id).is_none() {
                bail!("signed out");
            }
        }
        self.show();
        Ok(())
    }

    fn lost() {
        *seen() = Seen::default();
    }
}

/* ------------------------------------------------------------ for Settings */

/// The name of who is signed in through `client_id`.
pub fn signed_in(client_id: &str) -> Option<String> {
    STORE.get(client_id).map(|l| l.name)
}

/// Have Discord ask its user to allow the app `client_id`, wait for the answer, and return who
/// it is.
pub fn sign_in(client_id: &str) -> anyhow::Result<String> {
    let mut c = Conn::open(client_id)?;
    c.sign_in(&STORE, client_id, TOKEN_URL)
}

pub fn sign_out() -> anyhow::Result<()> {
    STORE.forget()
}

/// A voice channel: its id and name, and its server's name.
pub struct Channel {
    pub id: String,
    pub name: String,
    pub server: String,
}

/// The voice channels of the servers whoever signed in is in.
pub fn channels(client_id: &str) -> anyhow::Result<Vec<Channel>> {
    let mut c = Conn::open(client_id)?;
    c.authenticate(&STORE, client_id, TOKEN_URL)?;
    c.channels()
}

/// A soundboard sound: its id and name, and the id and name of the server it belongs to (empty
/// for Discord's own).
pub struct Sound {
    pub id: String,
    pub name: String,
    pub server: String,
    pub server_name: String,
}

/// The soundboard sounds whoever signed in can play. Discord doesn't document this for others,
/// so a version of it may refuse.
pub fn sounds(client_id: &str) -> anyhow::Result<Vec<Sound>> {
    let mut c = Conn::open(client_id)?;
    c.authenticate(&STORE, client_id, TOKEN_URL)?;
    c.sounds()
}

/// A secret and what is shown of it at first, so that only who began signing in can finish.
fn verifier() -> anyhow::Result<(String, String)> {
    let secret = crate::api::random_hex(32)?;
    let shown = base64_url(&Sha256::digest(secret.as_bytes()));
    Ok((secret, shown))
}

/// Base64 as addresses write it, without padding.
fn base64_url(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = c.iter().fold(0u32, |n, &b| n << 8 | u32::from(b)) << (8 * (3 - c.len()));
        for i in 0..=c.len() {
            out.push(ABC[(n >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    out
}

impl Conn {
    fn sign_in(&mut self, store: &Store, client_id: &str, url: &str) -> anyhow::Result<String> {
        let (secret, shown) = verifier()?;
        let allowed = self.call(
            "AUTHORIZE",
            json!({
                "client_id": client_id, "scopes": SCOPES,
                "code_challenge": shown, "code_challenge_method": "S256",
            }),
            ALLOW,
        )?;
        let code = allowed["code"].as_str().context("Discord sent no code")?;
        let mut pairs = vec![
            ("client_id", client_id),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("code_verifier", &secret),
        ];
        let (mut status, mut answer) = post_form(url, &pairs)?;
        // An app with an address to go back to may have to name it, though nothing goes there.
        if status == 400 && answer.to_string().contains("redirect") {
            pairs.push(("redirect_uri", "http://localhost"));
            (status, answer) = post_form(url, &pairs)?;
        }
        if status != 200 {
            bail!("{}", reason(status, &answer));
        }
        let mut login = Login::from_answer(client_id, &answer)?;
        store.set(Some(&login))?;
        login.name = self.authenticate(store, client_id, url)?;
        store.set(Some(&login))?;
        Ok(login.name)
    }

    fn sounds(&mut self) -> anyhow::Result<Vec<Sound>> {
        let text = |v: &Json| v.as_str().unwrap_or("").to_owned();
        let got = self.call("GET_SOUNDBOARD_SOUNDS", json!({}), JOIN)?;
        // A list, or a list inside what's answered: only seen described, not in use.
        let list = got
            .as_array()
            .or_else(|| got["soundboard_sounds"].as_array())
            .or_else(|| got["sounds"].as_array())
            .context("it doesn't tell which sounds there are")?
            .clone();
        let servers = self.call("GET_GUILDS", json!({}), ANSWER)?;
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        Ok((list.iter())
            .map(|s| {
                // Discord's own come with a server "0", or none.
                let server = Some(text(&s["guild_id"])).filter(|g| g != "0" && digits(g));
                let server = server.unwrap_or_default();
                let named = (servers["guilds"].as_array().into_iter().flatten())
                    .find(|g| !server.is_empty() && g["id"] == server.as_str());
                Sound {
                    id: text(&s["sound_id"]),
                    name: text(&s["name"]),
                    server_name: named.map(|g| text(&g["name"])).unwrap_or_default(),
                    server,
                }
            })
            .filter(|s| digits(&s.id))
            .collect())
    }

    fn channels(&mut self) -> anyhow::Result<Vec<Channel>> {
        let list = |v: &Json| v.as_array().cloned().unwrap_or_default();
        let text = |v: &Json| v.as_str().unwrap_or("").to_owned();
        let servers = self.call("GET_GUILDS", json!({}), ANSWER)?;
        let mut out = Vec::new();
        for s in list(&servers["guilds"]) {
            let got = match self.call("GET_CHANNELS", json!({ "guild_id": s["id"] }), ANSWER) {
                Err(e) if e.is::<Refused>() => continue,
                other => other?,
            };
            // Voice channels and stages.
            let voice = list(&got["channels"]);
            let voice = voice.iter().filter(|c| c["type"] == 2 || c["type"] == 13);
            out.extend(voice.map(|c| Channel {
                id: text(&c["id"]),
                name: text(&c["name"]),
                server: text(&s["name"]),
            }));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DiscordJoin, DiscordSound};
    use crate::oauth::tests::{login, server};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;

    impl Wire for TcpStream {
        fn ready(&mut self) -> std::io::Result<bool> {
            self.set_read_timeout(Some(Duration::from_millis(1)))?;
            let there = self.peek(&mut [0]);
            self.set_read_timeout(None)?;
            match there {
                Ok(_) => Ok(true),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    Ok(false)
                }
                Err(e) => Err(e),
            }
        }
    }

    fn frame(kind: u32, m: &Json) -> Vec<u8> {
        let t = m.to_string();
        let mut out = kind.to_le_bytes().to_vec();
        out.extend((t.len() as u32).to_le_bytes());
        out.extend(t.as_bytes());
        out
    }

    fn read_frame(from: &mut impl Read) -> Option<(u32, Json)> {
        let mut head = [0; 8];
        from.read_exact(&mut head).ok()?;
        let mut body = vec![0; u32::from_le_bytes(head[4..].try_into().unwrap()) as usize];
        from.read_exact(&mut body).ok()?;
        let kind = u32::from_le_bytes(head[..4].try_into().unwrap());
        Some((kind, serde_json::from_slice(&body).unwrap()))
    }

    /// A stand-in for Discord: who has the access token "good" is let in.
    fn stand_in() -> (Conn, Arc<Mutex<Vec<String>>>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = server.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        std::thread::spawn(move || {
            let (mut s, _) = server.accept().unwrap();
            let (kind, hello) = read_frame(&mut s).unwrap();
            assert_eq!((kind, &hello["client_id"]), (HELLO, &json!("123")));
            // A ping first, and the hello in two pieces.
            s.write_all(&frame(PING, &json!({ "n": 1 }))).unwrap();
            let ready = frame(
                MESSAGE,
                &json!({ "cmd": "DISPATCH", "evt": "READY", "data": { "v": 1 } }),
            );
            s.write_all(&ready[..10]).unwrap();
            std::thread::sleep(Duration::from_millis(30));
            s.write_all(&ready[10..]).unwrap();
            assert_eq!(read_frame(&mut s).unwrap(), (PONG, json!({ "n": 1 })));
            while let Some((_, m)) = read_frame(&mut s) {
                let cmd = m["cmd"].as_str().unwrap();
                let args = &m["args"];
                let data = match cmd {
                    "AUTHORIZE" => {
                        assert_eq!(args["code_challenge_method"], "S256");
                        json!({ "code": "allowed" })
                    }
                    "AUTHENTICATE" if args["access_token"] != "good" => {
                        let e = json!({ "code": 4009, "message": "Invalid access token" });
                        let e =
                            json!({ "cmd": cmd, "evt": "ERROR", "data": e, "nonce": m["nonce"] });
                        s.write_all(&frame(MESSAGE, &e)).unwrap();
                        continue;
                    }
                    "AUTHENTICATE" => json!({ "user": { "username": "sam" } }),
                    "GET_VOICE_SETTINGS" => {
                        json!({ "mute": false, "deaf": false, "mode": { "type": "VOICE_ACTIVITY" }, "noise_suppression": true })
                    }
                    "GET_SELECTED_VOICE_CHANNEL" => Json::Null,
                    "GET_GUILDS" => json!({ "guilds": [{ "id": "5", "name": "Friends" }] }),
                    "GET_CHANNELS" => json!({ "channels": [
                        { "id": "1", "name": "chat", "type": 0 }, { "id": "2", "name": "Lounge", "type": 2 }] }),
                    "GET_SOUNDBOARD_SOUNDS" => json!([
                        { "sound_id": "1", "name": "quack", "guild_id": "0" },
                        { "sound_id": "77", "name": "horn", "guild_id": "5" },
                        { "sound_id": "x", "name": "not one" }]),
                    // The settings as they are now.
                    "SET_VOICE_SETTINGS" => args.clone(),
                    _ => Json::Null,
                };
                if !cmd.starts_with("GET_") && cmd != "AUTHORIZE" {
                    seen.lock().unwrap().push(format!("{cmd} {args}"));
                }
                let answer = json!({ "cmd": cmd, "evt": null, "data": data, "nonce": m["nonce"] });
                s.write_all(&frame(MESSAGE, &answer)).unwrap();
                if cmd == "SELECT_VOICE_CHANNEL" && args["channel_id"].is_null() {
                    // Muted in Discord itself, meanwhile.
                    let d = json!({ "cmd": "DISPATCH", "evt": "VOICE_SETTINGS_UPDATE", "data": { "mute": true } });
                    s.write_all(&frame(MESSAGE, &d)).unwrap();
                }
            }
        });
        let wire = TcpStream::connect(at).unwrap();
        (Conn::hello(Box::new(wire), "123").unwrap(), asked)
    }

    #[test]
    fn does_what_keys_ask_and_follows_what_is_on() {
        let (mut c, asked) = stand_in();
        c.follow().unwrap();
        let verb = DiscordDo::Verb;
        assert!(c.state.is_on(&verb(DiscordVerb::NoiseSuppression)));
        assert!(!c.state.is_on(&verb(DiscordVerb::Mute)));
        let lounge = DiscordDo::Join(DiscordJoin {
            join: "2".into(),
            name: None,
        });
        asked.lock().unwrap().clear();
        c.key(&verb(DiscordVerb::Deafen)).unwrap();
        // Deafened is muted too, and unmuting ends both.
        assert!(c.state.is_on(&verb(DiscordVerb::Mute)));
        c.key(&verb(DiscordVerb::Mute)).unwrap();
        assert!(!c.state.deafened);
        c.key(&verb(DiscordVerb::PushToTalk)).unwrap();
        assert!(c.state.push_to_talk);
        let horn = DiscordDo::Sound(DiscordSound {
            soundboard: "77".into(),
            server: Some("5".into()),
            name: None,
        });
        let e = c.key(&horn).unwrap_err().to_string();
        assert!(e.contains("join a voice channel"), "{e}");
        c.key(&lounge).unwrap();
        assert!(c.state.is_on(&lounge));
        c.key(&horn).unwrap();
        assert!(!c.state.is_on(&horn));
        c.key(&lounge).unwrap();
        assert!(!c.state.is_on(&lounge));
        assert_eq!(
            *asked.lock().unwrap(),
            [
                r#"SET_VOICE_SETTINGS {"deaf":true}"#,
                r#"SET_VOICE_SETTINGS {"deaf":false}"#,
                r#"SET_VOICE_SETTINGS {"mode":{"type":"PUSH_TO_TALK"}}"#,
                r#"SELECT_VOICE_CHANNEL {"channel_id":"2","force":true}"#,
                r#"PLAY_SOUNDBOARD_SOUND {"sound_id":"77","guild_id":"5"}"#,
                r#"SELECT_VOICE_CHANNEL {"channel_id":null}"#,
            ]
        );
        let until = Instant::now() + Duration::from_secs(5);
        while !c.state.muted {
            assert!(Instant::now() < until, "no news of the mute");
            if let Some(m) = c.message().unwrap() {
                c.news(&m);
            }
        }
        let got = c.sounds().unwrap();
        let got: Vec<_> = (got.iter())
            .map(|s| [&s.id, &s.name, &s.server, &s.server_name].map(|x| x.as_str()))
            .collect();
        assert_eq!(
            got,
            [["1", "quack", "", ""], ["77", "horn", "5", "Friends"]]
        );
        let got = c.channels().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].name.as_str(), got[0].server.as_str()),
            ("Lounge", "Friends")
        );
    }

    #[test]
    fn signs_in_and_renews_a_login_that_ran_out() {
        let (at, asked) = server(|line, _| {
            // Discord wants to hear the address to go back to.
            if line.contains("authorization_code") && !line.contains("redirect_uri") {
                return (
                    400,
                    json!({ "error": "invalid_request", "error_description": "Missing redirect_uri" }),
                );
            }
            (200, json!({ "access_token": "good", "refresh_token": "r" }))
        });
        let store = Store::Memory(Mutex::new(None));
        let (mut c, _) = stand_in();
        assert!(c.authenticate(&store, "123", &at).is_err());
        assert_eq!(c.sign_in(&store, "123", &at).unwrap(), "sam");
        assert_eq!(store.get("123").unwrap().name, "sam");
        assert!(asked.lock().unwrap()[1].contains("code=allowed&code_verifier="));

        let old = Login {
            client_id: "123".into(),
            ..login("old")
        };
        let store = Store::Memory(Mutex::new(Some(old)));
        assert_eq!(c.authenticate(&store, "123", &at).unwrap(), "sam");
        assert_eq!(store.get("123").unwrap().access, "good");
    }

    #[test]
    fn base64_for_addresses() {
        // From RFC 7636, appendix B.
        let secret = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            base64_url(&Sha256::digest(secret.as_bytes())),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(base64_url(&[0xfb, 0xff]), "-_8");
    }

    /// Over a real named pipe: a write goes through while nothing has come to read.
    #[cfg(windows)]
    #[test]
    fn talks_over_a_named_pipe() {
        use std::os::windows::io::{FromRawHandle, RawHandle};
        use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
        use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE};
        let name = format!(r"\\.\pipe\misterhub-test-{}", std::process::id());
        let wide = windows::core::HSTRING::from(name.as_str());
        let pipe = unsafe {
            CreateNamedPipeW(
                &wide,
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE,
                1,
                4096,
                4096,
                0,
                None,
            )
        };
        assert!(!pipe.is_invalid());
        let raw = pipe.0 as usize;
        std::thread::spawn(move || {
            let pipe = windows::Win32::Foundation::HANDLE(raw as RawHandle);
            // An error means the other side was faster.
            let _ = unsafe { ConnectNamedPipe(pipe, None) };
            let mut s = unsafe { std::fs::File::from_raw_handle(raw as RawHandle) };
            read_frame(&mut s).unwrap();
            std::thread::sleep(Duration::from_millis(50));
            let ready = json!({ "cmd": "DISPATCH", "evt": "READY" });
            s.write_all(&frame(MESSAGE, &ready)).unwrap();
            let (_, m) = read_frame(&mut s).unwrap();
            let answer = json!({ "data": { "mute": true }, "nonce": m["nonce"] });
            s.write_all(&frame(MESSAGE, &answer)).unwrap();
            s.flush().unwrap();
            // Wait for the other side to read it and go.
            let _ = read_frame(&mut s);
        });
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&name)
            .unwrap();
        let mut c = Conn::hello(Box::new(f), "123").unwrap();
        assert!(c.message().unwrap().is_none());
        c.set_voice(json!({ "mute": true })).unwrap();
        assert!(c.state.muted);
    }
}
