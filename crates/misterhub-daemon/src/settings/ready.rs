//! Ready-made profiles that Settings offers when adding a profile. Each is a config file with
//! one profile in it, built into MisterHUB and checked by the tests below like any config.

use serde_json::{Value as Json, json};

use super::doc;

/// The ready-made profile the others are built on; Settings adds it with them, and gallery
/// profiles can be built on it too.
pub const BASE: &str = include_str!("ready/base.toml");

struct Ready {
    id: &'static str,
    title: &'static str,
    about: &'static str,
    toml: &'static str,
}

const READY: &[Ready] = &[
    Ready {
        id: "media",
        title: "Media",
        about: "Play, pause and skip in any player, see what's playing, seek, mute and change the speakers. The dial shows the cover and turns the volume. Follows Spotify.",
        toml: include_str!("ready/media.toml"),
    },
    Ready {
        id: "calls",
        title: "Video calls",
        about: "A mute key that turns red while the mic is off, the mic's level on the dial, a key that lights up while a camera is on, and Teams' and Zoom's own shortcuts. Follows Teams and Zoom.",
        toml: include_str!("ready/calls.toml"),
    },
    Ready {
        id: "gaming",
        title: "Gaming",
        about: "Game Bar recording and screenshots, a mic mute, CPU and GPU temperatures and load, a timer, and the game's and Discord's volume on the knobs.",
        toml: include_str!("ready/gaming.toml"),
    },
    Ready {
        id: "desktop",
        title: "Desktop and editing",
        about: "Copy, paste, undo and redo, save and find, snipping, files, the desktop and lock. The knobs scroll, undo and change tabs; the dial zooms.",
        toml: include_str!("ready/desktop.toml"),
    },
    Ready {
        id: "base",
        title: "Base",
        about: "The bottom row of keys (mic, volume, what's playing, the clock, speakers), the dial and knobs for volume, and the wheels. Music, Photoshop and Factorio are built on it: change it once and they all follow.",
        toml: include_str!("ready/base.toml"),
    },
    Ready {
        id: "music",
        title: "Music",
        about: "Play, skip and seek in Spotify and Apple Music, with Spotify's Like, search, shuffle and repeat. The dial shows the cover. Built on Base; follows Spotify and Apple Music.",
        toml: include_str!("ready/music.toml"),
    },
    Ready {
        id: "photoshop",
        title: "Photoshop",
        about: "Tools, transform, deselect and colours on the keys; brush size, hardness and undo on the knobs; zoom on the dial. Built on Base; follows Photoshop.",
        toml: include_str!("ready/photoshop.toml"),
    },
    Ready {
        id: "factorio",
        title: "Factorio",
        about: "Map, research, production, logistics, blueprints, trains and more, one key each; rotate on a knob and zoom on the dial. Built on Base; follows Factorio.",
        toml: include_str!("ready/factorio.toml"),
    },
    Ready {
        id: "windows",
        title: "Windows",
        about: "Turns on by itself in File Explorer and on the desktop: new folder, rename, copy, paste, delete and back on the keys, with Windows' own tools (snip, clipboard, emoji, Task Manager) on page 2. Built on Base.",
        toml: include_str!("ready/windows.toml"),
    },
];

