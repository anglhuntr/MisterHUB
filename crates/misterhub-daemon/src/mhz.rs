//! Bringing profiles over from Cooler Master's MasterHUB app: its exported `.mhz` files, and
//! the profiles it keeps on this PC.
//!
//! A `.mhz` file is a zip with one JSON document per profile; the app keeps the same documents
//! in `%APPDATA%\MasterHub`, listed in `profiles.json`. Each document holds, per module serial:
//! keypad pages of 15 keys (with folders of 15 more), the three knobs (`rotateB`, `rotateR`,
//! `rotateG`: left, right and middle), the dial, the two wheels and the lighting. Most functions
//! store the key combination they press, so those come over as shortcuts; the rest are matched
//! to MisterHUB's own actions where there is one, and listed as left out where there isn't.
//!
//! The result is profiles in the JSON shape the settings page edits, with the key pictures
//! written under `imported\` beside the config.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde_json::{Map, Value as Json, json};

use crate::actions::parse_combo;
use crate::config::{MACRO_STEPS, WAIT_MAX_MS};
use crate::log;

/// What an import brought over.
#[derive(Debug, Default)]
pub struct Imported {
    /// Profiles in the settings page's JSON shape.
    pub profiles: Vec<Json>,
    /// What couldn't be brought over, one line each.
    pub notes: Vec<String>,
    /// What the app they came from calls each profile, and its name here: for keys that switch
    /// between profiles brought over one at a time.
    pub ids: Vec<(String, String)>,
    /// Settings of plugin actions, by the id each use got here.
    pub plugin_settings: Vec<(String, Json)>,
}

/// One MasterHUB profile document, with the name it should get here.
struct Source {
    name: String,
    /// MasterHUB's number for it, where it has one.
    id: Option<u64>,
    doc: Json,
}

/// The profiles in a `.mhz` file.
pub fn from_mhz(path: &Path, config_dir: &Path, taken: &[String]) -> anyhow::Result<Imported> {
    let file = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut zip = zip::ZipArchive::new(file).context("this isn't a MasterHUB profile file")?;
    let mut sources = Vec::new();
    // A profile file is a few hundred kilobytes; the sizes a zip states aren't trusted.
    const FILE_MAX: u64 = 16 << 20;
    const ALL_MAX: u64 = 64 << 20;
    let mut total = 0u64;
    for i in 0..zip.len().min(1000) {
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() || entry.size() > FILE_MAX {
            continue;
        }
        let mut text = String::new();
        if (&mut entry)
            .take(FILE_MAX + 1)
            .read_to_string(&mut text)
            .is_err()
            || text.len() as u64 > FILE_MAX
        {
            continue;
        }
        total += text.len() as u64;
        if total > ALL_MAX {
            bail!(
                "{} is too large to be a MasterHUB profile file",
                path.display()
            );
        }
        let Ok(doc) = serde_json::from_str::<Json>(&text) else {
            continue;
        };
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Imported");
        let name = doc["profileName"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(stem)
            .trim()
            .to_owned();
        let id = doc["id"].as_u64().or(doc["profileId"].as_u64());
        sources.push(Source { name, id, doc });
    }
    if sources.is_empty() {
        bail!("there are no MasterHUB profiles in {}", path.display());
    }
    Ok(convert_all(sources, config_dir, taken))
}

/// Where MasterHUB keeps its profiles on this PC, if it has any.
pub fn app_folder() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("MasterHub");
    dir.join("profiles.json").is_file().then_some(dir)
}

/// The profiles MasterHUB keeps in `dir` (see [`app_folder`]).
pub fn from_app(dir: &Path, config_dir: &Path, taken: &[String]) -> anyhow::Result<Imported> {
    let list: Json = serde_json::from_str(
        &std::fs::read_to_string(dir.join("profiles.json")).context("reading MasterHUB's list")?,
    )?;
    let mut sources = Vec::new();
    for p in list.as_array().into_iter().flatten() {
        let (Some(id), Some(serial)) = (p["id"].as_u64(), p["serialNumber"].as_str()) else {
            continue;
        };
        // Serials are letters and digits; anything else isn't a file name to follow.
        if !serial.chars().all(|c| c.is_ascii_alphanumeric()) {
            continue;
        }
        let file = dir.join(format!("profile{id}_{serial}"));
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Ok(doc) = serde_json::from_str::<Json>(&text) else {
            continue;
        };
        let name = p["label"]
            .as_str()
            .or(doc["profileName"].as_str())
            .unwrap_or("MasterHUB")
            .trim()
            .to_owned();
        sources.push(Source {
            name,
            id: Some(id),
            doc,
        });
    }
    if sources.is_empty() {
        bail!("MasterHUB has no profiles on this PC");
    }
    Ok(convert_all(sources, config_dir, taken))
}

fn convert_all(sources: Vec<Source>, config_dir: &Path, taken: &[String]) -> Imported {
    let mut names: HashSet<String> = taken.iter().map(|s| s.to_lowercase()).collect();
    let mut out = Imported::default();
    // Named first, so a key that switches to any of them can say so.
    let switches: Vec<Switch> = sources
        .iter()
        .map(|s| Switch {
            was: s.name.clone(),
            id: s.id,
            name: unique(&mut names, &s.name),
        })
        .collect();
    for (s, to) in sources.iter().zip(&switches) {
        let mut conv = Converter {
            config_dir,
            names: &mut names,
            switches: &switches,
            notes: Vec::new(),
            images: None,
            base: String::new(),
        };
        let profiles = conv.profile(&to.name, &s.doc);
        out.notes
            .extend(conv.notes.into_iter().map(|n| format!("{}: {n}", s.name)));
        out.profiles.extend(profiles);
    }
    out
}

/// A profile a key can switch to: its name and number in MasterHUB, and its name here.
struct Switch {
    was: String,
    id: Option<u64>,
    name: String,
}

/// `want`, or `want 2` and so on where that's taken, which it then is.
fn unique(names: &mut HashSet<String>, want: &str) -> String {
    let want = if want.trim().is_empty() {
        "MasterHUB"
    } else {
        want.trim()
    };
    let mut name = want.to_owned();
    let mut n = 2;
    while names.contains(&name.to_lowercase()) {
        name = format!("{want} {n}");
        n += 1;
    }
    names.insert(name.to_lowercase());
    name
}

struct Converter<'a> {
    config_dir: &'a Path,
    switches: &'a [Switch],
    /// Profile names in use (lowercase), so new ones don't clash.
    names: &'a mut HashSet<String>,
    notes: Vec<String>,
    /// The folder the pictures go in, made on first use: (absolute, as written in the config).
    images: Option<(PathBuf, String)>,
    /// The first profile's name, to name the pictures' folder.
    base: String,
}

/// The modules a document has, first real one of each kind. MasterHUB also stores a
/// placeholder keypad under a fake serial (`CT...`), which is skipped.
fn first_module<'j>(doc: &'j Json, key: &str) -> Option<&'j Json> {
    let map = doc[key].as_object()?;
    map.iter()
        .find(|(serial, v)| serial.starts_with("MH") && !v.is_null())
        .map(|(_, v)| v)
}

/// A keypad page (a page of the profile) or folder (a profile of its own).
struct Page<'j> {
    name: String,
    keys: &'j [Json],
    /// For a page: its number in the profile, from 0.
    index: Option<usize>,
    /// For a folder: the profile, and its page, the back key goes to.
    parent: Option<(String, Option<usize>)>,
    /// The pages the page keys go to, from 0.
    prev: Option<usize>,
    next: Option<usize>,
    /// Which page or folder this is, for the pictures' file names.
    tag: String,
}

