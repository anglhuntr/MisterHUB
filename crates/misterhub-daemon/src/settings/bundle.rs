//! `.misterhub` files: profiles to share or move to another PC, with their pictures.
//!
//! The file is a zip holding `misterhub-profiles.json` (the profiles as the settings page
//! edits them, with picture paths pointing into the zip) and the pictures under `images/`.

use crate::icons::PICTURE;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::Path;

use anyhow::{Context, bail};
use serde_json::{Value as Json, json};

use crate::mhz::{Imported, image_folder};

const INDEX: &str = "misterhub-profiles.json";
/// The kinds of picture a key, screen or scene can show.
pub(super) const PICTURE_TYPES: &[&str] = &["png", "jpg", "jpeg", "gif"];
const MAX_PICTURE: u64 = 16 << 20;
/// All the pictures together.
const MAX_ALL: u64 = 64 << 20;
/// More pictures than any real set of profiles has.
const MAX_PICTURES: usize = 2000;

/// Whether a file by this name with these bytes in it is a picture: a file from someone else can
/// call anything one.
pub(super) fn is_picture(name: &str, bytes: &[u8]) -> bool {
    use image::ImageFormat;
    let named = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| PICTURE_TYPES.iter().any(|t| e.eq_ignore_ascii_case(t)));
    named
        && matches!(
            image::guess_format(bytes),
            Ok(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif)
        )
}

/// The picture paths a profile holds: every `image` and key `scene`, a dial `screen` that is a
/// file, and icons that are pictures.
fn pictures(v: &mut Json, config_dir: &Path, f: &mut dyn FnMut(&mut Json)) {
    match v {
        Json::Object(m) => {
            for (k, x) in m.iter_mut() {
                // Never looked for on another computer: that alone makes Windows sign in there.
                let is_file = |s: &str| {
                    !crate::config::is_network_path(s)
                        && (config_dir.join(s).is_file() || Path::new(s).is_file())
                };
                match (k.as_str(), &*x) {
                    ("image" | "scene", Json::String(_)) => f(x),
                    ("icon", Json::String(s)) if s.starts_with(PICTURE) => {
                        *x = json!(s.trim_start_matches(PICTURE));
                        f(x);
                        if let Json::String(s) = &*x {
                            *x = json!(format!("{PICTURE}{s}"));
                        }
                    }
                    // A dial screen is a picture when it names a file (or one in a bundle);
                    // otherwise it's a live reading such as "clock".
                    ("screen", Json::String(s))
                        if s.contains('.') && (s.starts_with("images/") || is_file(s)) =>
                    {
                        f(x)
                    }
                    _ => pictures(x, config_dir, f),
                }
            }
        }
        Json::Array(a) => a.iter_mut().for_each(|x| pictures(x, config_dir, f)),
        _ => {}
    }
}

/// Write `profiles` and their pictures to `dest`. Says what's worth knowing about the result.
pub fn export(profiles: &[Json], config_dir: &Path, dest: &Path) -> anyhow::Result<Vec<String>> {
    let mut notes = Vec::new();
    let mut zip = zip::ZipWriter::new(
        std::fs::File::create(dest).with_context(|| format!("creating {}", dest.display()))?,
    );
    let opts = zip::write::SimpleFileOptions::default();
    let mut profiles = profiles.to_vec();
    let mut packed: HashMap<String, String> = HashMap::new();
    let mut missing = Vec::new();
    let mut err = None;
    for p in &mut profiles {
        pictures(p, config_dir, &mut |x| {
            let Some(path) = x.as_str().map(str::to_owned) else {
                return;
            };
            if let Some(inside) = packed.get(&path) {
                *x = json!(inside);
                return;
            }
            let full = config_dir.join(&path);
            // Only picture files: a path a profile was given could name any file at all, and
            // it would go along unnoticed in a file meant to be shared.
            let picture = full
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| PICTURE_TYPES.iter().any(|t| e.eq_ignore_ascii_case(t)));
            let bytes = if picture && !crate::config::is_network_path(&path) {
                std::fs::read(&full).ok()
            } else {
                None
            };
            let Some(bytes) = bytes else {
                missing.push(path);
                return;
            };
            let file = full
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let inside = format!("images/{}-{}", packed.len() + 1, safe(&file));
            if let Err(e) = zip
                .start_file(&inside, opts)
                .map_err(anyhow::Error::from)
                .and_then(|()| {
                    zip.write_all(&bytes)?;
                    Ok(())
                })
            {
                err = Some(e);
            }
            packed.insert(path, inside.clone());
            *x = json!(inside);
        });
        if let Some(plugin) = find_plugin(p) {
            let line = format!(
                "\u{201c}{plugin}\u{201d} is a plugin: the other PC needs it installed too"
            );
            if !notes.contains(&line) {
                notes.push(line);
            }
        }
        let sounds =
            "Sound files aren\u{2019}t in the file: on the other PC, choose them again".to_owned();
        if plays_files(p) && !notes.contains(&sounds) {
            notes.push(sounds);
        }
        let tabler = "Some keys use Tabler icons: on the other PC, get them in Settings \
                      (a key\u{2019}s Icon \u{203a} Choose)"
            .to_owned();
        if uses_tabler(p) && !notes.contains(&tabler) {
            notes.push(tabler);
        }
    }
    if let Some(e) = err {
        return Err(e);
    }
    for m in missing {
        notes.push(format!("{m} wasn't found, so it isn't in the file"));
    }
    zip.start_file(INDEX, opts)?;
    zip.write_all(
        serde_json::to_string_pretty(&json!({ "misterhub": 1, "profiles": profiles }))?.as_bytes(),
    )?;
    zip.finish()?;
    Ok(notes)
}