/// The ready-made profiles, as Settings edits profiles.
pub fn list() -> anyhow::Result<Json> {
    READY
        .iter()
        .map(|r| {
            let profile = doc::to_json(r.toml)?["profiles"][0].clone();
            Ok(json!({ "id": r.id, "title": r.title, "about": r.about, "profile": profile }))
        })
        .collect::<anyhow::Result<Vec<_>>>()
        .map(Json::Array)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    /// Run with MISTERHUB_READY_JSON=<file> to write the list as Settings gets it, for trying
    /// Settings in a browser.
    #[test]
    fn each_is_a_good_config_with_one_profile() {
        for r in READY {
            let one: toml::Table = toml::from_str(r.toml).unwrap();
            let built_on_base = one["profiles"][0].get("base").is_some();
            let text = if built_on_base {
                format!("{BASE}\n{}", r.toml)
            } else {
                r.toml.to_owned()
            };
            let cfg = Config::parse(&text).unwrap_or_else(|e| panic!("{}: {e:#}", r.id));
            assert_eq!(cfg.profiles.len(), 1 + built_on_base as usize, "{}", r.id);
            if built_on_base {
                assert_eq!(
                    one["profiles"][0]["base"].as_str(),
                    Some("Base"),
                    "{}",
                    r.id
                );
            }
            let p = cfg.profiles.last().unwrap();
            for (n, keys) in p.key_lists() {
                if built_on_base {
                    // Built on Base, every key on every page shows something.
                    assert_eq!(keys.len(), 15, "{} page {}", r.id, n + 1);
                }
                // Each page of several has a key that turns it.
                if p.page_count() > 1 {
                    assert!(
                        keys.iter()
                            .any(|k| matches!(k.action, Some(crate::config::Action::Page(_)))),
                        "{} page {} has no page key",
                        r.id,
                        n + 1
                    );
                }
            }
        }
        let list = list().unwrap();
        assert_eq!(list.as_array().unwrap().len(), READY.len());
        for r in list.as_array().unwrap() {
            let p = &r["profile"];
            assert!(p["name"].is_string());
            let keys = p["keys"].as_array().or(p["pages"][0]["keys"].as_array());
            assert!(keys.unwrap().len() >= 5, "{}", p["name"]);
        }
        if let Some(f) = std::env::var_os("MISTERHUB_READY_JSON") {
            std::fs::write(f, list.to_string()).unwrap();
        }
    }

    /// The key names Settings' page accepts (NAMED_KEYS in app.js), besides single characters,
    /// f1..f24 and num0..num9.
    fn page_key_names() -> Vec<String> {
        let js = include_str!("ui/app.js");
        let start = js.find("const NAMED_KEYS = new Set([").unwrap();
        let list = &js[start..start + js[start..].find("]);").unwrap()];
        let mut names: Vec<String> = list
            .split('\'')
            .skip(1)
            .step_by(2)
            .filter(|n| *n != "0123456789")
            .map(str::to_owned)
            .collect();
        names.extend((0..10).map(|d| format!("num{d}")));
        names
    }

    #[test]
    fn every_key_combination_is_one_we_can_press() {
        let page = page_key_names();
        assert!(page.iter().any(|n| n == "prtsc"), "{page:?}");
        for r in READY {
            let v: toml::Value = toml::from_str(r.toml).unwrap();
            let mut combos = Vec::new();
            find_keys(&v, &mut combos);
            for c in combos {
                crate::actions::parse_combo(&c).unwrap_or_else(|e| panic!("{}: {e}", r.id));
                // Settings checks shortcuts too, and won't save one it doesn't know.
                for part in c.split('+') {
                    let p = part.trim().to_ascii_lowercase();
                    let fkey = p.len() > 1 && p.starts_with('f') && p[1..].parse::<u8>().is_ok();
                    assert!(
                        p.chars().count() == 1 || fkey || page.contains(&p),
                        "{}: Settings doesn't know {p:?}",
                        r.id
                    );
                }
            }
        }
    }

    #[test]
    fn the_page_knows_only_keys_we_can_press() {
        for name in page_key_names() {
            crate::actions::parse_combo(&name).unwrap_or_else(|e| panic!("{e}"));
        }
    }

    fn find_keys(v: &toml::Value, out: &mut Vec<String>) {
        match v {
            toml::Value::Table(t) => {
                for (k, x) in t {
                    match (k.as_str(), x) {
                        ("keys", toml::Value::String(s)) => out.push(s.clone()),
                        _ => find_keys(x, out),
                    }
                }
            }
            toml::Value::Array(a) => a.iter().for_each(|x| find_keys(x, out)),
            _ => {}
        }
    }
}
