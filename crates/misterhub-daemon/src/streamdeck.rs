//! Bringing profiles over from Elgato's Stream Deck app: its exported `.streamDeckProfile`
//! files.
//!
//! Such a file is a zip of one `<id>.sdProfile` folder. In the format of Stream Deck 6 and
//! later its `manifest.json` names the profile and lists its pages, and each page is a folder
//! under `Profiles\` with a `manifest.json` of its own: keys by `"column,row"`, each with the
//! action's id, its settings and its looks ("states": title, title colour and place, picture
//! under `Images\`). Earlier versions keep the keys in the profile's own `manifest.json`, with
//! each key's picture in a `"column,row"` folder.
//!
//! The 15-key Stream Deck has the keypad's 5 × 3 keys; keys outside those are left out. Built-in
//! actions with a MisterHUB match come over (shortcuts, text, websites, programs, media keys,
//! pages, folders and multi-actions); plugin actions and the rest are listed as left out. A
//! folder becomes a profile of its own whose Back key returns to the profile it opened from.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde_json::{Map, Value as Json, json};

use crate::actions::parse_combo;
use crate::config::{MACRO_STEPS, MAX_PAGES, WAIT_MAX_MS};
use crate::log;
use crate::mhz::{Imported, image_folder};

const COLS: u64 = 5;
const ROWS: u64 = 3;
/// What's read of one file in the zip, and of all of them: a profile is a few megabytes.
const FILE_MAX: u64 = 8 << 20;
const ALL_MAX: u64 = 64 << 20;

