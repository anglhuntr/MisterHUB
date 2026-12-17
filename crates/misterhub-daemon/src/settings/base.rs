//! Base: the profile every gallery profile is built on, built into MisterHUB so the gallery
//! doesn't have to send it with each one. Settings adds it along with the first gallery profile
//! that needs it.

use serde_json::Value as Json;

use super::doc;

/// Base's config file: one profile.
pub const BASE: &str = include_str!("base.toml");

/// Base, as Settings edits profiles.
pub fn profile() -> anyhow::Result<Json> {
    Ok(doc::to_json(BASE)?["profiles"][0].clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn base_is_a_good_config_with_one_profile() {
        let cfg = Config::parse(BASE).unwrap();
        assert_eq!(cfg.profiles.len(), 1);
        assert_eq!(cfg.profiles[0].name, "Base");
        let p = profile().unwrap();
        assert_eq!(p["name"], "Base");
        let keys = p["keys"].as_array().or(p["pages"][0]["keys"].as_array());
        assert!(keys.unwrap().len() >= 5);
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
        let v: toml::Value = toml::from_str(BASE).unwrap();
        let mut combos = Vec::new();
        find_keys(&v, &mut combos);
        for c in combos {
            crate::actions::parse_combo(&c).unwrap_or_else(|e| panic!("{e}"));
            // Settings checks shortcuts too, and won't save one it doesn't know.
            for part in c.split('+') {
                let p = part.trim().to_ascii_lowercase();
                let fkey = p.len() > 1 && p.starts_with('f') && p[1..].parse::<u8>().is_ok();
                assert!(
                    p.chars().count() == 1 || fkey || page.contains(&p),
                    "Settings doesn't know {p:?}"
                );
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
