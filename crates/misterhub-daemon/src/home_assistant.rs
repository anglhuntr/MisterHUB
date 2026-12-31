//! Home Assistant: calling its services (`light.toggle`, `scene.turn_on`, ...) through its REST
//! API, with a long-lived access token made on your Home Assistant profile page. The token is
//! kept in [`crate::secrets`], never in the config.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde_json::{Value as Json, json};

use crate::config::{HaCall, HaValue};
use crate::{http, log, secrets};

const TIMEOUT: Duration = Duration::from_secs(8);
const MAX: usize = 8 << 20;

/// `base` without a trailing slash, checked to be an http(s) address.
fn base(url: &str) -> anyhow::Result<&str> {
    let u = url.trim().trim_end_matches('/');
    if !(u.starts_with("http://") || u.starts_with("https://")) {
        bail!(
            "give Home Assistant's address with http:// or https://, e.g. http://homeassistant.local:8123"
        );
    }
    Ok(u)
}

fn token() -> anyhow::Result<String> {
    secrets::get(secrets::HOME_ASSISTANT)
        .context("no Home Assistant token yet: add one in Settings › Connections")
}

/// Ask Home Assistant `method path` with `body`, and return its answer as JSON.
fn ask(
    url: &str,
    token: &str,
    method: &str,
    path: &str,
    body: Option<&Json>,
) -> anyhow::Result<Json> {
    let full = format!("{}{path}", base(url)?);
    let auth = format!("Bearer {token}");
    let body = body.map(|b| b.to_string());
    let (status, answer) = http::request(
        method,
        &full,
        &[
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
        ],
        body.as_deref().map(str::as_bytes),
        TIMEOUT,
        MAX,
    )?;
    match status {
        200 | 201 => {}
        401 | 403 => return Err(TurnedDown(status).into()),
        404 => bail!("Home Assistant doesn't know {path} (404)"),
        _ => bail!("Home Assistant answered {status}"),
    }
    if answer.is_empty() {
        return Ok(Json::Null);
    }
    serde_json::from_slice(&answer).context("Home Assistant's answer isn't JSON")
}

/// The body of a service call: the entity and any extra data.
fn call_body(c: &HaCall) -> Json {
    let mut body = serde_json::Map::new();
    for (k, v) in &c.data {
        let v = match v {
            HaValue::Bool(b) => json!(b),
            HaValue::Int(i) => json!(i),
            HaValue::Text(t) => json!(t),
            HaValue::Ints(l) => json!(l),
        };
        body.insert(k.clone(), v);
    }
    // The entity the key names is the one that's meant, whatever the data says.
    if let Some(e) = &c.entity {
        body.insert("entity_id".into(), json!(e));
    }
    Json::Object(body)
}

/// Call `c` at `url` and wait for the answer.
fn send(url: &str, c: &HaCall) -> anyhow::Result<()> {
    let (domain, service) = c.service.split_once('.').context("service needs a dot")?;
    ask(
        url,
        &token()?,
        "POST",
        &format!("/api/services/{domain}/{service}"),
        Some(&call_body(c)),
    )?;
    Ok(())
}

/// A call waiting for the one before it, and when it was last asked for.
struct Waiting {
    call: HaCall,
    since: Instant,
}

/// The address, and the entity (or, without one, the service) a call is for.
type Target = (String, String);

/// Per target with a call under way, the calls after it.
static LINES: Mutex<BTreeMap<Target, VecDeque<Waiting>>> = Mutex::new(BTreeMap::new());

/// Carry out `c` in the background; a failure goes to the log. Calls for the same entity go one
/// at a time, in order, so a knob turned fast ends where it was turned to; others don't wait.
pub fn call(url: &str, c: &HaCall) {
    let target: Target = (
        url.to_owned(),
        c.entity.clone().unwrap_or_else(|| c.service.clone()),
    );
    let mut lines = LINES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(line) = lines.get_mut(&target) {
        line_up(line, c, Instant::now());
        return;
    }
    let (first, at) = (c.clone(), target.clone());
    let started = std::thread::Builder::new()
        .name("home-assistant call".into())
        .spawn(move || {
            let mut next = Some(first);
            while let Some(c) = next {
                match send(&at.0, &c) {
                    // What it changed shows at once.
                    Ok(()) => look_now(),
                    Err(e) => failed(&c.service, &format!("{e:#}")),
                }
                let mut lines = LINES.lock().unwrap_or_else(|e| e.into_inner());
                next = lines.get_mut(&at).and_then(|l| take(l, Instant::now()));
                if next.is_none() {
                    lines.remove(&at);
                }
            }
        });
    match started {
        Ok(_) => {
            lines.insert(target, VecDeque::new());
        }
        Err(e) => failed(&c.service, &e.to_string()),
    }
}

