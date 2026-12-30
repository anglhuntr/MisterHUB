//! Twitch, through its web API (Helix), for the channel of whoever signed in: clips, stream
//! markers, ads, and chat and its modes. Signing in is done on twitch.tv with a short code
//! (Twitch's device flow), so MisterHUB never sees a password.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde_json::{Value as Json, json};

use crate::config::{TwitchDo, TwitchVerb};
use crate::oauth::{Login, Store, post_form, reason, renew};
use crate::{http, log, secrets};

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX: usize = 1 << 20;

/// What MisterHUB asks to be let do: what its actions need, and nothing else.
const SCOPES: &str = "channel:edit:commercial channel:manage:ads channel:manage:broadcast \
clips:edit moderator:manage:chat_messages moderator:manage:chat_settings \
moderator:manage:shield_mode user:write:chat";

/// Twitch's addresses, and where the login is kept.
struct Twitch {
    id: String,
    api: String,
    store: Store,
}

static TWITCH: LazyLock<Twitch> = LazyLock::new(|| Twitch {
    id: "https://id.twitch.tv/oauth2".into(),
    api: "https://api.twitch.tv/helix".into(),
    store: Store::Secret(secrets::TWITCH),
});

/* ------------------------------------------------------------ signing in */

/// A sign-in waiting for its code to be typed on twitch.tv.
struct Waiting {
    client_id: String,
    device_code: String,
    every: Duration,
    until: Instant,
}

static WAITING: Mutex<Option<Waiting>> = Mutex::new(None);
/// Counts the sign-ins begun, so an older one stops waiting.
static BEGUN: AtomicU64 = AtomicU64::new(0);

/// The name of who is signed in through `client_id`.
pub fn signed_in(client_id: &str) -> Option<String> {
    TWITCH.store.get(client_id).map(|l| l.name)
}

/// Begin signing in: the code to type, and the page to type it on.
pub fn begin(client_id: &str) -> anyhow::Result<(String, String)> {
    let (code, page, waiting) = TWITCH.begin(client_id)?;
    BEGUN.fetch_add(1, Ordering::SeqCst);
    *WAITING.lock().unwrap_or_else(|e| e.into_inner()) = Some(waiting);
    Ok((code, page))
}

/// Wait for the sign-in begun last to be finished on twitch.tv, and return who it is.
pub fn finish() -> anyhow::Result<String> {
    let turn = BEGUN.load(Ordering::SeqCst);
    let waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner()).take();
    let mut w = waiting.context("no sign-in was begun")?;
    loop {
        std::thread::sleep(w.every);
        if BEGUN.load(Ordering::SeqCst) != turn {
            bail!("another sign-in was begun");
        }
        if Instant::now() >= w.until {
            bail!("the code ran out: sign in again for a new one");
        }
        if let Some(login) = TWITCH.poll(&mut w)? {
            return Ok(login.name);
        }
    }
}

/// Forget who is signed in, and tell Twitch so.
pub fn sign_out(client_id: &str) -> anyhow::Result<()> {
    // One still waiting gives up.
    BEGUN.fetch_add(1, Ordering::SeqCst);
    let login = TWITCH.store.get(client_id);
    TWITCH.store.set(None)?;
    if let Some(l) = login {
        let url = format!("{}/revoke", TWITCH.id);
        let _ = post_form(&url, &[("client_id", client_id), ("token", &l.access)]);
    }
    Ok(())
}

/* ------------------------------------------------------------ doing things */

/// The chat modes and shield mode that are on, as last heard, and when a key last showed one.
#[derive(Default)]
struct Seen {
    on: HashMap<TwitchVerb, bool>,
    wanted: Option<Instant>,
}

static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Mutex::default);

fn seen() -> MutexGuard<'static, Seen> {
    SEEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether what `what` does is on: a chat mode, or shield mode.
pub fn on(what: &TwitchDo) -> bool {
    let TwitchDo::Verb(v) = what else {
        return false;
    };
    if v.chat_mode().is_none() && *v != TwitchVerb::Shield {
        return false;
    }
    let mut s = seen();
    s.wanted = Some(Instant::now());
    s.on.get(v) == Some(&true)
}

enum Cmd {
    /// The app signed in through, or `None` when Twitch is turned off.
    App(Option<String>),
    Do(TwitchDo),
}

