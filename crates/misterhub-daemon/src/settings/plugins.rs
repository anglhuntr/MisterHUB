//! The settings window's side of Stream Deck plugins: listing them, queueing installs and
//! removals for the service, and serving their files and settings pages.
//!
//! Plugin files are served from an origin of their own ([`ORIGIN`]), so a
//! plugin's settings page can't reach into the settings window. Each HTML page gets a small
//! script that connects it to the service once it has loaded, as Stream Deck does.

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde_json::{Value as Json, json};
use wry::http::{Request, Response, header};

use crate::mhz::Imported;
use crate::plugins::install::{self, Package};
use crate::plugins::manifest::{self, Launch, Plugin, ProfileDef};
use crate::plugins::{self as pl, host};
use crate::streamdeck;

/// Where plugin files are served from (see [`super::PAGE_ORIGIN`]).
#[cfg(windows)]
pub const ORIGIN: &str = "http://mhplugin.localhost";
#[cfg(not(windows))]
pub const ORIGIN: &str = "mhplugin://localhost";

/// What the service last wrote in `plugin-host.json`, if it is still running.
fn host_status(config: &Path) -> Option<Json> {
    let text = std::fs::read_to_string(pl::status_path(config)).ok()?;
    let j: Json = serde_json::from_str(&text).ok()?;
    let pid = j["pid"].as_u64()? as u32;
    alive(pid).then_some(j)
}

#[cfg(unix)]
fn alive(pid: u32) -> bool {
    // Signal 0 only checks that the process is there.
    libc::pid_t::try_from(pid).is_ok_and(|p| unsafe { libc::kill(p, 0) } == 0)
}

#[cfg(windows)]
fn alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
        let _ = CloseHandle(h);
        ok
    }
}

/// `C:\...\x.sdPlugin\imgs\a.png` → its address under [`ORIGIN`].
fn url_of(plugin: &Plugin, file: &Path) -> Option<String> {
    let folder = plugin.dir.file_name()?.to_str()?;
    let rel = file.strip_prefix(&plugin.dir).ok()?;
    let rel = rel.to_string_lossy().replace('\\', "/");
    Some(format!("{ORIGIN}/{}/{}", encode(folder), encode(&rel)))
}

