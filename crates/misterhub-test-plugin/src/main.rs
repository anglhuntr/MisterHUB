//! A small Stream Deck plugin for trying MisterHUB's plugin support, written from Elgato's
//! public description of the plugin protocol. It runs in Elgato's Stream Deck app too.
//!
//! - **Counter** (keys): counts presses by a step set in its settings page, draws its own
//!   picture in a colour from there, and shows a tick every tenth press. Its settings page can
//!   reset it, and shows the presses of all counters together (kept in the global settings).
//! - **Toggle** (keys): two states that swap on each press, done by the host.
//! - **Level** (dials and knobs): turning moves a level from 0 to 100 shown on the dial's
//!   screen; pressing puts it back to 50.
//!
//! The host starts it as `misterhub-test-plugin -port P -pluginUUID U -registerEvent E -info I`.

#![windows_subsystem = "windows"]

use std::collections::HashMap;
use std::net::TcpStream;

use serde_json::{Value as Json, json};
use tungstenite::{Message, WebSocket};

const COUNTER: &str = "io.misterhub.test.counter";
const LEVEL: &str = "io.misterhub.test.level";

fn main() {
    if let Err(e) = run() {
        eprintln!("misterhub-test-plugin: {e}");
        std::process::exit(1);
    }
}

fn arg(args: &[String], name: &str) -> Result<String, String> {
    args.iter()
        .position(|a| a.eq_ignore_ascii_case(name))
        .and_then(|i| args.get(i + 1))
        .cloned()
        .ok_or_else(|| format!("missing {name}"))
}

/// What one action on one control remembers.
#[derive(Default)]
struct Place {
    action: String,
    settings: Json,
    /// For a level: where it is now.
    level: i64,
}

struct Plugin {
    ws: WebSocket<TcpStream>,
    places: HashMap<String, Place>,
    /// Presses of every counter, kept in the plugin's global settings.
    total: u64,
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let port = arg(&args, "-port")?;
    let uuid = arg(&args, "-pluginUUID")?;
    let register = arg(&args, "-registerEvent")?;
    let stream = TcpStream::connect(("127.0.0.1", port.parse::<u16>().map_err(|e| e.to_string())?))
        .map_err(|e| e.to_string())?;
    let (ws, _) =
        tungstenite::client(format!("ws://127.0.0.1:{port}"), stream).map_err(|e| e.to_string())?;
    let mut p = Plugin {
        ws,
        places: HashMap::new(),
        total: 0,
    };
    p.send(json!({ "event": register, "uuid": uuid }));
    p.send(json!({ "event": "getGlobalSettings", "context": uuid }));
    p.send(json!({ "event": "logMessage", "payload": { "message": "test plugin started" } }));
    loop {
        let msg = match p.ws.read() {
            Ok(Message::Text(t)) => t,
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => continue,
            Err(e) => return Err(e.to_string()),
        };
        let Ok(m) = serde_json::from_str::<Json>(msg.as_str()) else {
            continue;
        };
        p.handle(&uuid, &m);
    }
}

impl Plugin {
    fn send(&mut self, j: Json) {
        let _ = self.ws.send(Message::text(j.to_string()));
    }

