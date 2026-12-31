//! The config as the settings page sees it (plain JSON), and writing an edited JSON back into
//! the TOML text without losing the user's comments and layout.
//!
//! Saving merges the edit into the parsed document: values that did not change keep their exact
//! text, changed values keep the comments around them, and new parts are added in the style of
//! the example config (`[section]` tables, `[[array]]` tables, inline `action = { ... }`).
//! Whatever comes out is read back and compared with the edit before it is used.

use anyhow::{Context, bail};
use serde_json::{Map, Value as Json};
use toml_edit::{ArrayOfTables, DocumentMut, InlineTable, Item, Table, TableLike, Value};

/// Keys whose tables are written inline, as `action = { media = "mute" }`.
const INLINE_KEYS: &[&str] = &["action", "press", "turn"];

/// The config text as JSON.
pub fn to_json(text: &str) -> anyhow::Result<Json> {
    let table: toml::Table = toml::from_str(text)?;
    Ok(serde_json::to_value(table)?)
}

/// `text` with `edit` applied. Keeps comments where it can; if the merged text would not read
/// back as `edit`, writes the edit out fresh instead (and says so in the second value).
pub fn apply(text: &str, edit: &Json) -> anyhow::Result<(String, bool)> {
    let obj = edit.as_object().context("the config must be a table")?;
    let merged = (|| {
        let mut doc: DocumentMut = text.parse()?;
        merge_table(doc.as_table_mut(), obj, false)?;
        place_before_profiles(&mut doc);
        let out = doc.to_string();
        // Keep Windows line endings if the file has them (Notepad, git on Windows).
        anyhow::Ok(if text.contains("\r\n") {
            out.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            out
        })
    })();
    if let Ok(out) = merged
        && to_json(&out).ok().as_ref() == Some(edit)
    {
        return Ok((out, true));
    }
    let mut doc = DocumentMut::new();
    merge_table(doc.as_table_mut(), obj, false)?;
    let out = doc.to_string();
    if to_json(&out).ok().as_ref() != Some(edit) {
        bail!("the edited settings could not be written as TOML");
    }
    Ok((out, false))
}

/// Put new top-level sections (`[weather]`, `[[status_lights]]`) above the profiles, where
/// the example config has its shared settings, instead of after the last profile.
fn place_before_profiles(doc: &mut DocumentMut) {
    let Some(first) = doc
        .get("profiles")
        .and_then(Item::as_array_of_tables)
        .and_then(|a| a.get(0))
        .and_then(Table::position)
    else {
        return;
    };
    fn place(t: &mut Table, at: isize) {
        if t.position().is_none() {
            t.set_position(Some(at));
        }
        for (_, item) in t.iter_mut() {
            match item {
                Item::Table(sub) => place(sub, at),
                Item::ArrayOfTables(a) => a.iter_mut().for_each(|sub| place(sub, at)),
                _ => {}
            }
        }
    }
    for (k, item) in doc.as_table_mut().iter_mut() {
        if k == "profiles" {
            continue;
        }
        match item {
            Item::Table(t) => place(t, first - 1),
            Item::ArrayOfTables(a) => a.iter_mut().for_each(|t| place(t, first - 1)),
            _ => {}
        }
    }
}

fn merge_table(t: &mut dyn TableLike, obj: &Map<String, Json>, inline: bool) -> anyhow::Result<()> {
    let gone: Vec<String> = t
        .iter()
        .map(|(k, _)| k.to_owned())
        .filter(|k| !obj.contains_key(k))
        .collect();
    for k in gone {
        t.remove(&k);
    }
    for (k, v) in obj {
        match t.get_mut(k) {
            Some(item) => merge_item(item, k, v, inline)?,
            None => {
                t.insert(k, new_item(k, v, inline)?);
            }
        }
    }
    Ok(())
}

fn merge_item(item: &mut Item, key: &str, v: &Json, inline: bool) -> anyhow::Result<()> {
    match (&mut *item, v) {
        (Item::Table(t), Json::Object(o)) => {
            merge_table(t, o, false)?;
            // A table that now holds only sub-tables needs no header of its own.
            if !o.is_empty() && o.values().all(Json::is_object) && !has_inline(key) {
                t.set_implicit(true);
            }
            Ok(())
        }
        (Item::ArrayOfTables(a), Json::Array(xs))
            if !xs.is_empty() && xs.iter().all(Json::is_object) =>
        {
            merge_array_of_tables(a, xs)
        }
        (Item::Value(Value::InlineTable(t)), Json::Object(o)) => merge_table(t, o, true),
        (Item::Value(val), _) if !v.is_object() || inline || has_inline(key) => {
            if value_json(val) == *v {
                return Ok(());
            }
            let mut nv = new_value(v)?;
            *nv.decor_mut() = val.decor().clone();
            *val = nv;
            Ok(())
        }
        _ => {
            *item = new_item(key, v, inline)?;
            Ok(())
        }
    }
}