pub(super) fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Installed plugins with their actions, Node.js, and whether the service is running them.
pub fn list(config: &Path) -> Json {
    let dir = pl::dir(config);
    let (plugins, broken) = manifest::installed(&dir);
    let status = host_status(config);
    let needs_node = plugins
        .iter()
        .any(|p| matches!(p.launch(), Launch::Node(_)));
    let node = install::find_node();
    let pending = [pl::incoming_dir(config), pl::removing_dir(config)]
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .map(|rd| rd.flatten().count())
        .sum::<usize>();
    let list: Vec<Json> = plugins
        .iter()
        .map(|p| {
            let m = &p.manifest;
            let icon = m
                .icon
                .as_deref()
                .and_then(|i| p.image_file(i))
                .and_then(|f| url_of(p, &f));
            let (run, problem) = match p.launch() {
                Launch::Node(_) if node.is_none() => ("node", Some("needs Node.js".to_owned())),
                Launch::Node(_) => ("node", None),
                Launch::Exe(_) => ("program", None),
                Launch::Page(_) => ("page", None),
                Launch::No(why) => ("no", Some(why)),
            };
            let state = status.as_ref().map(|s| &s["plugins"][&p.uuid]);
            let problem = state
                .and_then(|s| s["problem"].as_str().map(str::to_owned))
                .or(problem);
            let actions: Vec<Json> = m
                .actions
                .iter()
                .filter(|a| a.visible_in_actions_list)
                .map(|a| {
                    let icon = a
                        .icon
                        .as_deref()
                        .or(a.states.first().and_then(|s| s.image.as_deref()))
                        .and_then(|i| p.image_file(i))
                        .and_then(|f| url_of(p, &f));
                    let key_image = a
                        .states
                        .first()
                        .and_then(|s| s.image.as_deref())
                        .and_then(|i| p.image_file(i))
                        .and_then(|f| url_of(p, &f));
                    json!({
                        "uuid": a.uuid,
                        "name": a.name,
                        "icon": icon,
                        "keyImage": key_image.or(icon.clone()),
                        "title": a.states.first().and_then(|s| s.title.clone()),
                        "keys": a.on_keys(),
                        "dials": a.on_dials(),
                        "inspector": p.inspector(a).is_some(),
                        "tooltip": a.tooltip,
                        "steps": a.as_step(),
                        "states": a.states.iter().map(|s| s.name.as_ref().or(s.title.as_ref())).collect::<Vec<_>>(),
                    })
                })
                .collect();
            json!({
                "uuid": p.uuid,
                "folder": p.dir.file_name().map(|n| n.to_string_lossy().into_owned()),
                "name": m.name,
                "author": m.author,
                "version": m.version,
                "description": m.description,
                "icon": icon,
                "run": run,
                "problem": problem,
                "running": state.and_then(|s| s["running"].as_bool()).unwrap_or(false),
                "actions": actions,
                "profiles": for_us(p).iter().map(|(d, _)| d.title()).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "service": status.is_some(),
        "folder": dir.display().to_string(),
        "plugins": list,
        "broken": broken.iter().map(|(d, why)| json!({
            "folder": d.file_name().map(|n| n.to_string_lossy().into_owned()),
            "problem": why,
        })).collect::<Vec<_>>(),
        "pending": pending,
        "needsNode": needs_node,
        "node": node.map(|(p, v)| json!({ "path": p.display().to_string(), "version": v })),
    })
}

/// Add the plugin in `file`: checked here, unpacked by the service (which stops an older
/// copy first), or here when the service isn't running.
pub fn add(config: &Path, file: &Path) -> anyhow::Result<Json> {
    add_package(config, &Package::open(file)?)
}

/// The same for one that's read already.
pub fn add_package(config: &Path, pkg: &Package) -> anyhow::Result<Json> {
    let m = &pkg.manifest;
    if let Launch::No(why) = (Plugin {
        dir: pl::dir(config).join(&pkg.folder),
        uuid: String::new(),
        manifest: m.clone(),
    })
    .launch()
    {
        bail!("{} can't run on this PC: {why}", m.name);
    }
    let info = json!({ "name": m.name, "version": m.version, "author": m.author });
    if host_status(config).is_some() {
        let dir = pl::incoming_dir(config);
        std::fs::create_dir_all(&dir)?;
        let name = format!("{}.streamDeckPlugin", pkg.folder);
        // Whole before it has its name, as the service may look at any time.
        let part = pl::dir(config).join(format!(".{}.part", pkg.folder));
        std::fs::write(&part, pkg.bytes())
            .and_then(|()| std::fs::rename(&part, dir.join(name)))
            .context("handing it to MisterHUB")?;
        Ok(json!({ "queued": true, "plugin": info }))
    } else {
        pkg.install(&pl::dir(config))?;
        Ok(json!({ "queued": false, "plugin": info }))
    }
}

/// Remove the plugin `uuid`: by the service, which stops it first, or here.
pub fn remove(config: &Path, uuid: &str) -> anyhow::Result<Json> {
    let (plugins, _) = manifest::installed(&pl::dir(config));
    let p = plugins
        .iter()
        .find(|p| p.uuid == uuid)
        .context("no such plugin")?;
    if host_status(config).is_some() {
        let dir = pl::removing_dir(config);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(&p.uuid), b"")?;
        Ok(json!({ "queued": true }))
    } else {
        std::fs::remove_dir_all(&p.dir)?;
        Ok(json!({ "queued": false }))
    }
}

/// The profiles that come with `p` and suit this hub: those for a Stream Deck +, which plugins
/// take it for, else for a Stream Deck of 15 keys, else any.
fn for_us(p: &Plugin) -> Vec<(&ProfileDef, PathBuf)> {
    let mut all: Vec<(&ProfileDef, PathBuf)> = Vec::new();
    for d in &p.manifest.profiles {
        let rel = format!("{}.streamDeckProfile", d.name.replace('\\', "/"));
        if let Some(f) = manifest::inside(&p.dir, &rel).filter(|f| f.is_file())
            && !all.iter().any(|(other, _)| other.name == d.name)
        {
            all.push((d, f));
        }
    }
    for kind in [pl::DEVICE_TYPE, 0] {
        if all.iter().any(|(d, _)| d.device_type == Some(kind)) {
            all.retain(|(d, _)| d.device_type == Some(kind));
            break;
        }
    }
    all
}

/// The UUIDs of every installed plugin's actions.
pub fn action_ids(config: &Path) -> HashSet<String> {
    let (plugins, _) = manifest::installed(&pl::dir(config));
    plugins
        .iter()
        .flat_map(|p| p.manifest.actions.iter().map(|a| a.uuid.clone()))
        .collect()
}

/// The profiles that come with the plugin `uuid` and aren't among `taken` yet.
pub fn profiles(config: &Path, uuid: &str, taken: &[String]) -> anyhow::Result<Imported> {
    let (plugins, _) = manifest::installed(&pl::dir(config));
    let p = plugins
        .iter()
        .find(|p| p.uuid == uuid)
        .context("no such plugin")?;
    let actions = action_ids(config);
    let folder = config.parent().unwrap_or(Path::new("."));
    let mut taken = taken.to_vec();
    let mut all = Imported::default();
    for (d, file) in for_us(p) {
        let name = d.title();
        if taken.iter().any(|t| t.eq_ignore_ascii_case(name)) {
            continue;
        }
        match streamdeck::from_file(&file, folder, &taken, Some(name), &actions) {
            Ok(got) => {
                let got = streamdeck::tidy(got);
                let names = got.profiles.iter().filter_map(|p| p["name"].as_str());
                taken.extend(names.map(str::to_owned));
                all.profiles.extend(got.profiles);
                all.notes.extend(got.notes);
                all.ids.extend(got.ids);
                all.plugin_settings.extend(got.plugin_settings);
            }
            Err(e) => all.notes.push(format!("{name}: {e:#}")),
        }
    }
    streamdeck::link(&mut all);
    Ok(all)
}

/// Hand settings for new uses of plugin actions to the service, which keeps them all.
pub fn keep_settings(config: &Path, settings: &[(String, Json)]) -> anyhow::Result<()> {
    if settings.is_empty() {
        return Ok(());
    }
    let dir = pl::new_settings_dir(config);
    std::fs::create_dir_all(&dir)?;
    for (id, s) in settings {
        // It names a file.
        if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            bail!("a plugin action's id isn't one of ours: {id:?}");
        }
        // Passwords and keys are among them: only this account may read the file. It gets its
        // name once it's whole, as the service may look at any time.
        let part = dir.with_file_name(format!(".settings-{id}.part"));
        crate::desktop::write_private(&part, s.to_string().as_bytes())?;
        std::fs::rename(&part, dir.join(format!("{id}.json")))?;
    }
    Ok(())
}