impl Converter<'_> {
    /// The profile(s) for one MasterHUB profile, `name` here: one with its keypad pages, and one
    /// per folder.
    fn profile(&mut self, name: &str, doc: &Json) -> Vec<Json> {
        let main = name.to_owned();
        self.base = main.clone();
        let shared = self.shared(doc);
        let pages: Vec<&[Json]> = first_module(doc, "keypad")
            .and_then(Json::as_array)
            .map(|pages| {
                pages
                    .iter()
                    .filter_map(|p| p.as_array().map(Vec::as_slice))
                    .collect()
            })
            .unwrap_or_default();
        if pages.is_empty() {
            let mut p = shared;
            p.insert("name".into(), json!(main));
            return vec![Json::Object(p)];
        }
        let count = pages.len().min(crate::config::MAX_PAGES);
        if pages.len() > count {
            self.note(&format!(
                "only the first {count} keypad pages came over (MisterHUB has {count} at most)"
            ));
        }
        let mut todo: Vec<Page> = pages[..count]
            .iter()
            .enumerate()
            .map(|(i, keys)| Page {
                name: main.clone(),
                keys,
                index: Some(i),
                parent: None,
                prev: i.checked_sub(1),
                next: (i + 1 < count).then_some(i + 1),
                tag: format!("p{}", i + 1),
            })
            .collect();
        let mut page_keys = Vec::new();
        let mut out = Vec::new();
        let mut at = 0;
        while at < todo.len() {
            let mut folders = Vec::new();
            let keys = self.keys(&todo[at], &mut folders);
            todo.extend(folders);
            if todo[at].index.is_some() {
                page_keys.push(keys);
            } else {
                let mut p = shared.clone();
                p.insert("name".into(), json!(todo[at].name));
                if !keys.is_empty() {
                    p.insert("keys".into(), Json::Array(keys));
                }
                out.push(Json::Object(p));
            }
            at += 1;
        }
        let mut p = shared;
        p.insert("name".into(), json!(main));
        if page_keys.len() == 1 {
            let keys = page_keys.pop().unwrap_or_default();
            if !keys.is_empty() {
                p.insert("keys".into(), Json::Array(keys));
            }
        } else {
            let pages = page_keys
                .into_iter()
                .map(|keys| {
                    if keys.is_empty() {
                        json!({})
                    } else {
                        json!({ "keys": keys })
                    }
                })
                .collect();
            p.insert("pages".into(), Json::Array(pages));
        }
        out.insert(0, Json::Object(p));
        out
    }

    /// The parts every page shares: knobs, dial, wheels and lighting.
    fn shared(&mut self, doc: &Json) -> Map<String, Json> {
        let mut p = Map::new();
        if let Some(knobs) = first_module(doc, "knobsList") {
            let mut out = Map::new();
            for (field, pos) in [
                ("rotateB", "left"),
                ("rotateG", "middle"),
                ("rotateR", "right"),
            ] {
                let k = &knobs[field];
                if k.is_null() {
                    continue;
                }
                let f = function(k);
                let what = format!("{pos} knob");
                if let Some(turn) = self.turn(f, &f["right"], &f["left"], &what) {
                    out.insert(pos.into(), json!({ "turn": turn }));
                }
            }
            if !out.is_empty() {
                p.insert("knobs".into(), Json::Object(out));
            }
        }
        if let Some(d) = first_module(doc, "dialEncoder") {
            let dial = self.dial(d);
            if !dial.is_empty() {
                p.insert("dial".into(), Json::Object(dial));
            }
        }
        if let Some(r) = first_module(doc, "rollerBlock") {
            let mut out = Map::new();
            for side in ["left", "right"] {
                let w = &r[side];
                let what = format!("{side} wheel");
                // Rolling down is "clockwise".
                if let Some(turn) = self.turn(w, &w["down"], &w["up"], &what) {
                    out.insert(side.into(), json!({ "turn": turn }));
                }
            }
            if !out.is_empty() {
                p.insert("wheels".into(), Json::Object(out));
            }
        }
        if first_module(doc, "sliders5List").is_some_and(|s| {
            s.as_object().is_some_and(|m| {
                m.values()
                    .any(|v| v["btnFunc"].as_str().is_some_and(|f| !f.is_empty()))
            })
        }) {
            self.note("the sliders' settings weren't brought over: set them up again in MisterHUB");
        }
        if let Some(l) = lighting(&doc["deviceLightingEffect"]) {
            p.insert("lighting".into(), l);
        }
        p
    }

    fn dial(&mut self, d: &Json) -> Map<String, Json> {
        let mut out = Map::new();
        let f = function(d);
        if let Some(turn) = self.turn(f, &f["right"], &f["left"], "dial") {
            out.insert("turn".into(), turn);
        }
        if let Some(a) = combo(&d["hotkey"]["key"]) {
            out.insert("press".into(), a);
        }
        let func = f["btnFunc"]
            .as_str()
            .or(d["btnFunc"].as_str())
            .unwrap_or("");
        let screen = match d["lcdDisplayMode"].as_str().unwrap_or("Default") {
            "Clock" => Some(json!("clock")),
            "CPU Usage" => Some(json!("cpu")),
            "GPU Usage" => Some(json!("gpu")),
            "CPU Temperature" => Some(json!("cpu_temp")),
            "GPU Temperature" => Some(json!("gpu_temp")),
            "Image" => self.picture(&d["imageBuffer"], "dial").map(Json::String),
            _ if func == "volume-control" => Some(json!("volume")),
            _ => None,
        };
        if d["imageType"].as_str() == Some("gif") && d["lcdDisplayMode"].as_str() == Some("Image") {
            self.note("the dial's animation came over as a still picture");
        }
        if let Some(s) = screen {
            out.insert("screen".into(), s);
        }
        out
    }

    /// A knob, wheel or dial turn: `cw` and `ccw` are the two directions' settings.
    fn turn(&mut self, f: &Json, cw: &Json, ccw: &Json, what: &str) -> Option<Json> {
        let func = f["btnFunc"].as_str().unwrap_or("");
        let up = |side: &Json| side["dropdownOption"].as_i64() == Some(0);
        match func {
            "" => None,
            "volume-control" => {
                let step = if cw["volumeAction"].as_str() == Some("volume-down") {
                    -2
                } else {
                    2
                };
                Some(json!({ "volume": step }))
            }
            "brightness" => Some(json!({ "hub_brightness": if up(cw) { 5 } else { -5 } })),
            "scroll-up-down" => Some(json!({ "scroll": if up(cw) { -3 } else { 3 } })),
            _ => match (combo(&cw["hotkey"]["key"]), combo(&ccw["hotkey"]["key"])) {
                (Some(c), Some(a)) => Some(json!({ "clockwise": c, "anticlockwise": a })),
                (Some(c), None) => Some(c),
                // Only one direction set: it fires either way, as a single action does.
                (None, Some(a)) => Some(a),
                (None, None) => {
                    self.left_out(what, f);
                    None
                }
            },
        }
    }

    /// The keys of one page; folders on it are added to `folders`.
    fn keys<'j>(&mut self, page: &Page<'j>, folders: &mut Vec<Page<'j>>) -> Vec<Json> {
        let mut out = Vec::new();
        for (i, k) in page.keys.iter().enumerate().take(15) {
            let func = k["btnFunc"].as_str().unwrap_or("");
            let title = k["title"].as_str().unwrap_or("").trim();
            let what = if title.is_empty() {
                format!("key {}", i + 1)
            } else {
                format!("key {} ({title})", i + 1)
            };
            let mut key = Map::new();
            key.insert("key".into(), json!(i));
            // The finished face, title and all, is the best picture; a colour key keeps its text.
            let picture = (k["displayType"].as_str() == Some("image"))
                .then(|| {
                    self.picture(&k["bigImageBuffer"], &format!("{}-key{}", page.tag, i + 1))
                        .or_else(|| {
                            self.picture(&k["imageBuffer"], &format!("{}-key{}", page.tag, i + 1))
                        })
                })
                .flatten();
            match picture {
                Some(path) => {
                    key.insert("image".into(), json!(path));
                }
                None => {
                    if k["enableTitle"].as_bool() != Some(false) && !title.is_empty() {
                        key.insert("label".into(), json!(title));
                    }
                    if let Some(c) = rgb(&k["btnColor"]).filter(|c| c != "#222223") {
                        key.insert("color".into(), json!(c));
                    }
                    if key.contains_key("label")
                        && let Some(c) = rgb(&k["btnTextColor"])
                    {
                        key.insert("text_color".into(), json!(c));
                    }
                }
            }
            let action = match func {
                "next-page" => page.next.map(|n| json!({ "page": n + 1 })),
                "previous-page" => match &page.parent {
                    // Out of a folder: back to its profile, on the page the folder is on.
                    Some((name, Some(n))) if *n > 0 => {
                        Some(json!({ "macro": [{ "profile": name }, { "page": n + 1 }] }))
                    }
                    Some((name, _)) => Some(json!({ "profile": name })),
                    None => page.prev.map(|n| json!({ "page": n + 1 })),
                },
                "new-folder" => {
                    let inside = k["folder"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                    let label = if title.is_empty() {
                        format!("folder {}", i + 1)
                    } else {
                        title.to_owned()
                    };
                    let name = unique(self.names, &format!("{} · {label}", page.name));
                    folders.push(Page {
                        name: name.clone(),
                        keys: inside,
                        index: None,
                        parent: Some((page.name.clone(), page.index)),
                        prev: None,
                        next: None,
                        tag: format!("{}-f{}", page.tag, i + 1),
                    });
                    Some(json!({ "profile": name }))
                }
                "timer" => {
                    let secs = k["countDownSecondDuration"].as_u64().unwrap_or(60);
                    key.insert("show".into(), json!("timer"));
                    Some(json!({ "timer": secs.div_ceil(60).clamp(1, 1440) }))
                }
                _ => self.action(k, func, &what),
            };
            if let Some(a) = action {
                key.insert("action".into(), a);
            }
            if key.len() > 1 {
                out.push(Json::Object(key));
            }
        }
        out
    }

    /// A key's action, for the functions that aren't about pages.
    fn action(&mut self, k: &Json, func: &str, what: &str) -> Option<Json> {
        let blank = |field: &str| k[field].as_str().is_none_or(|s| s.trim().is_empty());
        // Set to open a link, an app or some text, but none chosen: nothing to bring over.
        if func.is_empty()
            || (func == "web-url" && blank("url"))
            || (func == "app-files" && blank("appFilePath"))
            || (func == "text" && blank("content"))
        {
            return None;
        }
        let a = match func {
            "hot-key" if k["hotKeySettingMode"].as_str() == Some("macro") => {
                recorded(&k["hotkeyMacro"]["keys"])
            }
            "multi-tasking" => {
                let mut steps = Vec::new();
                for (n, step) in k["actionList"].as_array().into_iter().flatten().enumerate() {
                    let f = step["action"].as_str().unwrap_or("");
                    let Some(a) = self.action(step, f, what) else {
                        continue;
                    };
                    if n > 0 {
                        steps.push(json!({ "wait": 280 }));
                    }
                    match a.get("macro").and_then(Json::as_array) {
                        Some(inner) => {
                            steps.extend(inner.iter().cloned());
                            // What it holds goes up where it ended.
                            if inner.iter().any(|s| s.get("hold_keys").is_some()) {
                                steps.push(json!({ "let_go": "all" }));
                            }
                        }
                        None => steps.push(a),
                    }
                }
                steps.truncate(MACRO_STEPS);
                (!steps.is_empty()).then(|| json!({ "macro": steps }))
            }
            "text" => k["content"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| json!({ "text": s })),
            "web-url" => k["url"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|u| {
                    let url = if u.contains("://") {
                        u.to_owned()
                    } else {
                        format!("https://{u}")
                    };
                    json!({ "run": ["explorer.exe", url] })
                }),
            "app-files" => {
                let path = k["appFilePath"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                match (k["actionAppMode"].as_str(), path) {
                    (Some("Close"), Some(p)) => program_name(p).map(|app| json!({ "close": app })),
                    (_, Some(p)) if p.to_lowercase().ends_with(".exe") => Some(json!({ "run": p })),
                    (_, Some(p)) => Some(json!({ "run": ["explorer.exe", p] })),
                    (_, None) => None,
                }
            }
            "macro" => {
                let steps: Vec<Json> = k["macro"]
                    .as_str()
                    .unwrap_or("")
                    .split(',')
                    .filter_map(|c| {
                        let names: Vec<Json> = c.split('+').map(|n| json!(n.trim())).collect();
                        combo(&Json::Array(names))
                    })
                    .take(MACRO_STEPS)
                    .collect();
                match steps.len() {
                    0 => None,
                    1 => steps.into_iter().next(),
                    _ => Some(json!({ "macro": steps })),
                }
            }
            "volume-control" => Some(json!({ "media": match k["volumeAction"].as_str() {
                Some("volume-down") => "volume_down",
                Some("volume-off") => "mute",
                _ => "volume_up",
            } })),
            "play-pause" if !blank("appFilePath") => {
                Some(json!({ "sound": k["appFilePath"].as_str().unwrap_or("").trim() }))
            }
            f if f.starts_with("profile") => self.switch(k),
            f if f.starts_with("lighting") => set_lighting(k),
            "play-pause" => Some(json!({ "media": "play_pause" })),
            "scroll-up-down" => Some(
                json!({ "scroll": if k["dropdownOption"].as_i64() == Some(0) { -3 } else { 3 } }),
            ),
            _ => combo(&k["hotkey"]["key"]),
        };
        if a.is_none() {
            self.left_out(what, k);
        }
        a
    }

    /// A key that switches profile. How MasterHUB writes which one isn't documented, so any of
    /// the key's fields about a profile will do, by the profile's name or number.
    fn switch(&self, k: &Json) -> Option<Json> {
        let said = k
            .as_object()?
            .iter()
            .filter(|(f, _)| f.to_lowercase().contains("profile"))
            .flat_map(|(_, v)| match v {
                Json::Object(m) => ["id", "value", "label", "name", "profileName"]
                    .iter()
                    .filter_map(|f| m.get(*f))
                    .collect(),
                v => vec![v],
            });
        for v in said {
            let to = self.switches.iter().find(|s| match v {
                Json::Number(n) => s.id.is_some() && n.as_u64() == s.id,
                Json::String(t) => {
                    t.trim() == s.was || s.id.is_some_and(|id| t.trim() == id.to_string())
                }
                _ => false,
            });
            if let Some(s) = to {
                return Some(json!({ "profile": s.name }));
            }
        }
        None
    }

    fn left_out(&mut self, what: &str, f: &Json) {
        let func = f["btnFunc"].as_str().or(f["action"].as_str()).unwrap_or("");
        if func.is_empty() {
            return;
        }
        let kind = match func.split('-').next().unwrap_or("") {
            _ if func.starts_with("discord") => "a Discord action",
            _ if func.starts_with("streamlabs") => "a Streamlabs action",
            _ if func.starts_with("keypad-")
                || func.starts_with("record-")
                || func.contains("scene") =>
            {
                "an OBS action"
            }
            "lighting" => "a lighting effect switch",
            "profile" => "a profile switch",
            _ => "something MisterHUB doesn't do yet",
        };
        let name = f["btnName"]
            .as_str()
            .or(f["title"].as_str())
            .unwrap_or(func);
        self.note(&format!(
            "{what} was left empty: \u{201c}{name}\u{201d} is {kind}"
        ));
    }

    fn note(&mut self, n: &str) {
        if !self.notes.iter().any(|x| x == n) {
            self.notes.push(n.to_owned());
        }
    }

    /// Writes a picture MasterHUB stored as `{ "type": "Buffer", "data": [...] }` and gives
    /// its path as the config should hold it.
    fn picture(&mut self, buf: &Json, file: &str) -> Option<String> {
        let data: Vec<u8> = buf["data"]
            .as_array()?
            .iter()
            .map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok()))
            .collect::<Option<_>>()?;
        // A JPEG (what MasterHUB stores) or a PNG; anything else isn't a picture we draw.
        let ext = match data.get(..4)? {
            [0xFF, 0xD8, ..] => "jpg",
            [0x89, b'P', b'N', b'G'] => "png",
            _ => return None,
        };
        if self.images.is_none() {
            match image_folder(self.config_dir, &self.base) {
                Ok(f) => self.images = Some(f),
                Err(e) => {
                    log!("import: {e:#}");
                    return None;
                }
            }
        }
        let (dir, rel) = self.images.as_ref()?;
        let name = format!("{file}.{ext}");
        match std::fs::write(dir.join(&name), &data) {
            Ok(()) => Some(format!("{rel}/{name}")),
            Err(e) => {
                log!("import: writing {name}: {e}");
                None
            }
        }
    }
}