    fn handle(&mut self, plugin: &str, m: &Json) {
        let event = m["event"].as_str().unwrap_or("");
        let ctx = m["context"].as_str().unwrap_or("").to_owned();
        let action = m["action"].as_str().unwrap_or("").to_owned();
        let settings = &m["payload"]["settings"];
        match event {
            "didReceiveGlobalSettings" => {
                self.total = settings["total"].as_u64().unwrap_or(0);
            }
            "willAppear" | "didReceiveSettings" => {
                let place = self.places.entry(ctx.clone()).or_default();
                place.action = action.clone();
                place.settings = settings.clone();
                if action == LEVEL {
                    if event == "willAppear" {
                        place.level = settings["level"].as_i64().unwrap_or(50);
                    }
                    self.show_level(&ctx);
                } else if action == COUNTER {
                    self.show_count(&ctx);
                }
            }
            "willDisappear" => {
                self.places.remove(&ctx);
            }
            "keyDown" if action == COUNTER => {
                let place = self.places.entry(ctx.clone()).or_default();
                place.action = action.clone();
                place.settings = settings.clone();
                let step = step(&place.settings);
                let count = place.settings["count"].as_i64().unwrap_or(0) + step;
                place.settings["count"] = json!(count);
                let saved = place.settings.clone();
                self.send(json!({ "event": "setSettings", "context": ctx, "payload": saved }));
                self.total += 1;
                self.send(json!({ "event": "setGlobalSettings", "context": plugin, "payload": { "total": self.total } }));
                self.show_count(&ctx);
                if count != 0 && count % 10 == 0 {
                    self.send(json!({ "event": "showOk", "context": ctx }));
                }
            }
            "dialRotate" if action == LEVEL => {
                let ticks = m["payload"]["ticks"].as_i64().unwrap_or(0);
                if let Some(place) = self.places.get_mut(&ctx) {
                    place.level = (place.level + ticks * step(&place.settings)).clamp(0, 100);
                    place.settings["level"] = json!(place.level);
                    let saved = place.settings.clone();
                    self.send(json!({ "event": "setSettings", "context": ctx, "payload": saved }));
                    self.show_level(&ctx);
                }
            }
            "dialDown" if action == LEVEL => {
                if let Some(place) = self.places.get_mut(&ctx) {
                    place.level = 50;
                    place.settings["level"] = json!(50);
                    let saved = place.settings.clone();
                    self.send(json!({ "event": "setSettings", "context": ctx, "payload": saved }));
                    self.show_level(&ctx);
                    self.send(json!({ "event": "showOk", "context": ctx }));
                }
            }
            "propertyInspectorDidAppear" => {
                self.send(
                    json!({ "event": "sendToPropertyInspector", "context": ctx, "action": action,
                    "payload": { "total": self.total } }),
                );
            }
            "sendToPlugin" if m["payload"]["reset"].as_bool() == Some(true) => {
                if let Some(place) = self.places.get_mut(&ctx) {
                    place.settings["count"] = json!(0);
                    place.settings["level"] = json!(50);
                    place.level = 50;
                    let saved = place.settings.clone();
                    self.send(json!({ "event": "setSettings", "context": ctx, "payload": saved }));
                    // A settings page sees what changed only when told.
                    self.send(json!({ "event": "sendToPropertyInspector", "context": ctx, "action": action,
                        "payload": { "total": self.total, "settings": saved } }));
                    if action == LEVEL {
                        self.show_level(&ctx);
                    } else {
                        self.show_count(&ctx);
                    }
                }
            }
            _ => {}
        }
    }

    fn show_count(&mut self, ctx: &str) {
        let Some(place) = self.places.get(ctx) else {
            return;
        };
        let count = place.settings["count"].as_i64().unwrap_or(0);
        let color = color(&place.settings, "#5E5CE6");
        let svg = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='144' height='144'>\
             <rect width='144' height='144' fill='{color}'/>\
             <circle cx='72' cy='58' r='34' fill='none' stroke='white' stroke-width='8' stroke-opacity='0.85'/>\
             <path d='M72 24 a34 34 0 0 1 {x:.1} {y:.1}' fill='none' stroke='white' stroke-width='8'/>\
             </svg>",
            x = 34.0 * angle(count).sin(),
            y = 34.0 - 34.0 * angle(count).cos(),
        );
        let image = format!(
            "data:image/svg+xml;charset=utf8,{}",
            svg.replace('#', "%23")
        );
        self.send(json!({ "event": "setImage", "context": ctx, "payload": { "image": image, "target": 0 } }));
        self.send(json!({ "event": "setTitle", "context": ctx, "payload": { "title": count.to_string(), "target": 0 } }));
    }

    fn show_level(&mut self, ctx: &str) {
        let Some(place) = self.places.get(ctx) else {
            return;
        };
        let level = place.level;
        let color = color(&place.settings, "#00C7BE");
        self.send(json!({ "event": "setFeedback", "context": ctx, "payload": {
            "title": "Level",
            "value": format!("{level}%"),
            "indicator": { "value": level, "bar_fill_c": color },
        } }));
    }
}

/// How far a counter or level moves per press or notch, from the settings page (1 to 10).
fn step(settings: &Json) -> i64 {
    settings["step"]
        .as_i64()
        .or_else(|| {
            settings["step"]
                .as_str()
                .and_then(|s| s.trim().parse().ok())
        })
        .unwrap_or(1)
        .clamp(1, 10)
}

fn color(settings: &Json, default: &str) -> String {
    settings["color"]
        .as_str()
        .filter(|c| {
            c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|c| c.is_ascii_hexdigit())
        })
        .unwrap_or(default)
        .to_owned()
}

/// The ring on a counter's picture goes round once every ten.
fn angle(count: i64) -> f64 {
    let tenth = count.rem_euclid(10) as f64;
    // A full circle would draw nothing; stop just short of it.
    (tenth.max(0.01) / 10.0 * std::f64::consts::TAU).min(std::f64::consts::TAU - 0.01)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_settings() {
        assert_eq!(step(&json!({})), 1);
        assert_eq!(step(&json!({ "step": "3" })), 3);
        assert_eq!(step(&json!({ "step": 50 })), 10);
        assert_eq!(color(&json!({ "color": "#12AB3f" }), "#000000"), "#12AB3f");
        assert_eq!(color(&json!({ "color": "red" }), "#000000"), "#000000");
    }
}