/// `what` (a service, or a light a fader sets) didn't work out.
fn failed(what: &str, why: &str) {
    log!("Home Assistant {what}: {why}");
    crate::trouble::tell(crate::trouble::HOME_ASSISTANT, format!("{what}: {why}"));
}

/// Add `c` to the calls waiting. A brightness step like the last one waiting is added to it, so
/// a fast turn is a few bigger steps rather than a long line of small ones.
fn line_up(line: &mut VecDeque<Waiting>, c: &HaCall, now: Instant) {
    if let Some(last) = line.back_mut()
        && let Some(sum) = add_steps(&last.call, c)
    {
        last.call = sum;
        last.since = now;
        return;
    }
    line.push_back(Waiting {
        call: c.clone(),
        since: now,
    });
}

/// The next call to make. One that waited longer than a call may take is left out: Home
/// Assistant was away, and acting on old presses when it's back would surprise.
fn take(line: &mut VecDeque<Waiting>, now: Instant) -> Option<HaCall> {
    while let Some(w) = line.pop_front() {
        if now.saturating_duration_since(w.since) <= TIMEOUT {
            return Some(w.call);
        }
        failed(&w.call.service, "left out, it waited too long");
    }
    None
}

/// `a` and `b` as one call, if they differ in nothing but how far they step the brightness, the
/// same way. (Up then down isn't one step: at full brightness it isn't the same.)
fn add_steps(a: &HaCall, b: &HaCall) -> Option<HaCall> {
    let (name, most) = [("brightness_step_pct", 100), ("brightness_step", 255)]
        .into_iter()
        .find(|(n, _)| a.data.contains_key(*n))?;
    let (Some(HaValue::Int(x)), Some(HaValue::Int(y))) = (a.data.get(name), b.data.get(name))
    else {
        return None;
    };
    if x.signum() != y.signum() {
        return None;
    }
    let sum = HaValue::Int(x.saturating_add(*y).clamp(-most, most));
    let (mut a, mut b) = (a.clone(), b.clone());
    a.data.insert(name.to_owned(), sum.clone());
    b.data.insert(name.to_owned(), sum);
    (a == b).then_some(a)
}

/// The service call that sets light `entity` to `level` percent: off at 0.
fn light_call(entity: &str, level: u8) -> HaCall {
    let mut data = std::collections::BTreeMap::new();
    if level > 0 {
        data.insert(
            "brightness_pct".to_owned(),
            HaValue::Int(i64::from(level.min(100))),
        );
    }
    HaCall {
        service: if level > 0 {
            "light.turn_on"
        } else {
            "light.turn_off"
        }
        .into(),
        entity: Some(entity.to_owned()),
        data,
    }
}

/// Set light `entity` to `level` percent (0 turns it off), on the Home Assistant at `url`, off
/// the caller's thread. Levels for a light that wait while one is sent give way to the newest.
pub fn set_light(url: &str, entity: &str, level: u8) {
    type Job = (String, String, u8);
    static TX: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Sender<Job>>> =
        std::sync::OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        let _ = std::thread::Builder::new()
            .name("home-assistant".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut todo = vec![first];
                    for n in rx.try_iter() {
                        todo.retain(|o| (&o.0, &o.1) != (&n.0, &n.1));
                        todo.push(n);
                    }
                    for (url, entity, level) in todo {
                        let c = light_call(&entity, level);
                        match send(&url, &c) {
                            Ok(()) => look_now(),
                            Err(e) => failed(&entity, &format!("{e:#}")),
                        }
                    }
                }
            });
        std::sync::Mutex::new(tx)
    });
    let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send((
        url.to_owned(),
        entity.to_owned(),
        level,
    ));
}

/// Check the address and `token` (or the saved one): Home Assistant's own words on success.
pub fn test(url: &str, token_now: Option<&str>) -> anyhow::Result<String> {
    let token = match token_now.filter(|t| !t.trim().is_empty()) {
        Some(t) => t.trim().to_owned(),
        None => token()?,
    };
    let answer = ask(url, &token, "GET", "/api/", None)?;
    Ok(answer["message"].as_str().unwrap_or("Connected").to_owned())
}