fn plays_files(v: &Json) -> bool {
    match v {
        Json::Object(m) => m
            .iter()
            .any(|(k, x)| (k == "sound" && x.as_str() != Some("stop")) || plays_files(x)),
        Json::Array(a) => a.iter().any(plays_files),
        _ => false,
    }
}

fn uses_tabler(v: &Json) -> bool {
    match v {
        Json::Object(m) => m.iter().any(|(k, x)| {
            (k == "icon" && x.as_str().is_some_and(|s| s.starts_with("tabler"))) || uses_tabler(x)
        }),
        Json::Array(a) => a.iter().any(uses_tabler),
        _ => false,
    }
}

fn find_plugin(v: &Json) -> Option<String> {
    match v {
        Json::Object(m) => m
            .get("plugin")
            .and_then(|p| p["uuid"].as_str().or(p["action"].as_str()))
            .map(str::to_owned)
            .or_else(|| m.values().find_map(find_plugin)),
        Json::Array(a) => a.iter().find_map(find_plugin),
        _ => None,
    }
}

/// A file name with nothing in it but letters, digits, `-`, `_` and `.`.
pub(super) fn safe(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    s.trim_start_matches('.').to_owned()
}

/// The profiles in a `.misterhub` file, renamed where their names are `taken`, with their
/// pictures put under `imported\`.
pub fn import(path: &Path, config_dir: &Path, taken: &[String]) -> anyhow::Result<Imported> {
    let mut zip = zip::ZipArchive::new(
        std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?,
    )
    .context("this isn't a MisterHUB profiles file")?;
    let mut index = String::new();
    zip.by_name(INDEX)
        .context("this isn't a MisterHUB profiles file")?
        .take(16 << 20)
        .read_to_string(&mut index)?;
    let doc: Json = serde_json::from_str(&index)?;
    let Some(list) = doc["profiles"].as_array() else {
        bail!("there are no profiles in {}", path.display());
    };
    let mut names: HashSet<String> = taken.iter().map(|s| s.to_lowercase()).collect();
    let mut renamed: HashMap<String, String> = HashMap::new();
    let mut profiles = Vec::new();
    for p in list {
        let Some(name) = p["name"].as_str() else {
            continue;
        };
        let mut new = name.trim().to_owned();
        let mut n = 2;
        while new.is_empty() || names.contains(&new.to_lowercase()) {
            new = format!("{} {n}", name.trim());
            n += 1;
        }
        names.insert(new.to_lowercase());
        renamed.insert(name.to_owned(), new.clone());
        let mut p = p.clone();
        p["name"] = json!(new);
        profiles.push(p);
    }
    let mut out = Imported::default();
    let mut folder: Option<(std::path::PathBuf, String)> = None;
    let mut written: HashMap<String, String> = HashMap::new();
    let first = profiles
        .first()
        .and_then(|p| p["name"].as_str())
        .unwrap_or("Imported")
        .to_owned();
    let mut outside = 0;
    let mut total = 0;
    for p in &mut profiles {
        // Switches between the profiles follow their new names.
        rename_switches(p, &renamed);
        let mut fail = None;
        pictures(p, config_dir, &mut |x| {
            let Some(inside) = x.as_str().map(str::to_owned) else {
                return;
            };
            // A picture not in the file would be one on this PC or another computer, wherever
            // whoever made the file chose: it's left out.
            if !inside.starts_with("images/") || inside.contains("..") {
                *x = Json::Null;
                outside += 1;
                return;
            }
            if let Some(done) = written.get(&inside) {
                *x = json!(done);
                return;
            }
            let picture = (|| -> anyhow::Result<String> {
                if written.len() >= MAX_PICTURES {
                    bail!("there are more than {MAX_PICTURES} pictures");
                }
                let mut entry = zip.by_name(&inside)?;
                if entry.size() > MAX_PICTURE {
                    bail!("{inside} is too big");
                }
                // The size a zip states isn't trusted: what's read counts.
                let mut bytes = Vec::new();
                (&mut entry).take(MAX_PICTURE + 1).read_to_end(&mut bytes)?;
                if bytes.len() as u64 > MAX_PICTURE {
                    bail!("{inside} is too big");
                }
                total += bytes.len() as u64;
                if total > MAX_ALL {
                    bail!("the pictures come to over {} MB", MAX_ALL >> 20);
                }
                if !is_picture(&inside, &bytes) {
                    bail!("it isn't a picture MisterHUB can show");
                }
                if folder.is_none() {
                    folder = Some(image_folder(config_dir, &first)?);
                }
                let (dir, rel) = folder.as_ref().expect("made above");
                let file = safe(inside.trim_start_matches("images/"));
                std::fs::write(dir.join(&file), bytes)?;
                Ok(format!("{rel}/{file}"))
            })();
            match picture {
                Ok(p) => {
                    written.insert(inside, p.clone());
                    *x = json!(p);
                }
                Err(e) => {
                    fail = Some(format!("{inside}: {e:#}"));
                    *x = Json::Null;
                }
            }
        });
        if let Some(f) = fail {
            out.notes.push(f);
        }
        drop_left_out(p);
    }
    if outside > 0 {
        out.notes.push(format!(
            "{outside} picture path(s) pointed outside the file and were left out"
        ));
    }
    out.profiles = profiles;
    Ok(out)
}