/// Give each new use of a plugin action (the second id) the settings of the one it was copied
/// from (the first).
pub fn copy_settings(config: &Path, pairs: &[(String, String)]) -> anyhow::Result<()> {
    let read =
        |f: &Path| -> Option<Json> { serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok() };
    let kept = read(&pl::settings_path(config)).unwrap_or_default();
    let new = pl::new_settings_dir(config);
    let mut out: Vec<(String, Json)> = Vec::new();
    for (from, to) in pairs {
        let own = |id: &str| id.bytes().all(|b| b.is_ascii_alphanumeric());
        // A copy of a copy may still be on its way.
        let settings = out
            .iter()
            .find(|(id, _)| id == from)
            .map(|(_, s)| s.clone())
            .or_else(|| {
                own(from)
                    .then(|| read(&new.join(format!("{from}.json"))))
                    .flatten()
            })
            .unwrap_or_else(|| kept["actions"][from].clone());
        if settings.is_object() {
            out.push((to.clone(), settings));
        }
    }
    keep_settings(config, &out)
}

/// What a settings page needs to connect: its address, and the arguments Stream Deck passes to
/// `connectElgatoStreamDeckSocket`.
pub fn inspector(config: &Path, action: &str, id: &str, step: bool) -> anyhow::Result<Json> {
    let status = host_status(config).context(
        "MisterHUB isn't running, so this action's settings can't open. Start it from the Start menu or the tray.",
    )?;
    let (plugins, _) = manifest::installed(&pl::dir(config));
    let (p, a) = plugins
        .iter()
        .find_map(|p| p.action(action).map(|a| (p, a)))
        .context("the plugin for this action isn't installed")?;
    let page = p.inspector(a).context("this action has no settings")?;
    let file = manifest::inside(&p.dir, &page).context("bad settings page")?;
    let src = url_of(p, &file).context("bad settings page")?;
    let secret = status["secret"].as_str().unwrap_or("");
    let uuid = format!("pi:{secret}:{id}:{action}");
    let settings = std::fs::read_to_string(pl::settings_path(config))
        .ok()
        .and_then(|t| serde_json::from_str::<Json>(&t).ok())
        .map(|j| j["actions"][id].clone())
        .filter(Json::is_object)
        .unwrap_or_else(|| json!({}));
    Ok(json!({
        "src": src,
        "port": status["port"],
        "uuid": uuid,
        "event": "registerPropertyInspector",
        "info": host::info(p),
        "actionInfo": {
            "action": action,
            "context": uuid,
            "device": pl::DEVICE_ID,
            "payload": {
                "settings": settings,
                "coordinates": { "column": 0, "row": 0 },
                "controller": if a.on_keys() { "Keypad" } else { "Encoder" },
                "isInMultiAction": step,
            },
        },
    }))
}