/// How an entity is, as Home Assistant last said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Now {
    /// Its state as Home Assistant writes it: `on`, `21.5`, `playing`.
    pub state: String,
    pub name: String,
    /// The state for people: `On`, `21.5°`, `40%`.
    pub value: String,
    /// For a percentage: how much.
    pub level: Option<u8>,
}

impl Now {
    fn of(entity: &str, s: &Json) -> Option<Now> {
        let state = s["state"].as_str()?.trim().to_owned();
        let extra = &s["attributes"];
        let name = extra["friendly_name"].as_str().unwrap_or(entity).to_owned();
        // A light that's on says how bright it is.
        let bright = extra["brightness"]
            .as_f64()
            .filter(|_| state == "on" && entity.starts_with("light."))
            .map(|b| (b.clamp(0.0, 255.0) / 2.55).round() as u8);
        if let Some(b) = bright {
            return Some(Now {
                value: format!("{b}%"),
                level: Some(b),
                state,
                name,
            });
        }
        let unit = extra["unit_of_measurement"].as_str().unwrap_or("").trim();
        let number = state.parse::<f64>().ok().filter(|n| n.is_finite());
        let (value, level) = match number {
            Some(n) => {
                // No more digits than say something.
                let n = if n.abs() >= 100.0 {
                    format!("{n:.0}")
                } else {
                    let short = format!("{n:.1}");
                    short.strip_suffix(".0").map(str::to_owned).unwrap_or(short)
                };
                match unit {
                    "%" => {
                        let level = state.parse::<f64>().unwrap_or(0.0).clamp(0.0, 100.0);
                        (format!("{n}%"), Some(level.round() as u8))
                    }
                    "\u{b0}C" | "\u{b0}F" => (format!("{n}\u{b0}"), None),
                    "" => (n, None),
                    _ => (format!("{n} {unit}"), None),
                }
            }
            None => (words(&state), None),
        };
        Some(Now {
            state,
            name,
            value,
            level,
        })
    }

    /// Whether it isn't known: its device is away, say.
    pub fn is_unknown(&self) -> bool {
        matches!(self.state.as_str(), "unavailable" | "unknown" | "")
    }

    /// Whether it's on, or what comes to the same for what it is: a door that's open, a lock
    /// that isn't locked, a player that plays, someone who is home.
    pub fn is_on(&self) -> bool {
        [
            "on",
            "open",
            "opening",
            "unlocked",
            "playing",
            "home",
            "active",
            "cleaning",
            "heat",
            "cool",
            "heat_cool",
            "auto",
            "dry",
            "fan_only",
        ]
        .contains(&self.state.as_str())
    }
}

/// `not_home` as a word: `Not home`.
fn words(state: &str) -> String {
    let s = state.replace('_', " ");
    let mut c = s.chars();
    c.next()
        .map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// Whether `entity` is written as Home Assistant writes one: `light.desk`.
pub fn is_entity(entity: &str) -> bool {
    let part = |s: &str| {
        let ok = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        !s.is_empty() && s.chars().all(ok)
    };
    entity
        .split_once('.')
        .is_some_and(|(domain, name)| part(domain) && part(name))
}

/// Home Assistant doesn't take the token.
#[derive(Debug)]
struct TurnedDown(u32);

impl std::fmt::Display for TurnedDown {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "Home Assistant turned the token down ({}); make a new one",
            self.0
        )
    }
}

impl std::error::Error for TurnedDown {}

/// How often the entities on show are asked after, and how long to wait once that failed.
const EVERY: Duration = Duration::from_secs(2);
const AGAIN: Duration = Duration::from_secs(15);
/// How long to wait once it turned the token down: it could be something in between that did.
const REFUSED: Duration = Duration::from_secs(30 * 60);

/// The entities the hub has something to show of, and how they are.
struct Watched {
    url: Option<String>,
    entities: BTreeSet<String>,
    now: BTreeMap<String, Now>,
    /// Look again at once: other entities are wanted, or something was changed.
    soon: bool,
    running: bool,
}

static WATCHED: Mutex<Watched> = Mutex::new(Watched {
    url: None,
    entities: BTreeSet::new(),
    now: BTreeMap::new(),
    soon: false,
    running: false,
});
static CHANGED: Condvar = Condvar::new();

fn watched() -> MutexGuard<'static, Watched> {
    WATCHED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Keep an eye on `entities` at `url`, and on no others. Returns at once.