/// The picture folders made for the last import, which go again if it isn't wanted after all.
static MADE: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// The import on offer is wanted (`keep`), or its pictures can go. Also said before the next one.
pub fn settle_import(keep: bool) {
    let made = std::mem::take(&mut *MADE.lock().unwrap_or_else(|e| e.into_inner()));
    for dir in made.iter().filter(|_| !keep) {
        if let Err(e) = std::fs::remove_dir_all(dir) {
            crate::log!("removing {}: {e}", dir.display());
        }
    }
}

/// A new folder for imported pictures, `imported\<name>` beside the config: (where it is, and
/// how the config names it).
pub fn image_folder(config_dir: &Path, name: &str) -> anyhow::Result<(PathBuf, String)> {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let root = config_dir.join("imported");
    let mut n = 1;
    loop {
        let folder = if n == 1 {
            slug.clone()
        } else {
            format!("{slug}-{n}")
        };
        let dir = root.join(&folder);
        if !dir.exists() {
            std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
            (MADE.lock().unwrap_or_else(|e| e.into_inner())).push(dir.clone());
            return Ok((dir, format!("imported/{folder}")));
        }
        n += 1;
    }
}

/// The function in use on a knob or the dial: its list entry, or the knob itself.
fn function(k: &Json) -> &Json {
    let i = k["functionIndex"].as_u64().unwrap_or(0) as usize;
    match k["functionList"].get(i) {
        Some(f) if f.is_object() => f,
        _ => k,
    }
}

