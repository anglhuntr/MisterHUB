//! Home Assistant: calling its services (`light.toggle`, `scene.turn_on`, ...) through its REST
//! API, with a long-lived access token made on your Home Assistant profile page. The token is
//! kept in [`crate::secrets`], never in the config.

use std::time::Duration;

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
    if let Some(e) = &c.entity {
        body.insert("entity_id".into(), json!(e));
    }
    for (k, v) in &c.data {
        let v = match v {
            HaValue::Bool(b) => json!(b),
            HaValue::Int(i) => json!(i),
            HaValue::Text(t) => json!(t),
            HaValue::Ints(l) => json!(l),
        };
        body.insert(k.clone(), v);
    }
    Json::Object(body)
}

/// Call `c` on the Home Assistant at `url`, off the caller's thread.
pub fn call(url: &str, c: &HaCall) {
    let (url, c) = (url.to_owned(), c.clone());
    std::thread::spawn(move || {
        let run = || -> anyhow::Result<()> {
            let (domain, service) = c.service.split_once('.').context("service needs a dot")?;
            ask(
                &url,
                &token()?,
                "POST",
                &format!("/api/services/{domain}/{service}"),
                Some(&call_body(&c)),
            )?;
            Ok(())
        };
        if let Err(e) = run() {
            log!("Home Assistant {}: {e:#}", c.service);
        }
    });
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
