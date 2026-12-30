//! Home Assistant: calling its services (`light.toggle`, `scene.turn_on`, ...) through its REST
//! API, with a long-lived access token made on your Home Assistant profile page. The token is
//! kept in [`crate::secrets`], never in the config.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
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
        401 | 403 => bail!("Home Assistant turned the token down ({status}); make a new one"),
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
                if let Err(e) = send(&at.0, &c) {
                    failed(&c.service, &format!("{e:#}"));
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
                        if let Err(e) = send(&url, &c) {
                            failed(&entity, &format!("{e:#}"));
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

/// Every entity, as `(id, friendly name)`, for Settings to offer.
pub fn entities(url: &str) -> anyhow::Result<Vec<(String, String)>> {
    let states = ask(url, &token()?, "GET", "/api/states", None)?;
    let mut out: Vec<(String, String)> = states
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let id = s["entity_id"].as_str()?.to_owned();
            let name = s["attributes"]["friendly_name"]
                .as_str()
                .unwrap_or(&id)
                .to_owned();
            Some((id, name))
        })
        .collect();
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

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