/// `{r, g, b}` as `#RRGGBB`.
fn rgb(c: &Json) -> Option<String> {
    let part = |k: &str| c[k].as_u64().and_then(|v| u8::try_from(v).ok());
    Some(format!(
        "#{:02X}{:02X}{:02X}",
        part("r")?,
        part("g")?,
        part("b")?
    ))
}

const EFFECTS: [&str; 10] = [
    "off",
    "static",
    "breathing",
    "strobe",
    "spring",
    "cycling",
    "random",
    "wave",
    "water",
    "rainbow",
];

/// An effect as MasterHUB writes one: its number, colour and brightness.
fn effect(v: &Json) -> Option<Map<String, Json>> {
    let effect = match &v["effect"] {
        Json::String(s) => s.parse::<usize>().ok(),
        Json::Number(n) => n.as_u64().map(|n| n as usize),
        _ => None,
    }?;
    let mut m = Map::new();
    m.insert("effect".into(), json!(EFFECTS.get(effect)?));
    if let Some(c) = v["color"]
        .as_str()
        .filter(|c| c.len() == 7 && c.starts_with('#'))
    {
        m.insert("color".into(), json!(c.to_uppercase()));
    }
    if let Some(b) = v["brightness"].as_u64().filter(|b| *b <= 100) {
        m.insert("brightness".into(), json!(b));
    }
    Some(m)
}

/// A key that changes the lighting, where its fields read as an effect: on the key itself, or
/// in a part of it about lighting.
fn set_lighting(k: &Json) -> Option<Json> {
    let parts = k
        .as_object()?
        .iter()
        .filter(|(f, _)| f.to_lowercase().contains("light"))
        .flat_map(|(_, v)| [v, &v["wholeDevice"]]);
    std::iter::once(k)
        .chain(parts)
        .find_map(effect)
        .map(|m| json!({ "lighting": m }))
}

/// The program a path names, without its folder and `.exe`: `spotify`. Also for a shortcut,
/// which is called what the app is.
pub fn program_name(path: &str) -> Option<String> {
    let file = path.trim().trim_matches('"').rsplit(['\\', '/']).next()?;
    let (stem, ext) = file.rsplit_once('.')?;
    let program = ["exe", "lnk"].iter().any(|e| ext.eq_ignore_ascii_case(e));
    (program && !stem.trim().is_empty()).then(|| stem.trim().to_owned())
}

/// The lighting: one setting for every module, or one for the base and one for the knobs.
fn lighting(l: &Json) -> Option<Json> {
    let one = effect;
    if l["currentLightingEffectDevice"].as_str() != Some("single") {
        return one(&l["wholeDevice"]).map(Json::Object);
    }
    let mut out = Map::new();
    for (field, kind) in [("basex64", "base"), ("m003", "knobs")] {
        if let Some(m) = first_module(l, field).and_then(one) {
            out.insert(kind.into(), Json::Object(m));
        }
    }
    (!out.is_empty()).then_some(Json::Object(out))
}

/// A key combination as MasterHUB names keys (nut.js names), as an action: a shortcut, or a
/// media action for the media keys.
fn combo(names: &Json) -> Option<Json> {
    let names: Vec<&str> = names.as_array()?.iter().filter_map(Json::as_str).collect();
    if let [one] = names.as_slice()
        && let Some(m) = media(one)
    {
        return Some(json!({ "media": m }));
    }
    let parts: Vec<String> = names.iter().map(|n| key_name(n)).collect::<Option<_>>()?;
    shortcut(parts)
}

