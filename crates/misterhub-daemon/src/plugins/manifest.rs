//! A plugin's `manifest.json`: its actions, their states and pictures, and how to start it.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::Deserialize;
use serde_json::Value as Json;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Manifest {
    #[serde(rename = "UUID")]
    pub uuid: Option<String>,
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub icon: Option<String>,
    pub code_path: Option<String>,
    pub code_path_win: Option<String>,
    #[serde(default)]
    pub code_path_mac: Option<String>,
    #[serde(rename = "Nodejs")]
    pub nodejs: Option<Json>,
    #[serde(rename = "OS", default)]
    pub os: Vec<Os>,
    pub property_inspector_path: Option<String>,
    #[serde(default)]
    pub actions: Vec<ActionDef>,
    /// Profiles that come with the plugin.
    #[serde(default)]
    pub profiles: Vec<ProfileDef>,
}

/// A profile that comes with a plugin: `<name>.streamDeckProfile` in its folder.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ProfileDef {
    pub name: String,
    pub device_type: Option<u8>,
}

impl ProfileDef {
    /// The profile's own name, without the folder it's in.
    pub fn title(&self) -> &str {
        self.name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&self.name)
            .trim()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Os {
    #[serde(default)]
    pub platform: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ActionDef {
    #[serde(rename = "UUID")]
    pub uuid: String,
    pub name: String,
    pub icon: Option<String>,
    #[serde(default)]
    pub states: Vec<StateDef>,
    pub controllers: Option<Vec<String>>,
    pub encoder: Option<EncoderDef>,
    pub property_inspector_path: Option<String>,
    #[serde(default)]
    pub disable_automatic_states: bool,
    #[serde(default = "yes")]
    pub visible_in_actions_list: bool,
    /// Whether it can be a step of a multi-action.
    #[serde(default = "yes")]
    pub supported_in_multi_actions: bool,
    pub tooltip: Option<String>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct StateDef {
    pub name: Option<String>,
    pub image: Option<String>,
    pub title: Option<String>,
    pub show_title: Option<bool>,
    pub title_alignment: Option<String>,
    pub title_color: Option<String>,
    pub font_size: Option<Json>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EncoderDef {
    /// `$A0`, `$A1`, `$B1`, `$B2`, `$C1`, `$X1` or a layout file.
    #[serde(alias = "Layout")]
    pub layout: Option<String>,
    #[serde(rename = "Icon")]
    pub icon: Option<String>,
}

impl ActionDef {
    pub fn on_keys(&self) -> bool {
        self.controllers
            .as_ref()
            .is_none_or(|c| c.iter().any(|c| c.eq_ignore_ascii_case("keypad")))
    }

    pub fn on_dials(&self) -> bool {
        self.controllers
            .as_ref()
            .is_some_and(|c| c.iter().any(|c| c.eq_ignore_ascii_case("encoder")))
    }

    /// Whether it can run as a step, or anywhere else an action goes.
    pub fn as_step(&self) -> bool {
        self.on_keys() && self.supported_in_multi_actions
    }

    /// The number of states (at least one).
    pub fn state_count(&self) -> usize {
        self.states.len().max(1)
    }

    pub fn state(&self, i: usize) -> StateDef {
        self.states.get(i).cloned().unwrap_or_default()
    }
}

/// How a plugin starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// A JavaScript file run by Node.js.
    Node(PathBuf),
    /// A program of its own.
    Exe(PathBuf),
    /// A web page, run in a hidden browser window (`MisterHUB --plugin-page`).
    Page(PathBuf),
    /// Can't run here, and why.
    No(String),
}

/// An installed plugin.
#[derive(Debug, Clone)]
pub struct Plugin {
    /// The folder, `<uuid>.sdPlugin`.
    pub dir: PathBuf,
    pub uuid: String,
    pub manifest: Manifest,
}

impl Plugin {
    /// Read the plugin in `dir`.
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        let path = dir.join("manifest.json");
        let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        let manifest = parse(&bytes)?;
        let folder = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let uuid = manifest
            .uuid
            .clone()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| folder.trim_end_matches(".sdPlugin").to_owned());
        // It names files (the plugin's log) and settings: reverse-DNS characters only.
        if uuid.is_empty()
            || uuid.len() > 200
            || uuid.starts_with('.')
            || !uuid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        {
            anyhow::bail!("its UUID {uuid:?} has characters a plugin UUID can't have");
        }
        Ok(Self {
            dir: dir.to_owned(),
            uuid,
            manifest,
        })
    }

    pub fn action(&self, uuid: &str) -> Option<&ActionDef> {
        self.manifest.actions.iter().find(|a| a.uuid == uuid)
    }

    /// How to start it on this system.
    pub fn launch(&self) -> Launch {
        let m = &self.manifest;
        // Stream Deck runs on Windows and macOS; a Linux copy can run what needs neither
        // (JavaScript and web pages), so it takes plugins made for either.
        let here = |p: &str| {
            if cfg!(windows) {
                p.eq_ignore_ascii_case("windows")
            } else if cfg!(target_os = "macos") {
                p.eq_ignore_ascii_case("mac")
            } else {
                true
            }
        };
        if !m.os.is_empty() && !m.os.iter().any(|o| here(&o.platform)) {
            let systems: Vec<&str> = m.os.iter().map(|o| o.platform.as_str()).collect();
            return Launch::No(format!("made for {} only", systems.join(" and ")));
        }
        let own = if cfg!(windows) {
            m.code_path_win.as_ref()
        } else if cfg!(target_os = "macos") {
            m.code_path_mac.as_ref()
        } else {
            None
        };
        let Some(code) = own.or(m.code_path.as_ref()) else {
            return Launch::No("its manifest names no program".into());
        };
        let Some(path) = inside(&self.dir, code) else {
            return Launch::No(format!("its program {code:?} is outside its folder"));
        };
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "js" | "mjs" | "cjs" => Launch::Node(path),
            _ if m.nodejs.is_some() => Launch::Node(path),
            "html" | "htm" => Launch::Page(path),
            "exe" if cfg!(windows) => Launch::Exe(path),
            "" if cfg!(windows) && path.with_extension("exe").is_file() => {
                Launch::Exe(path.with_extension("exe"))
            }
            // A program of its own for macOS: no extension, the system says if it runs.
            "" if cfg!(target_os = "macos") && path.is_file() => Launch::Exe(path),
            _ => Launch::No(format!(
                "its program {code:?} isn't one this system can run"
            )),
        }
    }