/// What tells an element from the others: a profile's or page's name, or a key's place.
fn who(x: Option<Json>, y: Option<Json>) -> Option<Json> {
    x.or(y).filter(|v| v.is_string() || v.is_number())
}

/// Puts the elements of `a` in the places of those in `xs` that they are, by name or key, so
/// each keeps its own comments when others are removed or moved. With nothing to tell them
/// apart by they stay in their places.
fn match_up(a: &mut ArrayOfTables, xs: &[Json]) {
    let of = |t: &Table, k: &str| t.get(k).and_then(Item::as_value).map(value_json);
    let old: Vec<_> = a.iter().map(|t| who(of(t, "name"), of(t, "key"))).collect();
    let new: Vec<_> = xs
        .iter()
        .map(|x| who(x.get("name").cloned(), x.get("key").cloned()))
        .collect();
    let distinct = |v: &[Option<Json>]| {
        v.iter()
            .enumerate()
            .all(|(i, x)| x.is_some() && !v[..i].contains(x))
    };
    if old.is_empty() || old == new || !distinct(&old) || !distinct(&new) {
        return;
    }
    // One whose name is new is the one that was there under a name that's gone: renamed. Not
    // when there are fewer than before, as then something was removed.
    let mut from: Vec<Option<usize>> = new
        .iter()
        .map(|n| old.iter().position(|o| o == n))
        .collect();
    if new.len() >= old.len() {
        for i in 0..old.len() {
            if from[i].is_none() && !new.contains(&old[i]) {
                from[i] = Some(i);
            }
        }
    }
    let mut tables: Vec<Option<Table>> = a.iter().cloned().map(Some).collect();
    // What stands above the first one, an empty line apart, isn't only about that one.
    let above = (!from.contains(&Some(0)))
        .then(|| {
            let first = tables[0].as_ref()?.decor().prefix()?.as_str()?.to_owned();
            let cut = first.trim_end_matches(['\n', '\r']).rfind("\n\n")?;
            Some(first[..cut + 2].to_owned())
        })
        .flatten();
    let mut out: Vec<Table> = from
        .iter()
        .map(|f| f.and_then(|i| tables[i].take()).unwrap_or_default())
        .collect();
    if let (Some(above), Some(first)) = (above, out.first_mut()) {
        let own = first.decor().prefix().and_then(|p| p.as_str());
        let own = own.unwrap_or_default().trim_start_matches(['\n', '\r']);
        let whole = format!("{above}{own}");
        first.decor_mut().set_prefix(whole);
    }
    // Tables are written in the order of their positions: hand those out anew.
    let mut places = Vec::new();
    out.iter_mut()
        .for_each(|t| positions(t, &mut |p| places.extend(*p)));
    places.sort_unstable();
    let mut places = places.into_iter();
    for t in &mut out {
        let mut own = Vec::new();
        positions(t, &mut |p| own.extend(*p));
        own.sort_unstable();
        let new: Vec<isize> = places.by_ref().take(own.len()).collect();
        positions(t, &mut |p| {
            if let Some(i) = p.and_then(|p| own.iter().position(|o| *o == p)) {
                *p = Some(new[i]);
            }
        });
    }
    a.clear();
    out.into_iter().for_each(|t| a.push(t));
}

/// Calls `f` with the position of `t` and of every table in it, to read or change.
fn positions(t: &mut Table, f: &mut dyn FnMut(&mut Option<isize>)) {
    let mut p = t.position();
    let was = p;
    f(&mut p);
    if p != was {
        t.set_position(p);
    }
    for (_, item) in t.iter_mut() {
        match item {
            Item::Table(sub) => positions(sub, f),
            Item::ArrayOfTables(a) => a.iter_mut().for_each(|sub| positions(sub, f)),
            _ => {}
        }
    }
}