fn shortcut(mut parts: Vec<String>) -> Option<Json> {
    if parts.is_empty() {
        return None;
    }
    // Modifiers first, as people write them; each key once.
    let rank = |p: &String| {
        ["ctrl", "shift", "alt", "win"]
            .iter()
            .position(|m| m == p)
            .unwrap_or(4)
    };
    parts.sort_by_key(rank);
    parts.dedup();
    let combo = parts.join("+");
    parse_combo(&combo).ok()?;
    Some(json!({ "keys": combo }))
}

fn media(name: &str) -> Option<&'static str> {
    Some(match name {
        "AudioMute" => "mute",
        "AudioVolDown" => "volume_down",
        "AudioVolUp" => "volume_up",
        "AudioPlayPause" | "AudioPlay" | "AudioPause" => "play_pause",
        "AudioStop" => "stop",
        "AudioPrev" | "AudioRewind" => "previous",
        "AudioNext" | "AudioForward" => "next",
        _ => return None,
    })
}

/// A MasterHUB key name as ours.
fn key_name(name: &str) -> Option<String> {
    let n = name.trim();
    let up = n.to_ascii_uppercase();
    let named = match up.as_str() {
        "CONTROL" | "CTRL" | "LEFTCONTROL" | "RIGHTCONTROL" | "CONTROLLEFT" | "CONTROLRIGHT" => {
            "ctrl"
        }
        "SHIFT" | "LEFTSHIFT" | "RIGHTSHIFT" | "SHIFTLEFT" | "SHIFTRIGHT" | "RIGHT SHIFT" => {
            "shift"
        }
        "ALT" | "LEFTALT" | "RIGHTALT" | "ALTLEFT" | "ALTRIGHT" => "alt",
        "META" | "WIN" | "WINDOWS" | "SUPER" | "LEFTSUPER" | "RIGHTSUPER" | "SUPERRIGHT" => "win",
        "ESCAPE" | "ESC" => "esc",
        "TAB" => "tab",
        "SPACE" | "" => "space",
        "RETURN" | "ENTER" => "enter",
        "BACKSPACE" => "backspace",
        "DELETE" => "delete",
        "INSERT" => "insert",
        "HOME" => "home",
        "END" => "end",
        "PAGEUP" | "PAGE UP" => "pageup",
        "PAGEDOWN" | "PAGE DOWN" => "pagedown",
        "LEFT" | "ARROWLEFT" => "left",
        "RIGHT" | "ARROWRIGHT" => "right",
        "UP" | "ARROWUP" => "up",
        "DOWN" | "ARROWDOWN" => "down",
        "PRINT" | "PRINTSCREEN" => "printscreen",
        "PAUSE" => "pause",
        "CAPSLOCK" => "capslock",
        "NUMLOCK" => "numlock",
        "SCROLLLOCK" => "scrolllock",
        "+" | "ADD" => "plus",
        "SUBTRACT" | "MINUS" => "-",
        "MULTIPLY" => "*",
        "DIVIDE" => "/",
        "DECIMAL" | "PERIOD" => ".",
        "EQUAL" => "=",
        "GRAVE" | "TILDE" | "~" | "BACKQUOTE" => "`",
        "{" | "LEFTBRACKET" | "BRACKETLEFT" => "[",
        "}" | "RIGHTBRACKET" | "BRACKETRIGHT" => "]",
        "BACKSLASH" | "|" => "\\",
        "SEMICOLON" | ":" => ";",
        "QUOTE" | "\"" => "'",
        "COMMA" | "<" => ",",
        ">" => ".",
        "SLASH" | "?" => "/",
        "_" => "-",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.to_owned());
    }
    if n == " " {
        return Some("space".into());
    }
    if let Some(d) = up.strip_prefix("NUMPAD") {
        return d
            .parse::<u8>()
            .ok()
            .filter(|d| *d <= 9)
            .map(|d| format!("num{d}"));
    }
    if let Some(rest) = up.strip_prefix("KEY").or_else(|| up.strip_prefix("DIGIT"))
        && rest.len() == 1
    {
        return Some(rest.to_lowercase());
    }
    if let Some(d) = up.strip_prefix("NUM")
        && d.len() == 1
    {
        return Some(d.into());
    }
    if up.len() >= 2
        && up.starts_with('F')
        && up[1..].parse::<u8>().is_ok_and(|f| (1..=24).contains(&f))
    {
        return Some(up.to_lowercase());
    }
    let mut chars = n.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !c.is_control() => Some(c.to_lowercase().to_string()),
        _ => None,
    }
}

/// nut.js key numbers, as MasterHUB records them in a press-and-release macro.
fn nut_key(code: u64) -> Option<String> {
    let s = match code {
        0 => "space",
        1 => "esc",
        2 => "tab",
        3 | 5 => "alt",
        4 | 6 => "ctrl",
        7 | 9 => "shift",
        8 | 10 => "win",
        11..=34 => return Some(format!("f{}", code - 10)),
        35..=44 => return Some((code - 35).to_string()),
        45..=70 => return Some(char::from(b'a' + (code - 45) as u8).to_string()),
        71 => "`",
        72 => "-",
        73 => "=",
        74 => "backspace",
        75 => "[",
        76 => "]",
        77 => "\\",
        78 => ";",
        79 => "'",
        80 | 101 => "enter",
        81 => ",",
        82 | 100 => ".",
        83 | 99 => "/",
        84 => "left",
        85 => "up",
        86 => "right",
        87 => "down",
        88 => "printscreen",
        89 => "pause",
        90 => "insert",
        91 => "delete",
        92 => "home",
        93 => "end",
        94 => "pageup",
        95 => "pagedown",
        96 => "plus",
        97 => "-",
        98 => "*",
        102..=111 => return Some(format!("num{}", code - 102)),
        112 => "capslock",
        113 => "scrolllock",
        114 => "numlock",
        _ => return None,
    };
    Some(s.to_owned())
}

/// A recorded macro (presses, releases and pauses) as ours.
fn recorded(steps: &Json) -> Option<Json> {
    let mut events = Vec::new();
    let mut at = 0;
    for s in steps.as_array()? {
        let key = s["code"]
            .as_u64()
            .and_then(nut_key)
            .or_else(|| s["name"].as_str().and_then(key_name))
            .filter(|k| parse_combo(k).is_ok());
        if let (Some(key), Some(what @ ("Press" | "Release"))) = (key, s["action"].as_str()) {
            events.push((key, what == "Press", at));
        }
        // MasterHUB waits this long (in milliseconds) after the step.
        at += s["seconds"].as_u64().unwrap_or(0).min(WAIT_MAX_MS.into());
    }
    let mut out = as_steps(&events, false, true);
    out.truncate(MACRO_STEPS);
    match out.len() {
        0 => None,
        1 => out.pop(),
        _ => Some(json!({ "macro": out })),
    }
}

/// A key held this long is held on purpose, not just pressed.
const HELD_MS: u64 = 500;
/// Ctrl and the like, held for another key, are held a while by anyone who takes their time.
const HELD_FOR_ANOTHER_MS: u64 = 1500;

/// A key pressed while recording: when, as the number of the event and in milliseconds.
struct Pressed<'a> {
    key: &'a str,
    down: usize,
    at: u64,
    up: usize,
    until: u64,
}

