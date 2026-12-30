//! The weather now, from Open-Meteo (open-meteo.com), which needs no account or key. Only the
//! place set in the config is sent: first to its place search, to find where it is, then with
//! that position for the weather. It's asked at most every ten minutes, and only while
//! something shows the weather.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value as Json;

use crate::{http, log};

/// How often the weather is asked for (Open-Meteo updates every 15 minutes).
const EVERY: Duration = Duration::from_secs(600);
/// After a failure, try again this much sooner.
const RETRY: Duration = Duration::from_secs(120);
/// The weather is shown for this long when no newer comes: after that it's anyone's guess.
const STALE: Duration = Duration::from_secs(2 * 3600);
/// Stop asking when nothing has wanted the weather for this long.
const IDLE: Duration = Duration::from_secs(180);

#[derive(Debug, Clone, PartialEq)]
pub struct Now {
    /// In °C, or °F when asked for.
    pub temp: f32,
    /// WMO weather code.
    pub code: u8,
    /// Whether the sun is down there.
    pub night: bool,
}

impl Now {
    /// A word or two for the sky, from the WMO code.
    pub fn sky(&self) -> &'static str {
        sky(self.code)
    }
}

#[derive(Default)]
struct State {
    /// The place and unit wanted, and when they last were.
    want: Option<(String, bool, Instant)>,
    /// What was fetched, for which place and unit, and when.
    got: Option<(String, bool, Now, Instant)>,
    /// A position found for a place name.
    found: Option<(String, (f64, f64))>,
    running: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The weather at `place` (a name such as "Berlin", or "52.52,13.41"), in °F if `fahrenheit`.
/// `None` until it has been fetched; the first call starts the fetching.
pub fn now(place: &str, fahrenheit: bool) -> Option<Now> {
    let mut guard = STATE.lock().ok()?;
    let s = guard.get_or_insert_with(State::default);
    s.want = Some((place.to_owned(), fahrenheit, Instant::now()));
    if !s.running {
        s.running = true;
        let _ = std::thread::Builder::new()
            .name("weather".into())
            .spawn(run);
    }
    s.got
        .as_ref()
        .filter(|(p, f, _, at)| p == place && *f == fahrenheit && at.elapsed() < STALE)
        .map(|(_, _, n, _)| n.clone())
}

fn run() {
    let mut next = Instant::now();
    let mut last_want: Option<(String, bool)> = None;
    // What went wrong last, as the log has it.
    let mut said: Option<String> = None;
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let Some((place, fahrenheit, at)) = STATE
            .lock()
            .ok()
            .and_then(|s| s.as_ref().and_then(|s| s.want.clone()))
        else {
            continue;
        };
        if at.elapsed() > IDLE {
            if let Ok(mut g) = STATE.lock()
                && let Some(s) = g.as_mut()
            {
                s.running = false;
            }
            return;
        }
        let changed = last_want.as_ref() != Some(&(place.clone(), fahrenheit));
        if !changed && Instant::now() < next {
            continue;
        }
        last_want = Some((place.clone(), fahrenheit));
        match fetch(&place, fahrenheit) {
            Ok(now) => {
                if let Ok(mut g) = STATE.lock()
                    && let Some(s) = g.as_mut()
                {
                    s.got = Some((place, fahrenheit, now, Instant::now()));
                }
                said = None;
                next = Instant::now() + EVERY;
            }
            Err(e) => {
                // Offline for a night, it's the same every two minutes.
                let why = format!("{e:#}");
                if said.as_ref() != Some(&why) {
                    log!("weather: {why}");
                    said = Some(why);
                }
                next = Instant::now() + RETRY;
            }
        }
    }
}

fn fetch(place: &str, fahrenheit: bool) -> anyhow::Result<Now> {
    let (lat, lon) = position(place)?;
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat:.3}&longitude={lon:.3}\
         &current=temperature_2m,weather_code,is_day{}",
        if fahrenheit {
            "&temperature_unit=fahrenheit"
        } else {
            ""
        }
    );
    let body: Json = serde_json::from_str(&http::get(&url, Duration::from_secs(15))?)?;
    let current = &body["current"];
    Ok(Now {
        temp: current["temperature_2m"]
            .as_f64()
            .ok_or_else(|| anyhow::anyhow!("no temperature in the answer"))? as f32,
        code: current["weather_code"].as_u64().unwrap_or(0).min(255) as u8,
        night: current["is_day"].as_u64() == Some(0),
    })
}

/// Where `place` is: "lat,lon" as written, or the first match of Open-Meteo's place search.
fn position(place: &str) -> anyhow::Result<(f64, f64)> {
    if let Some(p) = coordinates(place) {
        return Ok(p);
    }
    if let Some((p, at)) = STATE
        .lock()
        .ok()
        .and_then(|s| s.as_ref().and_then(|s| s.found.clone()))
        && p == place
    {
        return Ok(at);
    }
    let url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={}&count=1&format=json",
        encode(place.trim())
    );
    let body: Json = serde_json::from_str(&http::get(&url, Duration::from_secs(15))?)?;
    let hit = &body["results"][0];
    let at = match (hit["latitude"].as_f64(), hit["longitude"].as_f64()) {
        (Some(a), Some(b)) => (a, b),
        _ => anyhow::bail!("no place called {place:?} was found"),
    };
    if let Ok(mut g) = STATE.lock()
        && let Some(s) = g.as_mut()
    {
        s.found = Some((place.to_owned(), at));
    }
    Ok(at)
}

/// `"52.52, 13.41"` → (52.52, 13.41).
fn coordinates(s: &str) -> Option<(f64, f64)> {
    let (a, b) = s.split_once(',')?;
    let (a, b): (f64, f64) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    ((-90.0..=90.0).contains(&a) && (-180.0..=180.0).contains(&b)).then_some((a, b))
}

/// Percent-encode for a URL query.
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn sky(code: u8) -> &'static str {
    match code {
        0 => "Clear",
        1 => "Mostly clear",
        2 => "Partly cloudy",
        3 => "Cloudy",
        45 | 48 => "Fog",
        51..=57 => "Drizzle",
        61..=67 => "Rain",
        71..=77 => "Snow",
        80..=82 => "Showers",
        85 | 86 => "Snow showers",
        95..=99 => "Storm",
        _ => "Weather",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_and_skies() {
        assert_eq!(coordinates("52.52, 13.41"), Some((52.52, 13.41)));
        assert_eq!(coordinates("Berlin"), None);
        assert_eq!(coordinates("100,0"), None);
        assert_eq!(encode("São Paulo"), "S%C3%A3o%20Paulo");
        assert_eq!(sky(63), "Rain");
        assert_eq!(sky(0), "Clear");
    }
}