/// Fetch Node.js (in the background; this blocks).
pub fn get_node() -> anyhow::Result<Json> {
    let (path, version) = install::fetch_node()?;
    Ok(json!({ "path": path.display().to_string(), "version": version }))
}

/// Connects a settings page once it has loaded, from the arguments in its address's `#`.
const BOOTSTRAP: &str = "<script>window.addEventListener('load',function(){var h=location.hash.slice(1);if(!h)return;try{var a=JSON.parse(decodeURIComponent(h));if(typeof window.connectElgatoStreamDeckSocket==='function'){window.connectElgatoStreamDeckSocket(a.port,a.uuid,a.event,JSON.stringify(a.info),JSON.stringify(a.actionInfo));}else{console.warn('MisterHUB: this page has no connectElgatoStreamDeckSocket');}}catch(e){console.error(e);}});</script>";

/// A file of an installed plugin, for `http://mhplugin.localhost/<folder>/<path>`.
pub fn serve(config: &Path, req: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let path = super::percent_decode(req.uri().path());
    let path = path.trim_start_matches('/');
    let Some((folder, rel)) = path.split_once('/') else {
        return super::status(404);
    };
    match file_of(config, folder, rel) {
        Some(file) => file_response(&file),
        None => super::status(404),
    }
}

/// A plugin's file, with web pages set to connect once loaded (see [`BOOTSTRAP`]).
pub(super) fn file_response(file: &Path) -> Response<Cow<'static, [u8]>> {
    let Ok(mut bytes) = std::fs::read(file) else {
        return super::status(404);
    };
    let ext = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "html" | "htm" => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let text = match text.rfind("</body>") {
                Some(i) => format!("{}{BOOTSTRAP}{}", &text[..i], &text[i..]),
                None => format!("{text}{BOOTSTRAP}"),
            };
            bytes = text.into_bytes();
            "text/html; charset=utf-8"
        }
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Cow::Owned(bytes))
        .unwrap_or_else(|_| super::status(500))
}