impl Pressed<'_> {
    fn modifier(&self) -> bool {
        MODIFIERS.contains(&self.key)
    }

    /// Whether `other` counts as pressed with this one held down. Letters overlap when they're
    /// typed fast, so for them it's only what is let go before they are.
    fn covers(&self, other: &Self) -> bool {
        self.down < other.down && other.down < self.up && (self.modifier() || other.up < self.up)
    }
}

const MODIFIERS: [&str; 4] = ["ctrl", "shift", "alt", "win"];

/// Keys going down (`true`) and up at a time in milliseconds, as the steps of a macro. Keys held
/// for one other make a shortcut; one held for several, or for long, is held by a step of its
/// own. `game` presses them as game hotkeys; without `pauses`, only how long a key was held
/// counts. Settings' recorder does the same (`stepsFrom` in app.js), and
/// tests/settings/recorded.json checks both.
fn as_steps(events: &[(String, bool, u64)], game: bool, pauses: bool) -> Vec<Json> {
    let end = events.last().map_or(0, |e| e.2);
    let mut pressed: Vec<Pressed> = Vec::new();
    for (n, (key, down, at)) in events.iter().enumerate() {
        let open = pressed
            .iter_mut()
            .find(|p| p.key == key && p.up == usize::MAX);
        match (open, down) {
            (Some(p), false) => (p.up, p.until) = (n, *at),
            (None, true) => pressed.push(Pressed {
                key,
                down: n,
                at: *at,
                up: usize::MAX,
                until: end,
            }),
            _ => {}
        }
    }
    let covers = |p: &Pressed, q: &Pressed| p.covers(q);
    // Those pressed for themselves, not to go with another.
    let own = |p: &Pressed| !pressed.iter().any(|q| covers(p, q));
    // Those held for long, which is then part of what they do.
    let long = |p: &Pressed| {
        let slow = p.modifier() && !own(p);
        p.until - p.at >= if slow { HELD_FOR_ANOTHER_MS } else { HELD_MS }
    };
    // Let go long before the key it was held for is, so that's only held with it until then.
    let before = |p: &Pressed| {
        pressed
            .iter()
            .any(|q| covers(p, q) && long(q) && p.until + HELD_MS <= q.until)
    };
    let held = |p: &Pressed| {
        let several = || pressed.iter().filter(|q| covers(p, q) && own(q)).count() > 1;
        long(p) || before(p) || several()
    };
    // Whether how long things take counts at event `n`.
    let timed = |n: usize| pauses || pressed.iter().any(|p| p.down < n && n <= p.up && long(p));

    let mut out: Vec<Json> = Vec::new();
    let mut holding: Vec<&str> = Vec::new();
    // When the last step was over.
    let mut since: Option<u64> = None;
    let wait = |out: &mut Vec<Json>, since: Option<u64>, at: u64| {
        let ms = (at.saturating_sub(since.unwrap_or(at)) + 5) / 10 * 10;
        if ms >= 20 {
            out.push(json!({ "wait": ms.min(WAIT_MAX_MS.into()) }));
        }
    };
    let hold = |out: &mut Vec<Json>, keys: &str| {
        if let Some(last) = out.last_mut().filter(|s| s.get("hold_keys").is_some()) {
            *last = json!({ "hold_keys": in_order(&format!("{}+{keys}", last["hold_keys"].as_str().unwrap_or(""))) });
        } else {
            out.push(json!({ "hold_keys": in_order(keys) }));
        }
    };
    // How much of `out` is worth keeping: not what only lets go or waits at the end.
    let mut kept = 0;
    for n in 0..events.len() {
        if let Some(p) = pressed.iter().find(|p| p.down == n) {
            let (own, held) = (own(p), held(p));
            if !own && !held {
                continue;
            }
            if timed(n) {
                wait(&mut out, since, p.at);
            }
            let mut keys: Vec<&str> = Vec::new();
            if own || long(p) {
                let with = pressed.iter().filter(|q| covers(q, p));
                keys.extend(with.map(|q| q.key).filter(|k| !holding.contains(k)));
            }
            keys.push(p.key);
            let keys = keys.join("+");
            if held {
                hold(&mut out, &keys);
                holding.extend(
                    keys.split('+')
                        .filter_map(|k| pressed.iter().map(|q| q.key).find(|q| *q == k)),
                );
                since = Some(p.at + 50);
            } else {
                let kind = if game { "game_keys" } else { "keys" };
                out.push(json!({ kind: in_order(&keys) }));
                since = Some(p.at + if game { 70 } else { 0 });
                kept = out.len();
            }
        } else if let Some(p) = pressed.iter().find(|p| p.up == n && held(p)) {
            if timed(n) {
                wait(&mut out, since, p.until);
            }
            if long(p) {
                kept = out.len();
            }
            // All of them go up, so those still down are held again.
            while out.len() > kept && out.last().is_some_and(|s| s.get("hold_keys").is_some()) {
                out.pop();
            }
            if out.last().is_some_and(|s| s.get("let_go").is_none()) {
                out.push(json!({ "let_go": "all" }));
            }
            let still = |k: &&str| {
                pressed
                    .iter()
                    .any(|q| q.key == *k && q.down < n && q.up > n && held(q))
            };
            holding.retain(still);
            if !holding.is_empty() {
                hold(&mut out, &holding.join("+"));
            }
            since = Some(p.until);
        }
    }
    // Held to the very end.
    if let Some(p) = pressed.iter().rfind(|p| p.up == usize::MAX && long(p)) {
        wait(&mut out, since, p.until);
        kept = out.len();
    }
    out.truncate(kept);
    out
}