pub fn watch(url: Option<&str>, entities: BTreeSet<String>) {
    let mut w = watched();
    if w.url.as_deref() == url && w.entities == entities {
        return;
    }
    if w.url.as_deref() != url {
        w.now.clear();
    }
    w.now.retain(|e, _| entities.contains(e));
    w.url = url.map(str::to_owned);
    w.entities = entities;
    w.soon = true;
    // Tests ask nothing of the Home Assistant of whoever runs them.
    if !cfg!(test) && !w.running && w.url.is_some() && !w.entities.is_empty() {
        w.running = std::thread::Builder::new()
            .name("home-assistant watch".into())
            .spawn(look_after)
            .is_ok();
    }
    drop(w);
    CHANGED.notify_all();
}

/// Ask after the entities on show now, not at the next round.
fn look_now() {
    watched().soon = true;
    CHANGED.notify_all();
}

/// How `entity` is, when it's watched and Home Assistant has said.
pub fn now(entity: &str) -> Option<Now> {
    watched().now.get(entity).cloned()
}

/// Whether `entity` is on: see [`Now::is_on`]. With `is`, whether that's its state.
pub fn holds(entity: &str, is: Option<&str>) -> bool {
    now(entity).is_some_and(|n| match is {
        Some(want) => n.state.eq_ignore_ascii_case(want.trim()),
        None => n.is_on(),
    })
}

fn look_after() {
    let mut told = false;
    // The address and token that were turned down: Home Assistant warns of each try, and may
    // shut out who goes on.
    let mut refused: Option<(String, String, Instant)> = None;
    let mut wait = Duration::ZERO;
    loop {
        let (url, entities) = {
            let mut w = watched();
            let from = Instant::now();
            loop {
                let idle = w.url.is_none() || w.entities.is_empty();
                if !idle && (w.soon || from.elapsed() >= wait) {
                    break;
                }
                let left = wait.saturating_sub(from.elapsed());
                w = if idle {
                    CHANGED.wait(w).unwrap_or_else(|e| e.into_inner())
                } else {
                    (CHANGED.wait_timeout(w, left))
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                };
            }
            w.soon = false;
            (w.url.clone().unwrap_or_default(), w.entities.clone())
        };
        if let Some((at, with, since)) = &refused {
            let same = *at == url && token().is_ok_and(|t| t == *with);
            if same && since.elapsed() < REFUSED {
                wait = AGAIN;
                continue;
            }
            refused = None;
        }
        wait = match look(&url, &entities) {
            Ok(()) => {
                told = false;
                EVERY
            }
            Err(e) => {
                if !told {
                    told = true;
                    log!("reading from Home Assistant: {e:#}");
                }
                if e.is::<TurnedDown>() {
                    refused = token().ok().map(|t| (url.clone(), t, Instant::now()));
                }
                watched().now.clear();
                AGAIN
            }
        };
    }
}

/// Ask after each of `entities` and keep what it says. One that Home Assistant doesn't know is
/// left out; anything else that goes wrong ends the round.
fn look(url: &str, entities: &BTreeSet<String>) -> anyhow::Result<()> {
    let token = token()?;
    for e in entities {
        let path = format!("/api/states/{e}");
        let got = match ask(url, &token, "GET", &path, None) {
            Ok(s) => Now::of(e, &s),
            Err(why) if why.to_string().contains("(404)") => None,
            Err(why) => return Err(why),
        };
        let mut w = watched();
        // Someone else's by now, or not wanted any more.
        if w.url.as_deref() != Some(url) || !w.entities.contains(e) {
            continue;
        }
        match got {
            Some(n) => w.now.insert(e.clone(), n),
            None => w.now.remove(e),
        };
    }
    Ok(())
}