/// `rel` inside the installed plugin folder `folder`, and nothing outside it.
fn file_of(config: &Path, folder: &str, rel: &str) -> Option<PathBuf> {
    if folder.contains(['\\', ':']) || !folder.to_ascii_lowercase().ends_with(".sdplugin") {
        return None;
    }
    let dir = pl::dir(config).join(folder);
    let file = manifest::inside(&dir, rel)?;
    file.is_file().then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_files_stay_inside() {
        let cfg = std::env::temp_dir()
            .join(format!("mh-plugfiles-{}", std::process::id()))
            .join("config.toml");
        let dir = pl::dir(&cfg).join("com.t.sdPlugin");
        std::fs::create_dir_all(dir.join("ui")).unwrap();
        std::fs::write(dir.join("ui").join("pi.html"), "<body>x</body>").unwrap();
        assert!(file_of(&cfg, "com.t.sdPlugin", "ui/pi.html").is_some());
        assert!(file_of(&cfg, "com.t.sdPlugin", "../../config.toml").is_none());
        assert!(file_of(&cfg, "..", "config.toml").is_none());
        assert!(file_of(&cfg, "com.t.sdPlugin", "ui/none.html").is_none());
        assert_eq!(encode("a b/c%.png"), "a%20b/c%25.png");
        let _ = std::fs::remove_dir_all(cfg.parent().unwrap());
    }

    #[test]
    fn copies_take_their_settings_along() {
        let folder = std::env::temp_dir().join(format!("mh-plugcopy-{}", std::process::id()));
        let cfg = folder.join("config.toml");
        std::fs::create_dir_all(&folder).unwrap();
        let kept = json!({ "actions": { "a": { "n": 1 } } });
        std::fs::write(pl::settings_path(&cfg), kept.to_string()).unwrap();
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        let read = |id: &str| -> Option<Json> {
            let f = pl::new_settings_dir(&cfg).join(format!("{id}.json"));
            serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok()
        };
        copy_settings(&cfg, &[pair("a", "b"), pair("none", "c"), pair("b", "d")]).unwrap();
        assert_eq!(read("b"), Some(json!({ "n": 1 })));
        assert_eq!(read("c"), None);
        assert_eq!(read("d"), Some(json!({ "n": 1 })));
        // A copy of one still on its way; and an id that would leave the folder.
        copy_settings(&cfg, &[pair("d", "e")]).unwrap();
        assert_eq!(read("e"), Some(json!({ "n": 1 })));
        assert!(copy_settings(&cfg, &[pair("a", "../../x")]).is_err());
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_plugins_profiles_for_this_hub_are_offered() {
        let folder = std::env::temp_dir().join(format!("mh-plugprof-{}", std::process::id()));
        let cfg = folder.join("config.toml");
        let dir = pl::dir(&cfg).join("com.t.sdPlugin");
        std::fs::create_dir_all(dir.join("profiles")).unwrap();
        let manifest = json!({ "Name": "T", "Version": "1.0", "CodePath": "t.exe", "Actions": [
            { "UUID": "com.t.do", "Name": "Do", "States": [{ "Image": "x" }] } ],
            "Profiles": [
                { "Name": "profiles/Small", "DeviceType": 0 }, { "Name": "profiles/Plus", "DeviceType": 7 },
                { "Name": "profiles/Gone", "DeviceType": 7 }, { "Name": "../../out", "DeviceType": 7 } ] });
        std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
        for name in ["Small", "Plus"] {
            let f = std::fs::File::create(
                dir.join("profiles")
                    .join(format!("{name}.streamDeckProfile")),
            );
            let mut zip = zip::ZipWriter::new(f.unwrap());
            zip.start_file("manifest.json", zip::write::SimpleFileOptions::default())
                .unwrap();
            let page = json!({ "Name": "Other name", "Actions": {
                "0,0": { "UUID": "com.t.do", "Settings": { "n": 1 }, "States": [{}] } } });
            std::io::Write::write_all(&mut zip, page.to_string().as_bytes()).unwrap();
            zip.finish().unwrap();
        }
        let got = profiles(&cfg, "com.t", &[]).unwrap();
        assert_eq!(got.profiles.len(), 1);
        assert_eq!(got.profiles[0]["name"], "Plus");
        let pa = &got.profiles[0]["keys"][0]["plugin"];
        assert_eq!(pa["action"], "com.t.do");
        let id = pa["id"].as_str().unwrap();
        // Kept only once they're really added.
        let kept = pl::new_settings_dir(&cfg).join(format!("{id}.json"));
        assert!(!kept.exists());
        keep_settings(&cfg, &got.plugin_settings).unwrap();
        assert!(kept.is_file());
        assert!(
            profiles(&cfg, "com.t", &["plus".into()])
                .unwrap()
                .profiles
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(folder);
    }
}