/// The profile in a `.streamDeckProfile` file, named `name` if given. Keys with the actions of
/// `plugins` (their UUIDs) keep them; other plugins' are left out.
pub fn from_file(
    path: &Path,
    config_dir: &Path,
    taken: &[String],
    name: Option<&str>,
    plugins: &HashSet<String>,
) -> anyhow::Result<Imported> {
    let file = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut zip = zip::ZipArchive::new(file).context("this isn't a Stream Deck profile file")?;
    let mut files = BTreeMap::new();
    let mut total = 0;
    for i in 0..zip.len().min(10_000) {
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() || entry.size() > FILE_MAX {
            continue;
        }
        // Zip names use '/', but some tools write '\'.
        // Only to find files by: nothing is written under these names.
        let Ok(name) = entry.name().map(|n| n.replace('\\', "/")) else {
            continue;
        };
        // The size a zip states isn't trusted: what's read counts.
        let mut data = Vec::new();
        if (&mut entry)
            .take(FILE_MAX + 1)
            .read_to_end(&mut data)
            .is_err()
            || data.len() as u64 > FILE_MAX
        {
            continue;
        }
        total += data.len() as u64;
        if total > ALL_MAX {
            bail!(
                "{} is too large to be a Stream Deck profile",
                path.display()
            );
        }
        files.insert(name, data);
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Stream Deck");
    convert(&files, stem, config_dir, taken, name, plugins)
}

/// One page of keys: where its manifest is, and its folder (for pictures).
struct PageDoc {
    dir: String,
    doc: Json,
}

fn convert(
    files: &BTreeMap<String, Vec<u8>>,
    stem: &str,
    config_dir: &Path,
    taken: &[String],
    name: Option<&str>,
    plugins: &HashSet<String>,
) -> anyhow::Result<Imported> {
    let json_of = |name: &str| serde_json::from_slice::<Json>(files.get(name)?).ok();
    // The profile's own manifest: the one nearest the top.
    let top_name = files
        .keys()
        .filter(|n| n.ends_with("manifest.json"))
        .min_by_key(|n| n.matches('/').count())
        .context("there is no Stream Deck profile in this file")?
        .clone();
    let top = json_of(&top_name).context("the profile's manifest.json can't be read")?;
    let top_dir = top_name.trim_end_matches("manifest.json").to_owned();
    let name = name
        .or(top["Name"].as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(stem)
        .trim()
        .to_owned();

    // Every page in the file, by its folder's name.
    let mut pages: BTreeMap<String, PageDoc> = BTreeMap::new();
    for f in files.keys() {
        let Some(rest) = f.strip_prefix(&format!("{top_dir}Profiles/")) else {
            continue;
        };
        let Some(id) = rest.strip_suffix("/manifest.json") else {
            continue;
        };
        if id.contains('/') {
            continue;
        }
        if let Some(doc) = json_of(f) {
            let dir = format!("{top_dir}Profiles/{id}/");
            pages.insert(id.to_owned(), PageDoc { dir, doc });
        }
    }

    let mut names: HashSet<String> = taken.iter().map(|s| s.to_lowercase()).collect();
    let mut conv = Converter {
        files,
        config_dir,
        names: &mut names,
        notes: Vec::new(),
        images: None,
        base: String::new(),
        pages: &pages,
        done: HashSet::new(),
        out: Vec::new(),
        plugins,
        settings: Vec::new(),
    };
    let main = conv.unique(&name);
    conv.base = main.clone();

    let mut keypad_pages = Vec::new();
    if top.get("Actions").is_some() {
        // Before Stream Deck 6: the keys are in the profile's own manifest.
        keypad_pages.push(PageDoc {
            dir: top_dir.clone(),
            doc: top.clone(),
        });
    } else {
        // In the profile's order where it lists them, else as they are in the file; folders
        // (pages only a folder key opens) aren't pages of their own.
        let listed: Vec<&str> = top["Pages"]["Pages"]
            .as_array()
            .map(|a| a.iter().filter_map(Json::as_str).collect())
            .unwrap_or_default();
        let opened = folder_targets(&pages);
        let mut order: Vec<&String> = listed
            .iter()
            .filter_map(|id| pages.keys().find(|k| same_page(k, id)))
            .collect();
        if order.is_empty() {
            order = pages
                .keys()
                .filter(|k| !opened.iter().any(|o| same_page(k, o)))
                .collect();
        }
        for id in order {
            conv.done.insert(id.clone());
            keypad_pages.push(PageDoc {
                dir: pages[id].dir.clone(),
                doc: pages[id].doc.clone(),
            });
        }
    }
    if keypad_pages.is_empty() {
        bail!("there are no keys in this Stream Deck profile");
    }
    if keypad_pages.len() > MAX_PAGES {
        conv.note(&format!(
            "only the first {MAX_PAGES} pages came over (MisterHUB has {MAX_PAGES} at most)"
        ));
        keypad_pages.truncate(MAX_PAGES);
    }

    let mut page_keys = Vec::new();
    for (i, page) in keypad_pages.iter().enumerate() {
        let keys = conv.keys(page, &format!("p{}", i + 1), &main, None);
        page_keys.push(keys);
    }
    let mut p = Map::new();
    p.insert("name".into(), json!(main));
    conv.dials(&keypad_pages[0], &mut p);
    if keypad_pages[1..]
        .iter()
        .any(|page| !encoders(&page.doc).is_empty())
    {
        conv.note("only the first page's Stream Deck + dials came over");
    }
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
    let mut profiles = vec![Json::Object(p)];
    profiles.append(&mut conv.out);
    let notes = conv
        .notes
        .into_iter()
        .map(|n| format!("{name}: {n}"))
        .collect();
    // The profile's id is its folder's name.
    let ids = top_dir
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .and_then(|d| d.strip_suffix(".sdProfile"))
        .map(|id| (id.to_owned(), main))
        .into_iter()
        .collect();
    Ok(Imported {
        profiles,
        notes,
        ids,
        plugin_settings: conv.settings,
    })
}

/// The pages folder keys open, by the ids their settings name.
fn folder_targets(pages: &BTreeMap<String, PageDoc>) -> Vec<String> {
    let mut out = Vec::new();
    for p in pages.values() {
        for a in actions_of(&p.doc).values() {
            if a["UUID"].as_str() == Some(OPEN_FOLDER)
                && let Some(id) = a["Settings"]["ProfileUUID"].as_str()
            {
                out.push(id.to_owned());
            }
        }
    }
    out
}

/// A page's keys by `"column,row"`.
fn actions_of(doc: &Json) -> Map<String, Json> {
    let found = doc["Controllers"]
        .as_array()
        .and_then(|cs| {
            cs.iter()
                .find(|c| c["Type"].as_str().is_none_or(|t| t == "Keypad"))
        })
        .map(|c| &c["Actions"])
        .unwrap_or(&doc["Actions"]);
    found.as_object().cloned().unwrap_or_default()
}

/// A page's Stream Deck + dials by `"column,row"`.
fn encoders(doc: &Json) -> Map<String, Json> {
    doc["Controllers"]
        .as_array()
        .and_then(|cs| cs.iter().find(|c| c["Type"].as_str() == Some("Encoder")))
        .and_then(|c| c["Actions"].as_object())
        .cloned()
        .unwrap_or_default()
}

/// Whether a page's folder name is the page `id` a manifest names. Stream Deck names the
/// folders after the ids, either as written or packed into base 32.
fn same_page(folder: &str, id: &str) -> bool {
    let plain = |s: &str| s.replace('-', "").to_ascii_uppercase();
    if plain(folder) == plain(id) {
        return true;
    }
    let Some(bytes) = uuid_bytes(id) else {
        return false;
    };
    [
        "0123456789ABCDEFGHIJKLMNOPQRSTUV",
        "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567",
    ]
    .iter()
    .any(|alphabet| base32(&bytes, alphabet).eq_ignore_ascii_case(folder))
}

fn uuid_bytes(id: &str) -> Option<[u8; 16]> {
    let hex: String = id.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn base32(bytes: &[u8], alphabet: &str) -> String {
    let alphabet = alphabet.as_bytes();
    let mut out = String::new();
    let (mut acc, mut bits) = (0u32, 0);
    for &b in bytes {
        acc = (acc << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(alphabet[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(alphabet[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

const OPEN_FOLDER: &str = "com.elgato.streamdeck.profile.openchild";
const BACK: &str = "com.elgato.streamdeck.profile.backtoparent";
/// Stands in for the name of a profile until every file is read: see [`link`].
const SWITCH: &str = "stream deck profile ";

struct Converter<'a> {
    files: &'a BTreeMap<String, Vec<u8>>,
    config_dir: &'a Path,
    names: &'a mut HashSet<String>,
    notes: Vec<String>,
    images: Option<(PathBuf, String)>,
    /// The profile's name, to name the pictures' folder.
    base: String,
    pages: &'a BTreeMap<String, PageDoc>,
    /// Pages made already, so a folder opened from two keys comes over once.
    done: HashSet<String>,
    /// The profiles made for folders.
    out: Vec<Json>,
    /// Plugin actions there are plugins for, and the settings of those brought over.
    plugins: &'a HashSet<String>,
    settings: Vec<(String, Json)>,
}

impl Converter<'_> {
    fn unique(&mut self, want: &str) -> String {
        let want = if want.trim().is_empty() {
            "Stream Deck"
        } else {
            want.trim()
        };
        let mut name = want.to_owned();
        let mut n = 2;
        while self.names.contains(&name.to_lowercase()) {
            name = format!("{want} {n}");
            n += 1;
        }
        self.names.insert(name.to_lowercase());
        name
    }

    fn note(&mut self, n: &str) {
        if !self.notes.iter().any(|x| x == n) {
            self.notes.push(n.to_owned());
        }
    }

    /// The keys of one page. `profile` is the profile they end up in, and `parent` the one a
    /// Back key returns to (for a folder).
    fn keys(
        &mut self,
        page: &PageDoc,
        tag: &str,
        profile: &str,
        parent: Option<&str>,
    ) -> Vec<Json> {
        let mut out = Vec::new();
        let mut outside = 0;
        for (place, a) in actions_of(&page.doc) {
            let Some((c, r)) = place.split_once(',') else {
                continue;
            };
            let (Ok(c), Ok(r)) = (c.trim().parse::<u64>(), r.trim().parse::<u64>()) else {
                continue;
            };
            if c >= COLS || r >= ROWS {
                outside += 1;
                continue;
            }
            let index = r * COLS + c;
            let mut key = Map::new();
            key.insert("key".into(), json!(index));
            if let Some(plugin) = self.plugin(&a) {
                // The plugin draws the key itself.
                key.insert("plugin".into(), plugin);
                out.push(Json::Object(key));
                continue;
            }
            let state = a["States"]
                .get(a["State"].as_u64().unwrap_or(0) as usize)
                .or_else(|| a["States"].get(0))
                .cloned()
                .unwrap_or(Json::Null);
            let file = format!("{tag}-k{}", index + 1);
            if let Some(path) = self.picture(page, &place, &state, &file) {
                key.insert("image".into(), json!(path));
            }
            let title = state["Title"].as_str().map(str::trim).unwrap_or("");
            let shown = state["ShowTitle"].as_bool().unwrap_or(true);
            if shown && !title.is_empty() {
                key.insert("label".into(), json!(title));
                if let Some(pos) = match state["TitleAlignment"].as_str() {
                    Some("top") => Some("top"),
                    Some("middle") => Some("middle"),
                    Some("bottom") => Some("bottom"),
                    _ => None,
                } {
                    key.insert("label_position".into(), json!(pos));
                }
                if let Some(c) = state["TitleColor"].as_str().and_then(color) {
                    key.insert("text_color".into(), json!(c));
                }
            }
            let uuid = a["UUID"].as_str().unwrap_or("");
            let action = match uuid {
                OPEN_FOLDER => self.folder(&a, profile, title),
                BACK => parent.map(|p| json!({ "profile": p })),
                _ => self.action(&a),
            };
            if let Some(action) = action {
                key.insert("action".into(), action);
            }
            if key.len() > 1 {
                out.push(Json::Object(key));
            }
        }
        if outside > 0 {
            self.note(&format!(
                "{outside} key(s) outside the keypad's 5 × 3 were left out (made for a larger Stream Deck)"
            ));
        }
        out.sort_by_key(|k| k["key"].as_u64());
        out
    }

    /// A use of an installed plugin's action, with an id of its own to keep its settings under.
    fn plugin(&mut self, a: &Json) -> Option<Json> {
        let uuid = a["UUID"].as_str().filter(|u| self.plugins.contains(*u))?;
        let id = crate::api::random_hex(6).ok()?;
        if a["Settings"].as_object().is_some_and(|s| !s.is_empty()) {
            self.settings.push((id.clone(), a["Settings"].clone()));
        }
        Some(json!({ "action": uuid, "id": id }))
    }

    /// A Stream Deck +'s four dials, as the dial and the knobs: those with an installed
    /// plugin's action come over.
    fn dials(&mut self, page: &PageDoc, p: &mut Map<String, Json>) {
        let mut knobs = Map::new();
        let mut left = false;
        for (place, a) in encoders(&page.doc) {
            let to = match place.split(',').next().map(str::trim) {
                Some("0") => "dial",
                Some("1") => "left",
                Some("2") => "middle",
                Some("3") => "right",
                _ => "",
            };
            match self.plugin(&a).filter(|_| !to.is_empty()) {
                Some(plugin) if to == "dial" => {
                    p.insert("dial".into(), json!({ "plugin": plugin }));
                }
                Some(plugin) => {
                    knobs.insert(to.into(), json!({ "plugin": plugin }));
                }
                None => left = true,
            }
        }
        if !knobs.is_empty() {
            p.insert("knobs".into(), Json::Object(knobs));
        }
        if left {
            self.note("some Stream Deck + dials were left out");
        }
    }

    /// A folder key: its page becomes a profile of its own, and the key switches to it.
    fn folder(&mut self, a: &Json, from: &str, title: &str) -> Option<Json> {
        let id = a["Settings"]["ProfileUUID"].as_str()?;
        let pages = self.pages;
        let (folder_id, page) = pages.iter().find(|(k, _)| same_page(k, id))?;
        let want = if title.is_empty() { "Folder" } else { title };
        let want = format!("{from} · {}", want.replace('\n', " "));
        if self.done.contains(folder_id) {
            // Opened from a key already: the profile is made.
            return self
                .out
                .iter()
                .find(|p| p["from_page"].as_str() == Some(folder_id))
                .and_then(|p| p["name"].as_str())
                .map(|n| json!({ "profile": n }));
        }
        self.done.insert(folder_id.clone());
        let name = self.unique(&want);
        let tag = format!("f{}", self.out.len() + 1);
        let keys = self.keys(page, &tag, &name, Some(from));
        let mut p = Map::new();
        p.insert("name".into(), json!(name));
        if !keys.is_empty() {
            p.insert("keys".into(), Json::Array(keys));
        }
        // Dropped before the profiles leave, below.
        p.insert("from_page".into(), json!(folder_id));
        self.out.push(Json::Object(p));
        Some(json!({ "profile": name }))
    }

    /// A Stream Deck action as a MisterHUB action, or a note that it was left out.
    fn action(&mut self, a: &Json) -> Option<Json> {
        let uuid = a["UUID"].as_str().unwrap_or("");
        let s = &a["Settings"];
        let got = match uuid {
            "" => return None,
            "com.elgato.streamdeck.system.hotkey" | "com.elgato.streamdeck.system.hotkeyswitch" => {
                if uuid.ends_with("switch") {
                    self.note("a two-way shortcut key came over as its first shortcut");
                }
                hotkeys(&s["Hotkeys"])
            }
            "com.elgato.streamdeck.system.text" => {
                let text = s["pastedText"].as_str().filter(|t| !t.is_empty())?;
                if s["isSendingEnter"].as_bool() == Some(true) {
                    Some(json!({ "macro": [{ "text": text }, { "keys": "enter" }] }))
                } else {
                    Some(json!({ "text": text }))
                }
            }
            "com.elgato.streamdeck.system.website" => {
                let url = s["path"]
                    .as_str()
                    .map(str::trim)
                    .filter(|u| !u.is_empty())?;
                let url = if url.contains("://") {
                    url.to_owned()
                } else {
                    format!("https://{url}")
                };
                url.starts_with("http")
                    .then(|| json!({ "run": ["explorer.exe", url] }))
            }
            "com.elgato.streamdeck.system.open" => {
                let p = s["path"]
                    .as_str()
                    .map(|p| p.trim().trim_matches('"'))
                    .filter(|p| !p.is_empty())?;
                if p.to_lowercase().ends_with(".exe") {
                    Some(json!({ "run": p }))
                } else {
                    Some(json!({ "run": ["explorer.exe", p] }))
                }
            }
            "com.elgato.streamdeck.system.multimedia" => {
                // In the order the Stream Deck app lists them.
                let m = match s["actionIdx"].as_u64() {
                    Some(0) => "play_pause",
                    Some(1) => "next",
                    Some(2) => "previous",
                    Some(3) => "mute",
                    Some(4) => "volume_up",
                    Some(5) => "volume_down",
                    _ => return None,
                };
                Some(json!({ "media": m }))
            }
            "com.elgato.streamdeck.page.next" => Some(json!({ "page": "next" })),
            "com.elgato.streamdeck.page.previous" => Some(json!({ "page": "previous" })),
            "com.elgato.streamdeck.page.indicator" => return None,
            u if u.starts_with("com.elgato.streamdeck.multiactions.") => self.multi(a),
            u if u.starts_with("com.elgato.streamdeck.profile.") => {
                match s["ProfileUUID"].as_str().filter(|id| !id.is_empty()) {
                    // The profile may be in another file of the same import.
                    Some(id) => Some(json!({ "profile": format!("{SWITCH}{id}") })),
                    None => {
                        self.note(NO_SWITCH);
                        return None;
                    }
                }
            }
            "com.elgato.streamdeck.soundboard.playaudio" => {
                let file = s["path"]
                    .as_str()
                    .map(str::trim)
                    .filter(|p| !p.is_empty())?;
                Some(match s["volume"].as_u64().filter(|v| *v < 100) {
                    Some(v) => json!({ "sound": { "file": file, "volume": v } }),
                    None => json!({ "sound": file }),
                })
            }
            "com.elgato.streamdeck.soundboard.stopaudio" => Some(json!({ "sound": "stop" })),
            "com.elgato.streamdeck.system.close" => {
                let path = s["path"].as_str().or(s["exec"].as_str())?;
                crate::mhz::program_name(path).map(|app| json!({ "close": app }))
            }
            u if u.starts_with("com.elgato.streamdeck.") => {
                let what = a["Name"].as_str().unwrap_or(u);
                self.note(&format!(
                    "{what} keys have no match in MisterHUB and were left out"
                ));
                return None;
            }
            u => {
                if let Some(plugin) = self.plugin(a) {
                    return Some(json!({ "plugin": plugin }));
                }
                let plugin = u.rsplit_once('.').map_or(u, |(p, _)| p);
                self.note(&format!(
                    "plugin actions ({plugin}) were left out: install the plugin in MisterHUB and set the key up again"
                ));
                return None;
            }
        };
        if got.is_none() {
            let what = a["Name"].as_str().unwrap_or(uuid);
            self.note(&format!("a {what} key couldn't be read and was left out"));
        }
        got
    }

    /// A multi-action: its steps as a macro.
    fn multi(&mut self, a: &Json) -> Option<Json> {
        let steps: Vec<&Json> = a["Actions"]
            .as_array()?
            .iter()
            .flat_map(|group| {
                group["Actions"]
                    .as_array()
                    .map(|v| v.iter().collect::<Vec<_>>())
                    .unwrap_or_default()
            })
            .collect();
        let mut out = Vec::new();
        for step in steps {
            let uuid = step["UUID"].as_str().unwrap_or("");
            if uuid.ends_with(".delay") {
                let s = &step["Settings"];
                let ms = ["delayInMs", "delay", "Delay", "value"]
                    .iter()
                    .find_map(|k| s[k].as_u64().or_else(|| s[k].as_str()?.parse().ok()));
                if let Some(ms) = ms {
                    out.push(json!({ "wait": ms.min(u64::from(WAIT_MAX_MS)) }));
                }
                continue;
            }
            match self.action(step) {
                Some(Json::Object(m)) if m.contains_key("macro") => {
                    if let Some(inner) = m["macro"].as_array() {
                        out.extend(inner.iter().cloned());
                    }
                }
                Some(x) => out.push(x),
                None => {}
            }
        }
        if out.len() > MACRO_STEPS {
            self.note(&format!(
                "a multi-action kept its first {MACRO_STEPS} steps (MisterHUB's most)"
            ));
            out.truncate(MACRO_STEPS);
        }
        match out.len() {
            0 => None,
            1 => out.pop(),
            _ => Some(json!({ "macro": out })),
        }
    }

    /// The key's picture, written beside the config: its path as the config holds it.
    fn picture(&mut self, page: &PageDoc, place: &str, state: &Json, file: &str) -> Option<String> {
        let candidates = [
            state["Image"]
                .as_str()
                .map(|i| format!("{}{}", page.dir, i.replace('\\', "/"))),
            Some(format!("{}{place}/CustomImages/state0.png", page.dir)),
            Some(format!("{}{place}/state0.png", page.dir)),
        ];
        let data = candidates
            .iter()
            .flatten()
            .find_map(|c| self.files.get(c))?;
        let ext = match data.get(..4)? {
            [0xFF, 0xD8, ..] => "jpg",
            [0x89, b'P', b'N', b'G'] => "png",
            [b'G', b'I', b'F', _] => "gif",
            _ => {
                self.note("some key pictures aren't PNG, JPEG or GIF and were left out");
                return None;
            }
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
        match std::fs::write(dir.join(&name), data) {
            Ok(()) => Some(format!("{rel}/{name}")),
            Err(e) => {
                log!("import: writing {name}: {e}");
                None
            }
        }
    }
}

/// `#rrggbb` as `#RRGGBB`.
fn color(c: &str) -> Option<String> {
    let c = c.trim();
    (c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit()))
        .then(|| c.to_uppercase())
}

/// Stream Deck's recorded shortcuts (up to four, one after another) as an action.
fn hotkeys(list: &Json) -> Option<Json> {
    let combos: Vec<Json> = list
        .as_array()?
        .iter()
        .filter_map(|h| {
            let vk = h["VKeyCode"].as_i64().filter(|v| *v > 0)?;
            let vk = u32::try_from(vk).ok()?;
            let flag = |k: &str| h[k].as_bool() == Some(true);
            let mods = [
                (flag("KeyCtrl"), "ctrl"),
                (flag("KeyShift"), "shift"),
                (flag("KeyOption"), "alt"),
                (flag("KeyCmd"), "win"),
            ];
            if let Some(m) = media_vk(vk)
                && mods.iter().all(|(on, _)| !on)
            {
                return Some(json!({ "media": m }));
            }
            let key = vk_name(vk)?;
            let mut parts: Vec<&str> = mods.iter().filter(|(on, _)| *on).map(|(_, n)| *n).collect();
            if !parts.contains(&key.as_str()) {
                parts.push(&key);
            }
            let combo = parts.join("+");
            parse_combo(&combo).ok()?;
            Some(json!({ "keys": combo }))
        })
        .collect();
    match combos.len() {
        0 => None,
        1 => combos.into_iter().next(),
        _ => Some(json!({ "macro": combos })),
    }
}

fn media_vk(vk: u32) -> Option<&'static str> {
    Some(match vk {
        0xAD => "mute",
        0xAE => "volume_down",
        0xAF => "volume_up",
        0xB0 => "next",
        0xB1 => "previous",
        0xB2 => "stop",
        0xB3 => "play_pause",
        _ => return None,
    })
}

/// A Windows virtual-key code as MisterHUB names the key.
fn vk_name(vk: u32) -> Option<String> {
    let c = char::from_u32(vk)?;
    Some(match vk {
        0x30..=0x39 => c.to_string(),
        0x41..=0x5A => c.to_ascii_lowercase().to_string(),
        0x60..=0x69 => format!("num{}", vk - 0x60),
        0x70..=0x87 => format!("f{}", vk - 0x6F),
        _ => match vk {
            0x08 => "backspace",
            0x09 => "tab",
            0x0D => "enter",
            0x10 | 0xA0 | 0xA1 => "shift",
            0x11 | 0xA2 | 0xA3 => "ctrl",
            0x12 | 0xA4 | 0xA5 => "alt",
            0x13 => "pause",
            0x14 => "capslock",
            0x1B => "esc",
            0x20 => "space",
            0x21 => "pageup",
            0x22 => "pagedown",
            0x23 => "end",
            0x24 => "home",
            0x25 => "left",
            0x26 => "up",
            0x27 => "right",
            0x28 => "down",
            0x2C => "printscreen",
            0x2D => "insert",
            0x2E => "delete",
            0x5B | 0x5C => "win",
            0x90 => "numlock",
            0x91 => "scrolllock",
            0xBA => ";",
            0xBB => "=",
            0xBC => ",",
            0xBD => "-",
            0xBE => ".",
            0xBF => "/",
            0xC0 => "`",
            0xDB => "[",
            0xDC => "\\",
            0xDD => "]",
            0xDE => "'",
            _ => return None,
        }
        .to_owned(),
    })
}

const NO_SWITCH: &str = "some keys switch to profiles that aren't in this import: export and \
                         import them together, or set those keys up again";

/// Point keys that switch profile at the profiles that came over with them; the others lose
/// that action, with a note.
pub fn link(got: &mut Imported) {
    let ids = std::mem::take(&mut got.ids);
    let mut lost = false;
    for p in &mut got.profiles {
        if let Json::Object(m) = p {
            for v in m.values_mut() {
                link_in(v, &ids, &mut lost);
            }
        }
    }
    if lost && !got.notes.iter().any(|n| n.ends_with(NO_SWITCH)) {
        got.notes.push(NO_SWITCH.to_owned());
    }
}

/// See [`link`]. Whether `v` was itself an action that now goes nowhere.
fn link_in(v: &mut Json, ids: &[(String, String)], lost: &mut bool) -> bool {
    match v {
        Json::Object(m) => {
            if let Some(Json::String(to)) = m.get_mut("profile")
                && let Some(id) = to.strip_prefix(SWITCH)
            {
                let Some((_, name)) = ids.iter().find(|(known, _)| same_page(known, id)) else {
                    *lost = true;
                    return true;
                };
                *to = name.clone();
                return false;
            }
            m.retain(|_, x| !link_in(x, ids, lost));
            // A macro whose every step went.
            m.get("macro").is_some_and(|s| s == &json!([]))
        }
        Json::Array(a) => {
            a.retain_mut(|x| !link_in(x, ids, lost));
            false
        }
        _ => false,
    }
}

/// Drop what [`Converter::folder`] kept to find a folder's profile again.
pub fn tidy(mut got: Imported) -> Imported {
    for p in &mut got.profiles {
        if let Some(m) = p.as_object_mut() {
            m.remove("from_page");
        }
    }
    got
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 1, 2, 3];

    fn hotkey(ctrl: bool, vk: i64) -> Json {
        json!({ "KeyCtrl": ctrl, "KeyShift": false, "KeyOption": false, "KeyCmd": false, "VKeyCode": vk })
    }

    #[test]
    fn shortcuts_read_as_ours() {
        assert_eq!(
            hotkeys(&json!([hotkey(true, 0x43)])),
            Some(json!({ "keys": "ctrl+c" }))
        );
        assert_eq!(
            hotkeys(&json!([hotkey(false, 0xB3)])),
            Some(json!({ "media": "play_pause" }))
        );
        assert_eq!(
            hotkeys(&json!([
                hotkey(true, 0x43),
                hotkey(false, -1),
                hotkey(true, 0x56)
            ])),
            Some(json!({ "macro": [{ "keys": "ctrl+c" }, { "keys": "ctrl+v" }] }))
        );
        assert_eq!(
            hotkeys(&json!([hotkey(false, 0x74)])),
            Some(json!({ "keys": "f5" }))
        );
        assert_eq!(hotkeys(&json!([hotkey(false, -1)])), None);
    }

    #[test]
    fn folder_names_match_their_ids() {
        let id = "0e9c1d2f-3a4b-4c5d-8e6f-708192a3b4c5";
        assert!(same_page("0E9C1D2F3A4B4C5D8E6F708192A3B4C5", id));
        let packed = base32(&uuid_bytes(id).unwrap(), "0123456789ABCDEFGHIJKLMNOPQRSTUV");
        assert_eq!(packed.len(), 26);
        assert!(same_page(&packed, id));
        assert!(!same_page("SOMETHINGELSE", id));
    }

    #[test]
    fn keys_that_switch_profile_find_the_other_file() {
        let dir = std::env::temp_dir();
        let one = |id: &str, name: &str, keys: Json, taken: &[String]| {
            let doc = json!({ "Name": name, "Version": "1.0", "Actions": keys });
            let files = [(
                format!("{id}.sdProfile/manifest.json"),
                doc.to_string().into_bytes(),
            )]
            .into();
            convert(&files, "file", &dir, taken, None, &HashSet::new()).unwrap()
        };
        let games = "0E9C1D2F-3A4B-4C5D-8E6F-708192A3B4C5";
        let switch = |id: &str| json!({ "UUID": "com.elgato.streamdeck.profile.rotate", "Settings": { "ProfileUUID": id }, "States": [{ "Title": "Go" }] });
        let mut all = one(
            "AAAAAAAA-0000-0000-0000-000000000000",
            "Work",
            json!({
                "0,0": switch(&games.to_lowercase()),
                "1,0": switch("BBBBBBBB-0000-0000-0000-000000000000"),
                "2,0": { "UUID": "com.elgato.streamdeck.multiactions.routine", "States": [{}],
                         "Actions": [{ "Actions": [switch("BBBBBBBB-0000-0000-0000-000000000000"), switch(games)] }] },
                "3,0": { "UUID": "com.elgato.streamdeck.soundboard.playaudio", "States": [{}],
                         "Settings": { "path": "C:/s/a.mp3", "volume": 30 } },
                "4,0": { "UUID": "com.elgato.streamdeck.soundboard.stopaudio", "States": [{}] },
            }),
            &[],
        );
        let other = one(games, "Games", json!({}), &["games".to_owned()]);
        all.profiles.extend(other.profiles);
        all.ids.extend(other.ids);
        link(&mut all);
        let keys = all.profiles[0]["keys"].as_array().unwrap();
        assert_eq!(keys[0]["action"], json!({ "profile": "Games 2" }));
        // One that isn't here keeps its look and loses the switch.
        assert_eq!(keys[1]["label"], "Go");
        assert!(keys[1].get("action").is_none(), "{:?}", keys[1]);
        assert_eq!(
            keys[2]["action"],
            json!({ "macro": [{ "profile": "Games 2" }] })
        );
        assert_eq!(
            keys[3]["action"],
            json!({ "sound": { "file": "C:/s/a.mp3", "volume": 30 } })
        );
        assert_eq!(keys[4]["action"], json!({ "sound": "stop" }));
        assert!(
            all.notes
                .iter()
                .any(|n| n.contains("aren't in this import"))
        );
        let (text, _) =
            crate::settings::doc::apply("", &json!({ "profiles": all.profiles })).unwrap();
        crate::config::Config::parse(&text).unwrap();
    }

    #[test]
    fn a_profile_with_a_folder_comes_over() {
        let dir = std::env::temp_dir().join(format!("misterhub-sd-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let folder_id = "11111111-2222-3333-4444-555555555555";
        let page_id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        let top = json!({ "Name": "Streaming", "Pages": { "Pages": [page_id] }, "Version": "2.0" });
        let page = json!({ "Controllers": [{ "Type": "Keypad", "Actions": {
            "0,0": { "UUID": "com.elgato.streamdeck.system.hotkey",
                     "Settings": { "Hotkeys": [hotkey(true, 0x43)] },
                     "States": [{ "Title": "Copy", "TitleColor": "#ff0000", "TitleAlignment": "top", "Image": "Images/a.png" }] },
            "1,0": { "UUID": "com.elgato.streamdeck.system.website", "Settings": { "path": "example.com" },
                     "States": [{ "Title": "Site", "ShowTitle": false }] },
            "2,0": { "UUID": OPEN_FOLDER, "Settings": { "ProfileUUID": folder_id }, "States": [{ "Title": "Scenes" }] },
            "4,2": { "UUID": "com.elgato.streamdeck.system.multimedia", "Settings": { "actionIdx": 3 }, "States": [{}] },
            "7,3": { "UUID": "com.elgato.streamdeck.system.text", "Settings": { "pastedText": "hi" }, "States": [{}] },
            "0,1": { "UUID": "com.example.plugin.do", "Settings": {}, "States": [{ "Title": "Plug" }] },
            "1,1": { "UUID": "com.elgato.streamdeck.multiactions.routine", "Settings": {}, "States": [{}],
                     "Actions": [{ "Actions": [
                        { "UUID": "com.elgato.streamdeck.system.text", "Settings": { "pastedText": "a" } },
                        { "UUID": "com.elgato.streamdeck.multiactions.delay", "Settings": { "delayInMs": 250 } },
                        { "UUID": "com.elgato.streamdeck.system.hotkey", "Settings": { "Hotkeys": [hotkey(false, 0x0D)] } } ] }] }
        }}]});
        let folder = json!({ "Controllers": [{ "Type": "Keypad", "Actions": {
            "0,0": { "UUID": BACK, "States": [{}] },
            "1,0": { "UUID": "com.elgato.streamdeck.page.next", "States": [{ "Title": "Next" }] }
        }}]});
        let packed = base32(
            &uuid_bytes(page_id).unwrap(),
            "0123456789ABCDEFGHIJKLMNOPQRSTUV",
        );
        let mut files = BTreeMap::new();
        let root = "X.sdProfile/";
        files.insert(format!("{root}manifest.json"), top.to_string().into_bytes());
        files.insert(
            format!("{root}Profiles/{packed}/manifest.json"),
            page.to_string().into_bytes(),
        );
        files.insert(
            format!("{root}Profiles/{packed}/Images/a.png"),
            PNG.to_vec(),
        );
        files.insert(
            format!("{root}Profiles/{}/manifest.json", folder_id.to_uppercase()),
            folder.to_string().into_bytes(),
        );
        let none = HashSet::new();
        let taken = ["Streaming".to_owned()];
        let got = tidy(convert(&files, "file", &dir, &taken, None, &none).unwrap());
        let main = &got.profiles[0];
        assert_eq!(main["name"], "Streaming 2");
        let keys = main["keys"].as_array().unwrap();
        let by = |k: u64| keys.iter().find(|x| x["key"] == k).unwrap();
        assert_eq!(by(0)["action"], json!({ "keys": "ctrl+c" }));
        assert_eq!(by(0)["label"], "Copy");
        assert_eq!(by(0)["text_color"], "#FF0000");
        assert_eq!(by(0)["label_position"], "top");
        assert_eq!(by(0)["image"], "imported/Streaming_2/p1-k1.png");
        assert_eq!(
            std::fs::read(dir.join("imported/Streaming_2/p1-k1.png")).unwrap(),
            PNG
        );
        assert_eq!(
            by(1)["action"],
            json!({ "run": ["explorer.exe", "https://example.com"] })
        );
        assert!(by(1).get("label").is_none());
        assert_eq!(
            by(2)["action"],
            json!({ "profile": "Streaming 2 · Scenes" })
        );
        assert_eq!(by(14)["action"], json!({ "media": "mute" }));
        assert_eq!(
            by(6)["action"],
            json!({ "macro": [{ "text": "a" }, { "wait": 250 }, { "keys": "enter" }] })
        );
        assert_eq!(by(5)["label"], "Plug");
        assert!(by(5).get("action").is_none());
        let folder = &got.profiles[1];
        assert_eq!(folder["name"], "Streaming 2 · Scenes");
        assert!(folder.get("from_page").is_none());
        assert_eq!(
            folder["keys"][0]["action"],
            json!({ "profile": "Streaming 2" })
        );
        assert!(got.notes.iter().any(|n| n.contains("5 × 3")));
        assert!(got.notes.iter().any(|n| n.contains("com.example.plugin")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_installed_plugins_keys_and_dials_come_over() {
        let dir = std::env::temp_dir();
        let does = |uuid: &str, n: u64| json!({ "UUID": uuid, "Settings": { "n": n }, "States": [{ "Title": "x" }] });
        let page = json!({ "Name": "Theirs", "Actions": {}, "Controllers": [
            { "Type": "Keypad", "Actions": {
                "1,0": does("com.x.do", 1),
                "2,0": does("com.y.do", 2),
                "3,0": { "UUID": "com.elgato.streamdeck.multiactions.routine", "Settings": {}, "States": [{}],
                    "Actions": [{ "Actions": [does("com.x.do", 3), does("com.y.do", 4)] }] } } },
            { "Type": "Encoder", "Actions": { "0,0": does("com.x.dial", 5), "2,0": does("com.x.dial", 6), "3,0": does("com.y.dial", 7) } }
        ]});
        let mut files = BTreeMap::new();
        files.insert("manifest.json".to_owned(), page.to_string().into_bytes());
        let plugins: HashSet<String> = ["com.x.do", "com.x.dial"].map(str::to_owned).into();
        let got = convert(&files, "file", &dir, &[], Some("Deck"), &plugins).unwrap();
        let p = &got.profiles[0];
        assert_eq!(p["name"], "Deck");
        let set = |pa: &Json| {
            let id = pa["id"].as_str().unwrap();
            let found = got.plugin_settings.iter().find(|(i, _)| i == id).unwrap();
            found.1["n"].as_u64().unwrap()
        };
        let keys = p["keys"].as_array().unwrap();
        assert_eq!(keys[0]["key"], 1);
        assert_eq!(keys[0]["plugin"]["action"], "com.x.do");
        assert_eq!(set(&keys[0]["plugin"]), 1);
        // The one without its plugin keeps its title only.
        assert!(keys[1].get("plugin").is_none() && keys[1].get("action").is_none());
        assert_eq!(set(&keys[2]["action"]["plugin"]), 3);
        assert_eq!(set(&p["dial"]["plugin"]), 5);
        assert_eq!(set(&p["knobs"]["middle"]["plugin"]), 6);
        assert!(p["knobs"].get("right").is_none());
        assert_eq!(got.plugin_settings.len(), 4);
        assert!(got.notes.iter().any(|n| n.contains("dials")));
        let (text, _) =
            crate::settings::doc::apply("", &json!({ "profiles": got.profiles })).unwrap();
        crate::config::Config::parse(&text).unwrap();
    }
}