fn merge_array_of_tables(a: &mut ArrayOfTables, xs: &[Json]) -> anyhow::Result<()> {
    match_up(a, xs);
    while a.len() > xs.len() {
        a.remove(a.len() - 1);
    }
    for (i, x) in xs.iter().enumerate() {
        let o = x.as_object().expect("checked by the caller");
        match a.get_mut(i) {
            Some(t) => merge_table(t, o, false)?,
            None => {
                let mut t = Table::new();
                merge_table(&mut t, o, false)?;
                a.push(t);
            }
        }
    }
    Ok(())
}

fn has_inline(key: &str) -> bool {
    INLINE_KEYS.contains(&key)
}

fn new_item(key: &str, v: &Json, inline: bool) -> anyhow::Result<Item> {
    let inline = inline || has_inline(key);
    Ok(match v {
        Json::Object(o) if !inline => {
            let mut t = Table::new();
            merge_table(&mut t, o, false)?;
            t.set_implicit(!o.is_empty() && o.values().all(Json::is_object));
            Item::Table(t)
        }
        Json::Array(xs) if !inline && !xs.is_empty() && xs.iter().all(Json::is_object) => {
            let mut a = ArrayOfTables::new();
            merge_array_of_tables(&mut a, xs)?;
            Item::ArrayOfTables(a)
        }
        _ => Item::Value(new_value(v)?),
    })
}

fn new_value(v: &Json) -> anyhow::Result<Value> {
    Ok(match v {
        Json::String(s) => s.as_str().into(),
        Json::Bool(b) => (*b).into(),
        Json::Number(n) => match n.as_i64() {
            Some(i) => i.into(),
            None => n.as_f64().context("number out of range")?.into(),
        },
        Json::Array(xs) => {
            let mut a = toml_edit::Array::new();
            for x in xs {
                a.push(new_value(x)?);
            }
            Value::Array(a)
        }
        Json::Object(o) => {
            let mut t = InlineTable::new();
            merge_table(&mut t, o, true)?;
            Value::InlineTable(t)
        }
        Json::Null => bail!("TOML has no empty value"),
    })
}