static WORKER: Mutex<Option<Sender<Cmd>>> = Mutex::new(None);

pub fn watch(client_id: Option<&str>) {
    let client_id = client_id.map(str::trim).filter(|c| !c.is_empty());
    let mut w = WORKER.lock().unwrap_or_else(|e| e.into_inner());
    if w.is_none() && client_id.is_some() {
        let (tx, rx) = channel();
        let started = std::thread::Builder::new()
            .name("twitch".into())
            .spawn(move || run(rx));
        match started {
            Ok(_) => *w = Some(tx),
            Err(e) => log!("Twitch: starting its thread: {e}"),
        }
    }
    if let Some(tx) = &*w {
        let _ = tx.send(Cmd::App(client_id.map(str::to_owned)));
    }
}

/// Carry out `what`, after whatever was asked before it.
pub fn act(what: &TwitchDo) {
    match &*WORKER.lock().unwrap_or_else(|e| e.into_inner()) {
        Some(tx) => {
            let _ = tx.send(Cmd::Do(what.clone()));
        }
        None => off(),
    }
}

fn off() {
    failed("it isn't turned on: do that in Settings › Connections");
}

fn failed(why: &str) {
    log!("Twitch: {why}");
    crate::trouble::tell(crate::trouble::TWITCH, why);
}

/// How often the modes are asked for while a key shows one: they can be changed on twitch.tv.
const LOOK: Duration = Duration::from_secs(30);

fn run(rx: Receiver<Cmd>) {
    let mut app: Option<String> = None;
    let mut looked: Option<Instant> = None;
    let mut said = String::new();
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(Cmd::App(a)) => {
                if a != app {
                    app = a;
                    looked = None;
                    *seen() = Seen::default();
                }
            }
            Ok(Cmd::Do(what)) => match &app {
                Some(id) => match TWITCH.perform(id, &what) {
                    Ok(Some((verb, on))) => {
                        seen().on.insert(verb, on);
                    }
                    Ok(None) => {}
                    Err(e) => failed(&format!("{e:#}")),
                },
                None => off(),
            },
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let shown = seen()
            .wanted
            .is_some_and(|w| w.elapsed() < Duration::from_secs(5));
        if let Some(id) = &app
            && shown
            && looked.is_none_or(|l| l.elapsed() >= LOOK)
            // Not signed in is no news here: the Settings page says it.
            && TWITCH.store.get(id).is_some()
        {
            looked = Some(Instant::now());
            match TWITCH.modes(id) {
                Ok(on) => {
                    said.clear();
                    seen().on = on;
                }
                Err(e) => {
                    let why = format!("{e:#}");
                    if why != said {
                        log!("Twitch: asking which chat modes are on: {why}");
                        said = why;
                    }
                }
            }
        }
    }
}

impl TwitchVerb {
    /// What Twitch calls the chat mode this switches.
    fn chat_mode(self) -> Option<&'static str> {
        Some(match self {
            TwitchVerb::SlowChat => "slow_mode",
            TwitchVerb::FollowersOnly => "follower_mode",
            TwitchVerb::SubscribersOnly => "subscriber_mode",
            TwitchVerb::EmotesOnly => "emote_mode",
            _ => return None,
        })
    }

    const MODES: [Self; 4] = [
        Self::SlowChat,
        Self::FollowersOnly,
        Self::SubscribersOnly,
        Self::EmotesOnly,
    ];
}

impl Twitch {
    fn begin(&self, client_id: &str) -> anyhow::Result<(String, String, Waiting)> {
        let (status, d) = post_form(
            &format!("{}/device", self.id),
            &[("client_id", client_id), ("scopes", SCOPES)],
        )?;
        if status != 200 {
            bail!("{}", reason(status, &d));
        }
        let part = |k: &str| d[k].as_str().context("Twitch sent no code to type");
        let page = part("verification_uri")?;
        // It's opened in the browser: nowhere but Twitch.
        if !page.starts_with("https://www.twitch.tv/") {
            bail!("Twitch sent an odd page to sign in on: {page}");
        }
        let secs = |k: &str, usual| Duration::from_secs(d[k].as_u64().unwrap_or(usual));
        Ok((
            part("user_code")?.to_owned(),
            page.to_owned(),
            Waiting {
                client_id: client_id.to_owned(),
                device_code: part("device_code")?.to_owned(),
                every: secs("interval", 5).clamp(Duration::from_secs(1), Duration::from_secs(60)),
                until: Instant::now() + secs("expires_in", 1800).min(Duration::from_secs(3600)),
            },
        ))
    }

