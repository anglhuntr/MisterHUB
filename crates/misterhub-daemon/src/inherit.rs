//! Profiles built on another one. `base = "Base"` fills in whatever a profile leaves out from
//! that profile: each key it doesn't bind, each dial, knob and wheel setting it doesn't set, and
//! its keypad and lighting settings. Its name and apps stay its own. A key listed with nothing
//! but its number (`key = 3`) stays empty instead of showing the base's key.
//!
//! The merge works on the TOML before it becomes a [`crate::config::Config`], so the service,
//! the API and the checks all see whole profiles, while the file keeps only what each profile
//! changes.

use anyhow::bail;
use toml::{Table, Value};

/// How many profiles deep bases may go.
pub const DEPTH: usize = 8;

/// Fill in each profile that names a `base`. Whether any did.
pub fn resolve(doc: &mut Table) -> anyhow::Result<bool> {
    let Some(Value::Array(profiles)) = doc.get_mut("profiles") else {
        return Ok(false);
    };
    let base_of = |p: &Value| p.get("base").and_then(Value::as_str).map(str::to_owned);
    if !profiles.iter().any(|p| base_of(p).is_some()) {
        return Ok(false);
    }
    let names: Vec<Option<String>> = profiles
        .iter()
        .map(|p| p.get("name").and_then(Value::as_str).map(str::to_owned))
        .collect();
    let mut done = vec![false; profiles.len()];
    for i in 0..profiles.len() {
        // Walk up to a profile with no base, or one already filled in; then fill downwards.
        let mut chain = vec![i];
        loop {
            let at = *chain.last().unwrap();
            if done[at] && at != i {
                break;
            }
            let Some(base) = base_of(&profiles[at]) else {
                break;
            };
            let name = names[at].as_deref().unwrap_or("?");
            let Some(j) = names
                .iter()
                .position(|n| n.as_deref() == Some(base.as_str()))
            else {
                bail!("profile {name:?} is based on {base:?}, which doesn't exist");
            };
            if j == at {
                bail!("profile {name:?} is based on itself");
            }
            if chain.contains(&j) {
                bail!("profile {name:?} is based on {base:?}, which is based on {name:?} in turn");
            }
            if chain.len() >= DEPTH {
                bail!("profile {name:?}: bases go more than {DEPTH} deep");
            }
            chain.push(j);
        }
        for w in (0..chain.len() - 1).rev() {
            let (child, base) = (chain[w], chain[w + 1]);
            if !done[child] {
                let b = profiles[base].clone();
                fill(&mut profiles[child], &b);
                done[child] = true;
            }
        }
    }
    Ok(true)
}

/// Fill `child` from `base`: what `child` sets wins.
fn fill(child: &mut Value, base: &Value) {
    let (Some(c), Some(b)) = (child.as_table_mut(), base.as_table()) else {
        return;
    };
    for (k, v) in b {
        match k.as_str() {
            // Keys go page by page, below; a profile has the pages it lists, no more.
            "name" | "apps" | "base" | "keys" | "pages" | "icon" => {}
            // Settings of the keypad and dial one by one; knobs, wheels, faders and lighting a
            // level further: each knob's own settings, and the lighting of each kind of module.
            "keypad" => fill_part(c, k, v, 1),
            "dial" => fill_dial(c, v),
            "knobs" => fill_knobs(c, v),
            "wheels" | "faders" | "lighting" => fill_part(c, k, v, 2),
            _ => fill_part(c, k, v, 0),
        }
    }
    // Each page takes the keys it leaves out from the base's page of the same number, or the
    // base's first page when the base has fewer (so a one-page base fills every page).
    match c.get_mut("pages") {
        Some(Value::Array(pages)) if !pages.is_empty() => {
            for (n, page) in pages.iter_mut().enumerate() {
                if let (Some(t), Some(from)) = (page.as_table_mut(), base_page(b, n)) {
                    fill_keys(t, from);
                }
            }
        }
        _ => {
            if let Some(from) = base_page(b, 0) {
                fill_keys(c, from);
            }
        }
    }
}

/// Fill in the dial. A menu or a plugin takes the whole dial, so the base's stays behind once
/// the child gives the dial something of its own to do or show.
fn fill_dial(c: &mut Table, v: &Value) {
    let own = c.get("dial").and_then(Value::as_table).is_some_and(|d| {
        ["turn", "press", "screen", "menu", "jobs", "plugin"]
            .iter()
            .any(|k| d.contains_key(*k))
    });
    let mut v = v.clone();
    if own && let Some(t) = v.as_table_mut() {
        t.remove("menu");
        t.remove("jobs");
        t.remove("plugin");
    }
    fill_part(c, "dial", &v, 1);
}

/// Fill in the knobs, each one's own settings. More jobs go with what the base's knob does: they
/// stay behind once the child's does something of its own.
fn fill_knobs(c: &mut Table, v: &Value) {
    let mut v = v.clone();
    let own = c.get("knobs").and_then(Value::as_table);
    for (pos, k) in own.into_iter().flatten() {
        let k = k.as_table();
        if k.is_some_and(|k| {
            ["turn", "press", "plugin"]
                .iter()
                .any(|f| k.contains_key(*f))
        }) && let Some(t) = v.get_mut(pos).and_then(Value::as_table_mut)
        {
            t.remove("jobs");
        }
    }
    fill_part(c, "knobs", &v, 2);
}

/// The keys of the base's page `n` (counted from 0), or of its first page when it has fewer.
fn base_page(b: &Table, n: usize) -> Option<&Value> {
    match b.get("pages").and_then(Value::as_array) {
        Some(pages) if !pages.is_empty() => {
            pages.get(n).or(pages.first()).and_then(|p| p.get("keys"))
        }
        _ => b.get("keys"),
    }
}