fn value_json(v: &Value) -> Json {
    match v {
        Value::String(s) => Json::String(s.value().clone()),
        Value::Integer(i) => (*i.value()).into(),
        Value::Float(f) => (*f.value()).into(),
        Value::Boolean(b) => (*b.value()).into(),
        Value::Datetime(d) => Json::String(d.value().to_string()),
        Value::Array(a) => Json::Array(a.iter().map(value_json).collect()),
        Value::InlineTable(t) => Json::Object(
            t.iter()
                .map(|(k, v)| (k.to_owned(), value_json(v)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const EXAMPLE: &str = include_str!("testdata/config.toml");

    fn edit(text: &str, f: impl FnOnce(&mut Json)) -> String {
        let mut j = to_json(text).unwrap();
        f(&mut j);
        let (out, kept) = apply(text, &j).unwrap();
        assert!(kept, "comments were dropped:\n{out}");
        assert_eq!(to_json(&out).unwrap(), j);
        out
    }

    #[test]
    fn unchanged_is_byte_for_byte() {
        assert_eq!(edit(EXAMPLE, |_| {}), EXAMPLE);
        // And what new installs start with.
        let starter = include_str!("../../../../examples/config.toml");
        assert_eq!(edit(starter, |_| {}), starter);
    }

    #[test]
    fn changes_keep_comments() {
        let out = edit(EXAMPLE, |j| {
            j["lighting"]["brightness"] = json!(40);
            j["profiles"][0]["keys"][1]["label"] = json!("Back");
            j["profiles"][1]["lighting"]["color"] = json!("#00FF00");
        });
        assert!(out.contains("brightness = 40"));
        assert!(out.contains("label = \"Back\""));
        assert!(out.contains("# Purple LEDs while editing"));
        assert!(out.contains("color = \"#00FF00\""));
        assert!(out.starts_with("# MisterHUB example configuration."));
    }

    #[test]
    fn comments_stay_with_what_they_are_about() {
        let text = "# The file\n\n# One\n[[profiles]]\nname = \"one\"\n\n# Its key\n[[profiles.keys]]\nkey = 1\nlabel = \"a\"\n\n# Two\n[[profiles]]\nname = \"two\"\n\n# Key three\n[[profiles.keys]]\nkey = 3\nlabel = \"c\"\n\n# Key four\n[[profiles.keys]]\nkey = 4\nlabel = \"d\"\n\n# Three\n[[profiles]]\nname = \"three\"\n";
        let without = |out: &str, gone: &[&str], kept: &[&str]| {
            for g in gone {
                assert!(!out.contains(g), "{g} in {out}");
            }
            for k in kept {
                assert!(out.contains(k), "{k} not in {out}");
            }
        };
        // One in the middle goes, with its own comments.
        let out = edit(text, |j| {
            j["profiles"].as_array_mut().unwrap().remove(1);
        });
        without(&out, &["# Two", "# Key"], &["# One\n[[", "# Three\n[["]);
        // The first: what's above it about the whole file stays.
        let out = edit(text, |j| {
            j["profiles"].as_array_mut().unwrap().remove(0);
        });
        without(&out, &["# One", "# Its key"], &["# The file\n\n# Two\n[["]);
        // A key.
        let out = edit(text, |j| {
            j["profiles"][1]["keys"].as_array_mut().unwrap().remove(0);
        });
        without(&out, &["# Key three"], &["# Key four\n[["]);
        // Moved, they take their comments along.
        let out = edit(text, |j| {
            j["profiles"].as_array_mut().unwrap().swap(0, 1);
        });
        without(
            &out,
            &[],
            &[
                "# One\n[[profiles]]\nname = \"one\"",
                "# Two\n[[profiles]]\nname = \"two\"",
                "# Key four\n[[",
            ],
        );
        // Renamed, it's still the same one.
        let out = edit(text, |j| j["profiles"][1]["name"] = json!("deux"));
        without(&out, &[], &["# Two\n[[profiles]]\nname = \"deux\""]);
    }

    #[test]
    fn apps_go_in_their_profile() {
        let out = edit(EXAMPLE, |j| {
            j["profiles"][1]["apps"] = json!(["obs64", "chrome: YouTube"]);
        });
        let cfg = crate::config::Config::parse(&out).unwrap();
        assert_eq!(cfg.profiles[1].apps.len(), 2);
        assert!(cfg.profiles[0].apps.is_empty());
        assert_eq!(cfg.profile_for_app("obs64.exe", ""), Some(1));
    }

    #[test]
    fn a_toggle_is_saved_as_the_keys_own_table() {
        let out =
            edit(EXAMPLE, |j| {
                j["profiles"][1]["keys"].as_array_mut().unwrap().push(json!({
                "key": 9, "label": "Mic on", "action": { "mic": "mute" },
                "toggle": { "label": "Mic off", "color": "#C62828", "action": { "seek": -10 } },
            }));
            });
        assert!(out.contains("action = { seek = -10 }"), "{out}");
        let cfg = crate::config::Config::parse(&out).unwrap();
        let t = cfg.profiles[1].key(9).unwrap().toggle.as_ref().unwrap();
        assert_eq!(t.label.as_deref(), Some("Mic off"));
    }

    #[test]
    fn a_base_an_empty_key_and_keys_by_app_are_saved() {
        let out = edit(EXAMPLE, |j| {
            let first = j["profiles"][0]["name"].clone();
            let second = &mut j["profiles"][1];
            second["base"] = first;
            second["keys"].as_array_mut().unwrap().extend([
                json!({ "key": 13 }),
                json!({ "key": 12, "action": { "by_app": {
                    "spotify": { "keys": "alt+shift+b" },
                    "chrome: YouTube Music": { "keys": "plus" },
                    "*": { "media": "next" },
                } } }),
            ]);
        });
        let cfg = crate::config::Config::parse(&out).unwrap();
        let p = &cfg.profiles[1];
        let empty = p.key(13).unwrap();
        assert!(empty.label.is_none() && empty.action.is_none(), "{out}");
        let Some(crate::config::Action::ByApp(apps)) = &p.key(12).unwrap().action else {
            panic!("{out}");
        };
        assert_eq!(apps.len(), 3);
        // Every key of the first profile shows in the second, unless the second sets its own.
        for k in &cfg.profiles[0].keys {
            assert!(p.key(k.key).is_some(), "key {} missing", k.key);
        }
    }

    #[test]
    fn pages_are_saved_in_their_profile() {
        let out = edit(EXAMPLE, |j| {
            let second = &mut j["profiles"][1];
            let keys = second["keys"].take();
            second.as_object_mut().unwrap().remove("keys");
            second["pages"] = json!([
                { "keys": keys },
                { "name": "More", "keys": [{ "key": 0, "label": "Back", "action": { "page": "previous" } }] },
                {},
            ]);
        });
        assert!(out.contains("# Purple LEDs while editing"), "{out}");
        let mut cfg = crate::config::Config::parse(&out).unwrap_or_else(|e| panic!("{e:#}\n{out}"));
        let p = &mut cfg.profiles[1];
        assert_eq!(p.page_count(), 3);
        assert!(p.key(0).is_some());
        assert!(p.show_page(1));
        assert_eq!(p.key(0).unwrap().label.as_deref(), Some("Back"));
        assert_eq!(p.pages[1].name.as_deref(), Some("More"));
        assert!(p.show_page(2) && p.keys.is_empty());
    }

    #[test]
    fn status_lights_and_weather_go_before_the_profiles() {
        let out = edit(EXAMPLE, |j| {
            j["weather"] = json!({ "place": "Berlin", "units": "fahrenheit" });
            j["status_lights"] = json!([
                { "when": "mic_muted", "lights": "knobs", "color": "#FF0000" },
                { "when": "playing", "brightness": "volume", "effect": "breathing" },
            ]);
        });
        let first_profile = out.find("[[profiles]]").unwrap();
        assert!(
            out.find("[[status_lights]]").unwrap() < first_profile,
            "{out}"
        );
        assert!(out.find("[weather]").unwrap() < first_profile, "{out}");
        let cfg = crate::config::Config::parse(&out).unwrap();
        assert_eq!(cfg.status_lights.len(), 2);
        assert_eq!(cfg.weather.unwrap().place, "Berlin");
    }

    #[test]
    fn new_parts_go_in_the_right_profile() {
        let out = edit(EXAMPLE, |j| {
            // The first profile gains a section, the second a key and a knob.
            j["profiles"][0]["knobs"]["left"]["color"] = json!("#FF0000");
            j["profiles"][0]["lighting"] = json!({ "knobs": { "effect": "breathing" } });
            j["profiles"][1]["keys"]
                .as_array_mut()
                .unwrap()
                .push(json!({ "key": 7, "label": "Find", "action": { "keys": "ctrl+f" } }));
            j["profiles"][1]["knobs"] = json!({ "middle": { "press": { "media": "mute" } } });
        });
        assert!(out.contains("action = { keys = \"ctrl+f\" }"), "{out}");
        assert!(out.contains("press = { media = \"mute\" }"), "{out}");
        assert!(
            !out.contains("[profiles.lighting]\n\n[profiles.lighting.knobs]"),
            "{out}"
        );
    }

    #[test]
    fn removing_and_adding_profiles() {
        edit(EXAMPLE, |j| {
            j["profiles"].as_array_mut().unwrap().remove(0);
            j["profile"] = json!("edit");
        });
        edit(EXAMPLE, |j| {
            j["profiles"]
                .as_array_mut()
                .unwrap()
                .push(json!({ "name": "games", "keys": [{ "key": 0, "label": "A" }],
                    "dial": { "turn": { "clockwise": { "keys": "a" }, "anticlockwise": { "keys": "b" } } } }));
        });
    }

    #[test]
    fn turn_can_change_shape() {
        let out = edit(EXAMPLE, |j| {
            j["profiles"][0]["knobs"]["right"]["turn"] = json!({ "volume": 3 });
            j["profiles"][0]["dial"]["turn"] = json!({ "clockwise": { "media": "next" }, "anticlockwise": { "media": "previous" } });
        });
        assert!(out.contains("turn = { volume = 3 }"), "{out}");
    }

    #[test]
    fn faders_are_written_by_number() {
        let out = edit(EXAMPLE, |j| {
            j["profiles"][0]["faders"] = json!({
                "1": { "label": "All", "sets": "volume", "color": "#00FF00" },
                "3": { "sets": { "midi": { "cc": 7, "channel": 2 } } },
            });
        });
        let cfg = crate::config::Config::parse(&out).unwrap();
        let f = &cfg.profiles[0].faders;
        assert_eq!(f.len(), 2, "{out}");
        assert_eq!(
            f[&crate::config::FaderNo::from_index(0).unwrap()].sets,
            Some(crate::config::FaderSets::Volume)
        );
    }

    #[test]
    fn from_nothing() {
        let j = json!({ "profiles": [{ "name": "a", "keypad": { "backlight": 50 } }] });
        let (out, _) = apply("", &j).unwrap();
        assert_eq!(to_json(&out).unwrap(), j);
        assert!(out.contains("[[profiles]]"));
    }
}