/// Every entity's id and how it is, for Settings to offer.
pub fn entities(url: &str) -> anyhow::Result<Vec<(String, Now)>> {
    let states = ask(url, &token()?, "GET", "/api/states", None)?;
    let mut out: Vec<(String, Now)> = states
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let id = s["entity_id"].as_str()?.to_owned();
            let now = Now::of(&id, s)?;
            Some((id, now))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_is_put_the_way_people_say_it() {
        let now = |id: &str, state: &str, extra: Json| {
            Now::of(id, &json!({ "state": state, "attributes": extra })).unwrap()
        };
        let value = |id: &str, state: &str, extra: Json| now(id, state, extra).value;
        assert_eq!(value("light.a", "on", json!({ "brightness": 102 })), "40%");
        assert_eq!(value("light.a", "on", json!({})), "On");
        assert_eq!(
            value("light.a", "off", json!({ "brightness": null })),
            "Off"
        );
        let unit = |u: &str| json!({ "unit_of_measurement": u, "friendly_name": "Hall" });
        assert_eq!(value("sensor.t", "21.46", unit("\u{b0}C")), "21.5\u{b0}");
        assert_eq!(value("sensor.t", "21.0", unit("\u{b0}C")), "21\u{b0}");
        assert_eq!(value("sensor.p", "1234.56", unit("W")), "1235 W");
        assert_eq!(value("person.a", "not_home", json!({})), "Not home");
        let hum = now("sensor.h", "55.2", unit("%"));
        assert_eq!((hum.level, hum.name.as_str()), (Some(55), "Hall"));
        assert!(now("switch.a", "on", json!({})).is_on());
        assert!(now("cover.a", "open", json!({})).is_on());
        assert!(!now("lock.a", "locked", json!({})).is_on());
        assert!(now("sensor.a", "unavailable", json!({})).is_unknown());
        assert!(is_entity("light.desk_2"));
        for bad in [
            "desk",
            "light.",
            "light.a/../b",
            "light.a?x",
            "Light.a",
            "a.b.c",
        ] {
            assert!(!is_entity(bad), "{bad}");
        }
    }

    #[test]
    fn a_fader_dims_a_light_and_turns_it_off_at_the_bottom() {
        assert_eq!(
            call_body(&light_call("light.desk", 40)),
            json!({ "entity_id": "light.desk", "brightness_pct": 40 })
        );
        assert_eq!(light_call("light.desk", 40).service, "light.turn_on");
        assert_eq!(
            call_body(&light_call("light.desk", 0)),
            json!({ "entity_id": "light.desk" })
        );
        assert_eq!(light_call("light.desk", 0).service, "light.turn_off");
    }

    fn step(service: &str, data: &str) -> HaCall {
        toml::from_str(&format!(
            "service = '{service}'\nentity = 'light.desk'\ndata = {data}"
        ))
        .unwrap()
    }

    #[test]
    fn a_fast_turn_adds_up_and_keeps_its_order() {
        let now = Instant::now();
        let up = step("light.turn_on", "{ brightness_step_pct = 10 }");
        let down = step("light.turn_on", "{ brightness_step_pct = -5 }");
        let toggle = step("light.toggle", "{}");
        let mut line = VecDeque::new();
        for c in [&up, &up, &up, &down, &down, &toggle, &toggle, &up] {
            line_up(&mut line, c, now);
        }
        let got: Vec<HaCall> = std::iter::from_fn(|| take(&mut line, now)).collect();
        assert_eq!(
            got,
            [
                step("light.turn_on", "{ brightness_step_pct = 30 }"),
                step("light.turn_on", "{ brightness_step_pct = -10 }"),
                toggle.clone(),
                toggle,
                up.clone(),
            ]
        );
        // No further than all the way, and only when nothing else differs.
        for _ in 0..20 {
            line_up(&mut line, &up, now);
        }
        assert_eq!(line.len(), 1);
        assert_eq!(
            line[0].call,
            step("light.turn_on", "{ brightness_step_pct = 100 }")
        );
        let slow = step(
            "light.turn_on",
            "{ brightness_step_pct = 10, transition = 2 }",
        );
        assert_eq!(add_steps(&up, &slow), None);
    }

    #[test]
    fn old_presses_arent_acted_on() {
        let now = Instant::now();
        let toggle = step("light.toggle", "{}");
        let mut line = VecDeque::new();
        line_up(&mut line, &toggle, now);
        assert_eq!(take(&mut line, now + TIMEOUT * 2), None);
        assert!(line.is_empty());
    }

    #[test]
    fn service_calls_carry_the_entity_and_data() {
        let c: HaCall = toml::from_str(
            "service = 'light.turn_on'\nentity = 'light.desk'\ndata = { brightness_pct = 40, rgb_color = [255, 0, 0], transition = 'x', flash = true }",
        )
        .unwrap();
        assert_eq!(
            call_body(&c),
            json!({ "entity_id": "light.desk", "brightness_pct": 40, "rgb_color": [255, 0, 0], "transition": "x", "flash": true })
        );
        assert!(base("homeassistant.local").is_err());
        assert_eq!(base(" http://ha:8123/ ").unwrap(), "http://ha:8123");
    }
}