/// Put `v` at `c[k]` if missing; if both are tables, fill in `depth` levels down.
fn fill_part(c: &mut Table, k: &str, v: &Value, depth: usize) {
    match c.get_mut(k) {
        None => {
            c.insert(k.to_owned(), v.clone());
        }
        Some(Value::Table(own)) if depth > 0 => {
            if let Value::Table(from) = v {
                for (k2, v2) in from {
                    fill_part(own, k2, v2, depth - 1);
                }
            }
        }
        Some(_) => {}
    }
}

/// Add the base's keys that the child doesn't list.
fn fill_keys(c: &mut Table, base_keys: &Value) {
    let Value::Array(from) = base_keys else {
        return;
    };
    let number = |k: &Value| k.get("key").and_then(Value::as_integer);
    let entry = c.entry("keys").or_insert_with(|| Value::Array(Vec::new()));
    let Value::Array(own) = entry else {
        return;
    };
    let have: Vec<i64> = own.iter().filter_map(number).collect();
    for k in from {
        if number(k).is_some_and(|n| !have.contains(&n)) {
            own.push(k.clone());
        }
    }
    own.sort_by_key(|k| number(k).unwrap_or(i64::MAX));
}

#[cfg(test)]
mod tests {
    use crate::config::{Action, Config, KnobPos};

    const BASE: &str = r##"
        [[profiles]]
        name = "Base"
        keypad = { key_color = "#101010", backlight = 80 }
        dial = { press = { media = "play_pause" }, turn = { volume = 2 } }
        lighting = { color = "#FF0000", knobs = { effect = "breathing", brightness = 40 } }
        knobs.left = { press = { media = "mute" }, turn = { volume = 1 } }

        [[profiles.keys]]
        key = 0
        label = "Mute"
        action = { mic = "mute" }

        [[profiles.keys]]
        key = 1
        label = "Lock"
        action = { keys = "win+l" }

        [[profiles.keys]]
        key = 2
        label = "Snip"
        action = { keys = "win+shift+s" }
    "##;

    fn with(child: &str) -> Config {
        Config::parse(&format!("{BASE}\n{child}")).unwrap()
    }

    #[test]
    fn a_profile_takes_what_it_leaves_out_from_its_base() {
        let cfg = with(
            r##"
            [[profiles]]
            name = "Music"
            base = "Base"
            apps = ["spotify"]
            keypad = { key_color = "#1DB954" }
            dial = { press = { media = "next" } }
            lighting = { knobs = { color = "#00FF00" } }
            knobs.left = { press = { media = "previous" } }

            [[profiles.keys]]
            key = 1
            label = "Like"

            [[profiles.keys]]
            key = 2
            "##,
        );
        let m = &cfg.profiles[1];
        // Keys: 0 from the base, 1 its own, 2 left empty on purpose.
        assert_eq!(m.key(0).unwrap().label.as_deref(), Some("Mute"));
        assert_eq!(m.key(1).unwrap().label.as_deref(), Some("Like"));
        assert!(m.key(1).unwrap().action.is_none());
        let empty = m.key(2).unwrap();
        assert!(empty.label.is_none() && empty.action.is_none());
        // Keypad and dial setting by setting.
        assert_eq!(m.keypad.key_color.map(|c| c.0), Some([0x1D, 0xB9, 0x54]));
        assert_eq!(m.keypad.backlight, Some(80));
        assert!(matches!(m.dial.press, Some(Action::Media(_))));
        assert!(m.dial.turn.is_some());
        // Knobs and lighting a level deeper.
        let left = &m.knobs[&KnobPos::Left];
        assert!(matches!(left.press, Some(Action::Media(_))));
        assert!(left.turn.is_some());
        let knobs = m.lighting.knobs.unwrap();
        assert_eq!(knobs.color.map(|c| c.0), Some([0, 255, 0]));
        assert_eq!(knobs.brightness, Some(40));
        assert_eq!(m.lighting.color.map(|c| c.0), Some([255, 0, 0]));
        // Apps stay its own: the base follows none.
        assert!(cfg.profiles[0].apps.is_empty());
        assert_eq!(cfg.profile_for_app("Spotify.exe", ""), Some(1));
    }

    #[test]
    fn bases_can_stack() {
        let cfg = with(
            r#"
            [[profiles]]
            name = "Games"
            base = "Base"

            [[profiles.keys]]
            key = 1
            label = "Game Bar"

            [[profiles]]
            name = "Factorio"
            base = "Games"
            "#,
        );
        let f = &cfg.profiles[2];
        assert_eq!(f.key(0).unwrap().label.as_deref(), Some("Mute"));
        assert_eq!(f.key(1).unwrap().label.as_deref(), Some("Game Bar"));
        assert_eq!(f.key(2).unwrap().label.as_deref(), Some("Snip"));
    }

    #[test]
    fn bad_bases_are_named() {
        let err = |child: &str| {
            format!(
                "{:#}",
                Config::parse(&format!("{BASE}\n{child}")).unwrap_err()
            )
        };
        assert!(err("[[profiles]]\nname = \"A\"\nbase = \"Nope\"").contains("doesn't exist"));
        assert!(err("[[profiles]]\nname = \"A\"\nbase = \"A\"").contains("itself"));
        assert!(
            err(
                "[[profiles]]\nname = \"A\"\nbase = \"B\"\n[[profiles]]\nname = \"B\"\nbase = \"A\""
            )
            .contains("in turn")
        );
    }
}