/// The keys of `combo`, each once, with Ctrl, Shift, Alt and Windows first, as people write them.
fn in_order(combo: &str) -> String {
    let mut keys: Vec<&str> = Vec::new();
    for k in combo.split('+') {
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    keys.sort_by_key(|k| MODIFIERS.iter().position(|m| m == k).unwrap_or(4));
    keys.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names_and_combos() {
        assert_eq!(
            combo(&json!(["Control", "+"])),
            Some(json!({ "keys": "ctrl+plus" }))
        );
        assert_eq!(
            combo(&json!(["Shift", "Control", "Z"])),
            Some(json!({ "keys": "ctrl+shift+z" }))
        );
        assert_eq!(
            combo(&json!(["Win", "X"])),
            Some(json!({ "keys": "win+x" }))
        );
        assert_eq!(
            combo(&json!(["Shift", "}"])),
            Some(json!({ "keys": "shift+]" }))
        );
        assert_eq!(combo(&json!(["PageUp"])), Some(json!({ "keys": "pageup" })));
        assert_eq!(
            combo(&json!(["AudioNext"])),
            Some(json!({ "media": "next" }))
        );
        assert_eq!(
            combo(&json!(["Print"])),
            Some(json!({ "keys": "printscreen" }))
        );
        assert_eq!(combo(&json!(["NumPad7"])), Some(json!({ "keys": "num7" })));
        assert_eq!(combo(&json!([])), None);
        assert_eq!(combo(&json!(["Hyper"])), None);
    }

    #[test]
    fn recorded_macros_become_chords() {
        let steps = json!([
            { "action": "Press", "code": 4, "name": "Ctrl" },
            { "action": "Press", "code": 47, "name": "C" },
            { "action": "Release", "code": 47, "seconds": 150 },
            { "action": "Release", "code": 4 },
            { "action": "Press", "code": 80 },
            { "action": "Release", "code": 80, "seconds": 20 },
        ]);
        assert_eq!(
            recorded(&steps),
            Some(json!({ "macro": [{ "keys": "ctrl+c" }, { "wait": 150 }, { "keys": "enter" }] }))
        );
    }

    #[test]
    fn what_was_held_while_recording_is_held_again() {
        let step = |what: &str, code: u64| json!({ "action": what, "code": code, "seconds": 100 });
        let (ctrl, w, s) = (4, 67, 63);
        let steps = json!([
            step("Press", ctrl),
            step("Press", w),
            step("Release", w),
            step("Press", s),
            step("Release", s),
            step("Release", ctrl),
        ]);
        assert_eq!(
            recorded(&steps),
            Some(json!({ "macro": [
                { "hold_keys": "ctrl" }, { "wait": 50 }, { "keys": "w" }, { "wait": 200 }, { "keys": "s" }
            ] }))
        );
    }

    #[test]
    fn a_macro_among_several_actions_lets_go_where_it_ended() {
        let step = |what: &str, code: u64| json!({ "action": what, "code": code });
        let held = json!([
            step("Press", 4),
            step("Press", 67),
            step("Release", 67),
            step("Press", 63),
            step("Release", 63),
            step("Release", 4),
        ]);
        let k = json!({ "actionList": [
            { "action": "hot-key", "hotKeySettingMode": "macro", "hotkeyMacro": { "keys": held } },
            { "action": "text", "content": "hi" },
        ] });
        let mut c = Converter {
            config_dir: Path::new("."),
            switches: &[],
            names: &mut HashSet::new(),
            notes: Vec::new(),
            images: None,
            base: String::new(),
        };
        assert_eq!(
            c.action(&k, "multi-tasking", "key 1"),
            Some(json!({ "macro": [
                { "hold_keys": "ctrl" }, { "keys": "w" }, { "keys": "s" }, { "let_go": "all" },
                { "wait": 280 }, { "text": "hi" }
            ] }))
        );
    }

    /// The same as Settings' recorder makes of them (tests/settings/run.js).
    #[test]
    fn recordings_become_the_steps_settings_makes() {
        let cases: Json = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/settings/recorded.json"
        )))
        .unwrap();
        for c in cases.as_array().unwrap() {
            let events: Vec<(String, bool, u64)> = c["events"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    let key = e[0].as_str().unwrap().to_owned();
                    (key, e[1] == 1, e[2].as_u64().unwrap())
                })
                .collect();
            let got = as_steps(&events, c["game"] == true, c["pauses"] != false);
            assert_eq!(json!(got), c["steps"], "{}", c["what"]);
        }
    }

    #[test]
    fn lighting_whole_and_single() {
        let whole = json!({ "currentLightingEffectDevice": "whole",
            "wholeDevice": { "effect": 2, "color": "#743adf", "brightness": 50 } });
        assert_eq!(
            lighting(&whole),
            Some(json!({ "effect": "breathing", "color": "#743ADF", "brightness": 50 }))
        );
        let single = json!({ "currentLightingEffectDevice": "single",
            "basex64": { "MHBS01": { "effect": "1", "color": "#743ADF", "brightness": 50 }, "undefined": { "effect": "1" } },
            "m003": { "MHKB03": { "effect": "9", "brightness": 88 } } });
        assert_eq!(
            lighting(&single),
            Some(json!({
                "base": { "effect": "static", "color": "#743ADF", "brightness": 50 },
                "knobs": { "effect": "rainbow", "brightness": 88 },
            }))
        );
    }

    fn sample() -> Json {
        let key = |f: &str, title: &str, extra: Json| {
            let mut k = json!({ "btnFunc": f, "title": title, "displayType": "color", "enableTitle": true,
                "btnColor": { "r": 46, "g": 23, "b": 74 }, "btnTextColor": { "r": 255, "g": 255, "b": 255 },
                "hotkey": { "key": [], "code": [] } });
            for (n, v) in extra.as_object().unwrap() {
                k[n] = v.clone();
            }
            k
        };
        let mut page1: Vec<Json> = (0..15).map(|_| key("", "", json!({}))).collect();
        page1[0] = key(
            "hot-key",
            "Copy",
            json!({ "hotkey": { "key": ["Control", "C"] } }),
        );
        page1[1] = key("web-url", "Site", json!({ "url": "example.com" }));
        page1[2] = key("timer", "Tea", json!({ "countDownSecondDuration": 150 }));
        page1[3] = key("next-page", "Next", json!({}));
        page1[4] = key("record-start-stop", "Rec", json!({}));
        let mut inside: Vec<Json> = (0..15).map(|_| key("", "", json!({}))).collect();
        inside[0] = key("previous-page", "Back", json!({}));
        page1[5] = key("new-folder", "Apps", json!({ "folder": inside }));
        page1[6] = key(
            "app-files",
            "Pad",
            json!({ "appFilePath": "C:\\Windows\\notepad.exe", "actionAppMode": "Open" }),
        );
        page1[7] = key(
            "multi-tasking",
            "Both",
            json!({ "actionList": [
            { "action": "hot-key", "hotkey": { "key": ["Win", "D"] } },
            { "action": "text", "content": "hi" },
        ] }),
        );
        let mut page2: Vec<Json> = (0..15).map(|_| key("", "", json!({}))).collect();
        page2[0] = key("previous-page", "Back", json!({}));
        let turn = |f: &str, l: Json, r: Json| json!({ "btnFunc": f, "functionIndex": 0, "functionList": [{ "btnFunc": f, "left": l, "right": r }] });
        json!({
            "profileName": "Work",
            "keypad": { "MHKD15X": [page1, page2], "CT99999999999": [[]] },
            "knobsList": { "MHKB03X": {
                "rotateB": turn("volume-control", json!({ "volumeAction": "volume-down" }), json!({ "volumeAction": "volume-up" })),
                "rotateR": turn("hot-key", json!({ "hotkey": { "key": ["Control", "-"] } }), json!({ "hotkey": { "key": ["Control", "+"] } })),
                "rotateG": turn("lighting-effect", json!({}), json!({})),
            } },
            "dialEncoder": { "MHDD01X": { "lcdDisplayMode": "Clock", "hotkey": { "key": ["AudioMute"] },
                "functionIndex": 0, "functionList": [{ "btnFunc": "volume-control",
                    "left": { "volumeAction": "volume-down" }, "right": { "volumeAction": "volume-up" } }] } },
            "rollerBlock": { "MHRR02X": {
                "left": { "btnFunc": "scroll-up-down", "up": { "dropdownOption": 0 }, "down": { "dropdownOption": 1 } },
                "right": { "btnFunc": "hot-key", "up": { "hotkey": { "key": ["PageUp"] } }, "down": { "hotkey": { "key": ["PageDown"] } } },
            } },
            "deviceLightingEffect": { "currentLightingEffectDevice": "whole", "wholeDevice": { "effect": 1, "color": "#112233", "brightness": 40 } },
        })
    }

    #[test]
    fn a_profile_with_pages_and_a_folder() {
        let dir = std::env::temp_dir().join(format!("misterhub-mhz-{}", std::process::id()));
        let mut names: HashSet<String> = ["work".to_owned()].into();
        let mut c = Converter {
            config_dir: &dir,
            names: &mut names,
            switches: &[],
            notes: Vec::new(),
            images: None,
            base: String::new(),
        };
        let out = c.profile("Work 2", &sample());
        let names: Vec<&str> = out.iter().map(|p| p["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Work 2", "Work 2 · Apps"]);
        assert_eq!(out[0]["pages"].as_array().unwrap().len(), 2);
        let keys = out[0]["pages"][0]["keys"].as_array().unwrap();
        let by = |i: u64| keys.iter().find(|k| k["key"] == i).unwrap();
        assert_eq!(by(0)["action"], json!({ "keys": "ctrl+c" }));
        assert_eq!(by(0)["label"], "Copy");
        assert_eq!(by(0)["color"], "#2E174A");
        assert_eq!(
            by(1)["action"],
            json!({ "run": ["explorer.exe", "https://example.com"] })
        );
        assert_eq!(by(2)["action"], json!({ "timer": 3 }));
        assert_eq!(by(2)["show"], "timer");
        assert_eq!(by(3)["action"], json!({ "page": 2 }));
        assert!(by(4).get("action").is_none());
        assert_eq!(by(5)["action"], json!({ "profile": "Work 2 · Apps" }));
        assert_eq!(
            by(6)["action"],
            json!({ "run": "C:\\Windows\\notepad.exe" })
        );
        assert_eq!(
            by(7)["action"],
            json!({ "macro": [{ "keys": "win+d" }, { "wait": 280 }, { "text": "hi" }] })
        );
        assert_eq!(
            out[0]["pages"][1]["keys"][0]["action"],
            json!({ "page": 1 })
        );
        assert_eq!(out[1]["keys"][0]["action"], json!({ "profile": "Work 2" }));
        // Knobs, dial, wheels and lighting on every page.
        for p in &out {
            assert_eq!(p["knobs"]["left"]["turn"], json!({ "volume": 2 }));
            assert_eq!(
                p["knobs"]["right"]["turn"],
                json!({ "clockwise": { "keys": "ctrl+plus" }, "anticlockwise": { "keys": "ctrl+-" } })
            );
            assert!(p["knobs"].get("middle").is_none());
            assert_eq!(
                p["dial"],
                json!({ "turn": { "volume": 2 }, "press": { "media": "mute" }, "screen": "clock" })
            );
            assert_eq!(p["wheels"]["left"]["turn"], json!({ "scroll": 3 }));
            assert_eq!(
                p["wheels"]["right"]["turn"],
                json!({ "clockwise": { "keys": "pagedown" }, "anticlockwise": { "keys": "pageup" } })
            );
            assert_eq!(
                p["lighting"],
                json!({ "effect": "static", "color": "#112233", "brightness": 40 })
            );
        }
        assert!(
            c.notes
                .iter()
                .any(|n| n.contains("key 5 (Rec)") && n.contains("OBS")),
            "{:?}",
            c.notes
        );
        assert!(
            c.notes.iter().any(|n| n.contains("middle knob")),
            "{:?}",
            c.notes
        );
        // What comes out is a config MisterHUB reads.
        let doc = json!({ "profiles": out });
        let (text, _) = crate::settings::doc::apply("", &doc).unwrap();
        crate::config::Config::parse(&text).unwrap();
    }

    #[test]
    fn keys_that_close_play_switch_and_light() {
        let key = |f: &str, extra: Json| {
            let mut k = json!({ "btnFunc": f, "title": "", "enableTitle": true });
            for (n, v) in extra.as_object().unwrap() {
                k[n] = v.clone();
            }
            k
        };
        let page = json!([
            key(
                "app-files",
                json!({ "appFilePath": "C:\\Apps\\Spotify.exe", "actionAppMode": "Close" })
            ),
            key("play-pause", json!({ "appFilePath": "C:\\s\\ding.mp3" })),
            key("profile-switch", json!({ "profileId": 7 })),
            key(
                "profile-switch",
                json!({ "selectProfile": { "label": "Games" } })
            ),
            key("profile-switch", json!({ "profileId": 99 })),
            key(
                "lighting-effect",
                json!({ "lightingEffect": { "effect": 2, "color": "#ff0000", "brightness": 40 } })
            ),
            key("play-pause", json!({ "appFilePath": "" })),
        ]);
        let dir = std::env::temp_dir();
        let source = |name: &str, id, doc| Source {
            name: name.into(),
            id: Some(id),
            doc,
        };
        let out = convert_all(
            vec![
                source("Work", 3, json!({ "keypad": { "MHKD1": [page] } })),
                source("Games", 7, json!({})),
            ],
            &dir,
            &["games".to_owned()],
        );
        let keys = out.profiles[0]["keys"].as_array().unwrap();
        let action = |i: u64| {
            keys.iter()
                .find(|k| k["key"] == i)
                .map(|k| k["action"].clone())
        };
        assert_eq!(action(0), Some(json!({ "close": "Spotify" })));
        assert_eq!(action(1), Some(json!({ "sound": "C:\\s\\ding.mp3" })));
        // By number and by name, to what the profile is called here.
        assert_eq!(action(2), Some(json!({ "profile": "Games 2" })));
        assert_eq!(action(3), Some(json!({ "profile": "Games 2" })));
        assert_eq!(action(4), None);
        assert!(
            out.notes.iter().any(|n| n.contains("a profile switch")),
            "{:?}",
            out.notes
        );
        assert_eq!(
            action(5),
            Some(json!({ "lighting": {
                "effect": "breathing", "color": "#FF0000", "brightness": 40
            } }))
        );
        assert_eq!(action(6), Some(json!({ "media": "play_pause" })));
        let (text, _) =
            crate::settings::doc::apply("", &json!({ "profiles": out.profiles })).unwrap();
        crate::config::Config::parse(&text).unwrap();
    }

    /// The profiles MasterHUB keeps on this PC, when asked for (`MISTERHUB_MHZ_APP=1`).
    #[test]
    fn this_pcs_masterhub_profiles() {
        if std::env::var_os("MISTERHUB_MHZ_APP").is_none() {
            return;
        }
        let dir = app_folder().expect("MasterHUB's folder");
        let out = std::env::temp_dir().join(format!("misterhub-mhz-app-{}", std::process::id()));
        let got = from_app(&dir, &out, &[]).unwrap();
        let doc = json!({ "profiles": got.profiles });
        let (text, _) = crate::settings::doc::apply("", &doc).unwrap();
        crate::config::Config::parse(&text).unwrap();
        eprintln!("notes {:#?}\n{text}", got.notes);
    }

    /// The two profiles that come with MasterHUB, if they are where the static analysis put
    /// them (they are not part of this repository).
    #[test]
    fn masterhubs_own_profiles() {
        let Some(dir) = std::env::var_os("MISTERHUB_MHZ_SAMPLES").map(PathBuf::from) else {
            return;
        };
        let out = std::env::temp_dir().join(format!("misterhub-mhz-real-{}", std::process::id()));
        for f in std::fs::read_dir(&dir).unwrap().flatten() {
            if f.path().extension().is_some_and(|e| e == "mhz") {
                let got = from_mhz(&f.path(), &out, &[]).unwrap();
                assert!(!got.profiles.is_empty());
                let doc = json!({ "profiles": got.profiles });
                let (text, _) = crate::settings::doc::apply("", &doc).unwrap();
                let cfg = crate::config::Config::parse(&text).unwrap();
                eprintln!(
                    "{}: {} profiles, notes {:#?}",
                    f.path().display(),
                    cfg.profiles.len(),
                    got.notes
                );
                eprintln!("{text}");
            }
        }
    }
}