    /// Whether the code has been typed yet; if so, keep the login.
    fn poll(&self, w: &mut Waiting) -> anyhow::Result<Option<Login>> {
        let (status, d) = post_form(
            &format!("{}/token", self.id),
            &[
                ("client_id", &w.client_id),
                ("scopes", SCOPES),
                ("device_code", &w.device_code),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ],
        )?;
        if status != 200 {
            let why = reason(status, &d);
            if why == "authorization_pending" {
                return Ok(None);
            }
            if why == "slow_down" {
                w.every += Duration::from_secs(5);
                return Ok(None);
            }
            bail!("{why}");
        }
        let mut login = Login::from_answer(&w.client_id, &d)?;
        let auth = format!("OAuth {}", login.access);
        let (status, who) = http::request(
            "GET",
            &format!("{}/validate", self.id),
            &[("Authorization", &auth)],
            None,
            TIMEOUT,
            MAX,
        )?;
        let who: Json = serde_json::from_slice(&who).unwrap_or(Json::Null);
        if status != 200 {
            bail!("{}", reason(status, &who));
        }
        login.user = who["user_id"]
            .as_str()
            .context("Twitch didn't say who signed in")?
            .to_owned();
        login.name = who["login"].as_str().unwrap_or("").to_owned();
        self.store.set(Some(&login))?;
        Ok(Some(login))
    }

    /// Ask Helix. `{me}` in `path` stands for the id of who is signed in.
    fn ask(
        &self,
        client_id: &str,
        method: &str,
        path: &str,
        body: Option<&dyn Fn(&str) -> Json>,
    ) -> anyhow::Result<Json> {
        let mut login = self
            .store
            .get(client_id)
            .context("sign in to it first, in Settings › Connections")?;
        let mut renewed = false;
        loop {
            let auth = format!("Bearer {}", login.access);
            let body = body.map(|b| b(&login.user).to_string());
            let (status, answer) = http::request(
                method,
                &format!("{}{}", self.api, path.replace("{me}", &login.user)),
                &[
                    ("Authorization", &auth),
                    ("Client-Id", client_id),
                    ("Content-Type", "application/json"),
                ],
                body.as_deref().map(str::as_bytes),
                TIMEOUT,
                MAX,
            )?;
            let answer = serde_json::from_slice(&answer).unwrap_or(Json::Null);
            match status {
                200..=299 => return Ok(answer),
                401 if !renewed => {
                    renewed = true;
                    login = renew(&self.store, &format!("{}/token", self.id), &login)?;
                }
                _ => bail!("{}", reason(status, &answer)),
            }
        }
    }

    /// Which modes are on.
    fn modes(&self, client_id: &str) -> anyhow::Result<HashMap<TwitchVerb, bool>> {
        let chat = self.ask(
            client_id,
            "GET",
            "/chat/settings?broadcaster_id={me}&moderator_id={me}",
            None,
        )?;
        let mut on: HashMap<_, _> = TwitchVerb::MODES
            .into_iter()
            .filter_map(|v| Some((v, chat["data"][0][v.chat_mode()?].as_bool()?)))
            .collect();
        on.insert(TwitchVerb::Shield, self.shield(client_id)?);
        Ok(on)
    }

    fn shield(&self, client_id: &str) -> anyhow::Result<bool> {
        let path = "/moderation/shield_mode?broadcaster_id={me}&moderator_id={me}";
        let d = self.ask(client_id, "GET", path, None)?;
        Ok(d["data"][0]["is_active"].as_bool() == Some(true))
    }