    /// A picture named in the manifest (given without its extension, as Stream Deck does), as a
    /// file: the @2x PNG, the PNG, the SVG, or the name as given.
    pub fn image_file(&self, name: &str) -> Option<PathBuf> {
        let base = inside(&self.dir, name)?;
        let s = base.to_string_lossy().to_string();
        [
            format!("{s}@2x.png"),
            format!("{s}.png"),
            format!("{s}.svg"),
            s.clone(),
        ]
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
    }

    /// The property inspector page of `action`, relative to the plugin folder.
    pub fn inspector(&self, action: &ActionDef) -> Option<String> {
        action
            .property_inspector_path
            .clone()
            .or_else(|| self.manifest.property_inspector_path.clone())
            .filter(|p| inside(&self.dir, p).is_some_and(|f| f.is_file()))
            .map(|p| p.replace('\\', "/"))
    }
}

/// `rel` within `dir`, refusing anything that climbs out of it.
pub fn inside(dir: &Path, rel: &str) -> Option<PathBuf> {
    // Plugins made on Windows may write paths with backslashes.
    #[cfg(unix)]
    let rel = &rel.replace('\\', "/");
    let rel = Path::new(rel.trim());
    let mut out = dir.to_path_buf();
    for c in rel.components() {
        match c {
            std::path::Component::Normal(p) => out.push(p),
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    (out != dir).then_some(out)
}

/// A manifest's bytes: UTF-8 JSON, possibly with a byte order mark.
pub fn parse(bytes: &[u8]) -> anyhow::Result<Manifest> {
    if bytes.starts_with(b"ELGATO") {
        bail!(
            "its files are encrypted for Elgato's own Stream Deck app (a protected Marketplace \
             plugin), so other apps can't run it"
        );
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    serde_json::from_slice(bytes).context("its manifest.json isn't valid")
}

/// Every plugin installed under `dir`, with those that can't be read and why.
pub fn installed(dir: &Path) -> (Vec<Plugin>, Vec<(PathBuf, String)>) {
    let mut ok = Vec::new();
    let mut bad = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (ok, bad);
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("sdPlugin"))
        })
        .collect();
    dirs.sort();
    for d in dirs {
        match Plugin::load(&d) {
            // Two with one UUID would share settings and each other's controls: the first wins.
            Ok(p)
                if ok
                    .iter()
                    .any(|o: &Plugin| o.uuid.eq_ignore_ascii_case(&p.uuid)) =>
            {
                bad.push((d, format!("another plugin already has the UUID {}", p.uuid)));
            }
            Ok(p) => ok.push(p),
            Err(e) => bad.push((d, format!("{e:#}"))),
        }
    }
    (ok, bad)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "Name": "Counter", "Author": "Someone", "Version": "1.0.0", "SDKVersion": 2,
        "CodePath": "bin/plugin.js", "Nodejs": { "Version": "20" },
        "OS": [{ "Platform": "windows", "MinimumVersion": "10" }],
        "Actions": [
            { "UUID": "com.example.counter.count", "Name": "Count", "Icon": "imgs/count",
              "States": [{ "Image": "imgs/key", "Title": "0", "TitleAlignment": "middle" }, {}] },
            { "UUID": "com.example.counter.dial", "Name": "Dial", "Controllers": ["Encoder"],
              "Encoder": { "layout": "$B1" } }
        ]
    }"#;

    #[test]
    fn reads_a_manifest() {
        let mut bytes = b"\xEF\xBB\xBF".to_vec();
        bytes.extend_from_slice(SAMPLE.as_bytes());
        let m = parse(&bytes).unwrap();
        assert_eq!(m.name, "Counter");
        assert_eq!(m.actions.len(), 2);
        assert!(m.actions[0].on_keys() && !m.actions[0].on_dials());
        assert!(!m.actions[1].on_keys() && m.actions[1].on_dials());
        assert_eq!(m.actions[0].state_count(), 2);
        assert_eq!(
            m.actions[1].encoder.as_ref().unwrap().layout.as_deref(),
            Some("$B1")
        );
        let p = Plugin {
            dir: PathBuf::from(r"C:\p\com.example.counter.sdPlugin"),
            uuid: "com.example.counter".into(),
            manifest: m,
        };
        // Made for Windows only: Macs pass, other systems try it.
        #[cfg(target_os = "macos")]
        assert_eq!(p.launch(), Launch::No("made for windows only".into()));
        #[cfg(not(target_os = "macos"))]
        assert_eq!(
            p.launch(),
            Launch::Node(p.dir.join("bin").join("plugin.js"))
        );
        let mut page = p.clone();
        page.manifest.code_path = Some("app.html".into());
        page.manifest.nodejs = None;
        page.manifest.os.clear();
        assert_eq!(page.launch(), Launch::Page(p.dir.join("app.html")));
        assert!(parse(b"ELGATO\x01....").is_err());
    }

    #[test]
    fn paths_stay_inside() {
        let d = Path::new(r"C:\p\x.sdPlugin");
        assert_eq!(inside(d, "a/b.png"), Some(d.join("a").join("b.png")));
        assert_eq!(inside(d, "./a.html"), Some(d.join("a.html")));
        assert!(inside(d, "../y/a.png").is_none());
        #[cfg(windows)]
        assert!(inside(d, r"C:\Windows\x.exe").is_none());
        #[cfg(unix)]
        {
            assert!(inside(d, "/etc/x").is_none());
            assert!(inside(d, r"..\y\a.png").is_none());
            assert_eq!(inside(d, r"a\b.png"), Some(d.join("a").join("b.png")));
        }
        assert!(inside(d, "").is_none());
    }
}