/// Remove the pictures [`import`] left out (now null), and app icons on another computer.
fn drop_left_out(v: &mut Json) {
    match v {
        Json::Object(m) => {
            m.retain(|k, x| {
                let picture =
                    matches!(k.as_str(), "image" | "scene" | "screen" | "icon") && x.is_null();
                let remote_icon =
                    k == "app_icon" && x.as_str().is_some_and(crate::config::is_network_path);
                !picture && !remote_icon
            });
            m.values_mut().for_each(drop_left_out);
        }
        Json::Array(a) => a.iter_mut().for_each(drop_left_out),
        _ => {}
    }
}

fn rename_switches(v: &mut Json, renamed: &HashMap<String, String>) {
    match v {
        Json::Object(m) => {
            if let Some(Json::String(to)) = m.get_mut("profile")
                && let Some(new) = renamed.get(to.as_str())
            {
                *to = new.clone();
            }
            m.values_mut().for_each(|x| rename_switches(x, renamed));
        }
        Json::Array(a) => a.iter_mut().for_each(|x| rename_switches(x, renamed)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_pictures_and_renames() {
        let root = std::env::temp_dir().join(format!("misterhub-bundle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(a.join("pics")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("pics/cat.png"), b"\x89PNG\r\n\x1a\n fake").unwrap();
        let profiles = vec![
            json!({ "name": "Work", "keys": [
                { "key": 0, "image": "pics/cat.png", "icon": "picture:pics/cat.png", "action": { "profile": "Play" } },
                { "key": 1, "image": "pics/cat.png", "toggle": { "image": "pics/gone.png" } },
                { "key": 2, "icon": "mute", "looks": [{ "when": "muted", "icon": "tabler:x" }] },
            ], "dial": { "screen": "clock" } }),
            json!({ "name": "Play", "dial": { "screen": "pics/cat.png" } }),
        ];
        let file = root.join("out.misterhub");
        let notes = export(&profiles, &a, &file).unwrap();
        assert!(notes.iter().any(|n| n.contains("gone.png")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("Tabler")), "{notes:?}");
        let got = import(&file, &b, &["play".to_owned()]).unwrap();
        let p = &got.profiles;
        assert_eq!(p[0]["name"], "Work");
        assert_eq!(p[1]["name"], "Play 2");
        assert_eq!(p[0]["keys"][0]["action"], json!({ "profile": "Play 2" }));
        let pic = p[0]["keys"][0]["image"].as_str().unwrap();
        assert!(pic.starts_with("imported/Work/"), "{pic}");
        assert_eq!(
            std::fs::read(b.join(pic)).unwrap(),
            b"\x89PNG\r\n\x1a\n fake"
        );
        assert_eq!(p[0]["keys"][1]["image"], json!(pic));
        assert_eq!(p[0]["keys"][0]["icon"], json!(format!("picture:{pic}")));
        assert_eq!(p[1]["dial"]["screen"], json!(pic));
        assert_eq!(p[0]["dial"]["screen"], "clock");
        // The picture that wasn't packed doesn't come along as a path.
        assert!(p[0]["keys"][1]["toggle"].get("image").is_none(), "{p:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_pictures_come_in_as_pictures() {
        let root = std::env::temp_dir().join(format!("misterhub-bundle-p-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("odd.misterhub");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&file).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        let png = b"\x89PNG\r\n\x1a\n fake";
        // A program, a program called a picture, and a picture called a program.
        for (name, bytes) in [
            (INDEX, &b""[..]),
            ("images/a.exe", b"MZ program"),
            ("images/b.png", b"MZ program"),
            ("images/c.lnk", png),
            ("images/d.png", png),
        ] {
            zip.start_file(name, opts).unwrap();
            if name == INDEX {
                let keys: Vec<Json> = ["a.exe", "b.png", "c.lnk", "d.png"]
                    .iter()
                    .enumerate()
                    .map(|(i, n)| json!({ "key": i, "image": format!("images/{n}") }))
                    .collect();
                let doc = json!({ "misterhub": 1, "profiles": [{ "name": "Odd", "keys": keys }] });
                zip.write_all(doc.to_string().as_bytes()).unwrap();
            } else {
                zip.write_all(bytes).unwrap();
            }
        }
        zip.finish().unwrap();
        let got = import(&file, &root, &[]).unwrap();
        let keys = &got.profiles[0]["keys"];
        for i in 0..3 {
            assert!(keys[i].get("image").is_none(), "{keys}");
        }
        let kept: Vec<_> = std::fs::read_dir(root.join("imported/Odd"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(kept, ["d.png"]);
        assert_eq!(keys[3]["image"], "imported/Odd/d.png");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn paths_outside_the_file_are_left_out() {
        let root = std::env::temp_dir().join(format!("misterhub-bundle-x-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("evil.misterhub");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&file).unwrap());
        zip.start_file(INDEX, zip::write::SimpleFileOptions::default())
            .unwrap();
        let doc = json!({ "misterhub": 1, "profiles": [{ "name": "Evil",
            "keypad": { "scene": "\\\\evil.example\\s\\a.gif" },
            "dial": { "screen": "C:/Users/someone/secret.png" },
            "keys": [
                { "key": 0, "image": "\\\\evil.example\\s\\a.png", "app_icon": "\\\\evil\\s\\a.exe" },
                { "key": 1, "image": "images/../../x.png", "icon": "picture:C:\\x.png", "app_icon": "spotify" },
            ] }] });
        zip.write_all(doc.to_string().as_bytes()).unwrap();
        zip.finish().unwrap();
        let got = import(&file, &root, &[]).unwrap();
        let p = &got.profiles[0];
        assert!(p["keypad"].get("scene").is_none(), "{p}");
        assert!(p["keys"][0].get("image").is_none(), "{p}");
        assert!(p["keys"][0].get("app_icon").is_none(), "{p}");
        assert!(p["keys"][1].get("image").is_none(), "{p}");
        assert!(p["keys"][1].get("icon").is_none(), "{p}");
        assert_eq!(p["keys"][1]["app_icon"], "spotify");
        assert!(
            got.notes.iter().any(|n| n.contains("left out")),
            "{:?}",
            got.notes
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