    /// Do `what`; for a mode, say which way it is now.
    fn perform(
        &self,
        client_id: &str,
        what: &TwitchDo,
    ) -> anyhow::Result<Option<(TwitchVerb, bool)>> {
        let ask = |method, path: &str| self.ask(client_id, method, path, None);
        let send = |method, path: &str, body: &dyn Fn(&str) -> Json| {
            self.ask(client_id, method, path, Some(body))
        };
        match what {
            TwitchDo::Verb(v) => match v {
                TwitchVerb::Clip => ask("POST", "/clips?broadcaster_id={me}").map(drop)?,
                TwitchVerb::Marker => {
                    send("POST", "/streams/markers", &|me| json!({ "user_id": me })).map(drop)?
                }
                TwitchVerb::SnoozeAd => {
                    ask("POST", "/channels/ads/schedule/snooze?broadcaster_id={me}").map(drop)?;
                }
                TwitchVerb::ClearChat => ask(
                    "DELETE",
                    "/moderation/chat?broadcaster_id={me}&moderator_id={me}",
                )
                .map(drop)?,
                TwitchVerb::Shield => {
                    let on = !self.shield(client_id)?;
                    let path = "/moderation/shield_mode?broadcaster_id={me}&moderator_id={me}";
                    send("PUT", path, &|_| json!({ "is_active": on }))?;
                    return Ok(Some((*v, on)));
                }
                _ => {
                    let mode = v.chat_mode().context("not a chat mode")?;
                    let path = "/chat/settings?broadcaster_id={me}&moderator_id={me}";
                    let now = ask("GET", path)?;
                    let on = now["data"][0][mode].as_bool() != Some(true);
                    send("PATCH", path, &|_| json!({ mode: on }))?;
                    return Ok(Some((*v, on)));
                }
            },
            TwitchDo::Ad { ad } => {
                let ad = *ad;
                send(
                    "POST",
                    "/channels/commercial",
                    &|me| json!({ "broadcaster_id": me, "length": ad }),
                )?;
            }
            TwitchDo::Mark { marker } => {
                send(
                    "POST",
                    "/streams/markers",
                    &|me| json!({ "user_id": me, "description": marker }),
                )?;
            }
            TwitchDo::Title { title } => {
                send(
                    "PATCH",
                    "/channels?broadcaster_id={me}",
                    &|_| json!({ "title": title }),
                )?;
            }
            TwitchDo::Say { say } => {
                let d = send(
                    "POST",
                    "/chat/messages",
                    &|me| json!({ "broadcaster_id": me, "sender_id": me, "message": say }),
                )?;
                // Taken, but held back or dropped.
                if d["data"][0]["is_sent"].as_bool() == Some(false) {
                    let why = d["data"][0]["drop_reason"]["message"].as_str();
                    bail!(
                        "the message wasn't sent: {}",
                        why.unwrap_or("no reason given")
                    );
                }
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oauth::tests::{login, server};

    fn twitch(at: &str, has: Option<Login>) -> Twitch {
        Twitch {
            id: format!("{at}/oauth2"),
            api: format!("{at}/helix"),
            store: Store::Memory(Mutex::new(has)),
        }
    }

    #[test]
    fn signs_in_with_a_code() {
        let tries = AtomicU64::new(0);
        let (at, asked) = server(move |line, auth| {
            if line.starts_with("POST /oauth2/device") {
                assert!(line.contains("scopes=channel%3Aedit%3Acommercial%20"));
                let d = json!({ "device_code": "dev", "user_code": "ABCD", "expires_in": 1800,
                    "interval": 5, "verification_uri": "https://www.twitch.tv/activate" });
                (200, d)
            } else if line.starts_with("POST /oauth2/token") {
                assert!(line.contains("device_code=dev"));
                if tries.fetch_add(1, Ordering::SeqCst) == 0 {
                    return (
                        400,
                        json!({ "status": 400, "message": "authorization_pending" }),
                    );
                }
                (
                    200,
                    json!({ "access_token": "a", "refresh_token": "r", "expires_in": 1 }),
                )
            } else {
                assert_eq!(auth, "OAuth a");
                (200, json!({ "login": "sam", "user_id": "42" }))
            }
        });
        let t = twitch(&at, None);
        let (code, page, mut w) = t.begin("app").unwrap();
        assert_eq!(
            (code.as_str(), page.as_str()),
            ("ABCD", "https://www.twitch.tv/activate")
        );
        assert!(t.poll(&mut w).unwrap().is_none());
        assert_eq!(t.poll(&mut w).unwrap().unwrap().name, "sam");
        let kept = t.store.get("app").unwrap();
        assert_eq!((kept.access.as_str(), kept.user.as_str()), ("a", "42"));
        assert_eq!(asked.lock().unwrap().len(), 4);
    }

    #[test]
    fn a_page_elsewhere_is_never_opened() {
        let (at, _) = server(|_, _| {
            let d = json!({ "device_code": "d", "user_code": "u", "verification_uri": "https://twitch.example/" });
            (200, d)
        });
        assert!(twitch(&at, None).begin("app").is_err());
    }

    #[test]
    fn does_what_keys_ask_for_who_is_signed_in() {
        let (at, asked) = server(|line, auth| {
            assert_eq!(auth, "Bearer one");
            if line.starts_with("GET /helix/chat/settings") {
                (
                    200,
                    json!({ "data": [{ "slow_mode": false, "emote_mode": true }] }),
                )
            } else if line.starts_with("GET /helix/moderation/shield_mode") {
                (200, json!({ "data": [{ "is_active": true }] }))
            } else if line.contains("spam") {
                let d = json!({ "is_sent": false, "drop_reason": { "message": "held" } });
                (200, json!({ "data": [d] }))
            } else {
                (204, Json::Null)
            }
        });
        let t = twitch(&at, Some(login("one")));
        let does = |what: TwitchDo| t.perform("app", &what);
        let verb = |v| does(TwitchDo::Verb(v)).unwrap();
        assert_eq!(verb(TwitchVerb::Clip), None);
        assert_eq!(
            verb(TwitchVerb::SlowChat),
            Some((TwitchVerb::SlowChat, true))
        );
        assert_eq!(
            verb(TwitchVerb::EmotesOnly),
            Some((TwitchVerb::EmotesOnly, false))
        );
        assert_eq!(verb(TwitchVerb::Shield), Some((TwitchVerb::Shield, false)));
        verb(TwitchVerb::ClearChat);
        does(TwitchDo::Ad { ad: 60 }).unwrap();
        does(TwitchDo::Title { title: "Hi".into() }).unwrap();
        let e = does(TwitchDo::Say { say: "spam".into() }).unwrap_err();
        assert_eq!(e.to_string(), "the message wasn't sent: held");
        let sent: Vec<String> = asked
            .lock()
            .unwrap()
            .iter()
            .filter(|l| !l.starts_with("GET"))
            .cloned()
            .collect();
        assert_eq!(
            sent,
            [
                "POST /helix/clips?broadcaster_id=42",
                r#"PATCH /helix/chat/settings?broadcaster_id=42&moderator_id=42 {"slow_mode":true}"#,
                r#"PATCH /helix/chat/settings?broadcaster_id=42&moderator_id=42 {"emote_mode":false}"#,
                r#"PUT /helix/moderation/shield_mode?broadcaster_id=42&moderator_id=42 {"is_active":false}"#,
                "DELETE /helix/moderation/chat?broadcaster_id=42&moderator_id=42",
                r#"POST /helix/channels/commercial {"broadcaster_id":"42","length":60}"#,
                r#"PATCH /helix/channels?broadcaster_id=42 {"title":"Hi"}"#,
                r#"POST /helix/chat/messages {"broadcaster_id":"42","sender_id":"42","message":"spam"}"#,
            ]
        );
        let on = t.modes("app").unwrap();
        assert!(on[&TwitchVerb::EmotesOnly] && on[&TwitchVerb::Shield]);
        assert!(!on[&TwitchVerb::SlowChat]);
    }

    #[test]
    fn a_login_that_ran_out_is_renewed_once() {
        let (at, asked) = server(|line, auth| {
            if line.starts_with("POST /oauth2/token") {
                return (200, json!({ "access_token": "two", "refresh_token": "x" }));
            }
            match auth {
                "Bearer two" if line.contains("/clips") => (202, json!({ "data": [] })),
                "Bearer two" => (401, json!({ "message": "Missing scope" })),
                _ => (401, json!({ "message": "Invalid OAuth token" })),
            }
        });
        let t = twitch(&at, Some(login("one")));
        t.perform("app", &TwitchDo::Verb(TwitchVerb::Clip)).unwrap();
        assert_eq!(asked.lock().unwrap().len(), 3);
        // Still turned down with a new one: it says why, and doesn't go on.
        let e = t.perform("app", &TwitchDo::Verb(TwitchVerb::ClearChat));
        assert_eq!(e.unwrap_err().to_string(), "Missing scope");
        assert!(
            t.perform("other", &TwitchDo::Verb(TwitchVerb::Clip))
                .is_err()
        );
    }
}
