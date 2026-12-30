//! The plugin catalog: Stream Deck plugins that were tried in MisterHUB, listed in the
//! gallery's repository (`plugins.json`), to add and update from Settings.
//!
//! The list holds no plugins, only where each author publishes theirs and the SHA-256 of the
//! file that was tried. A plugin is a program that can do whatever its user can; the checksum
//! says that it's the file that was tried, not what it does. A new version is offered once it's
//! on the list, with its own checksum.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

use super::{gallery, plugins};
use crate::log;
use crate::plugins::install::Package;
use crate::plugins::manifest;

const MAX_INDEX: usize = 1 << 20;
/// The largest plugin the catalog may list.
const MAX_PLUGIN: usize = 100 << 20;
const DOWNLOAD: Duration = Duration::from_secs(180);
/// The list is asked for again after this long.
const FRESH: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Deserialize)]
struct Index {
    version: u32,
    plugins: Vec<Entry>,
}

#[derive(Debug, Clone, Deserialize)]
struct Entry {
    /// The plugin's own UUID, which is also its folder's name.
    uuid: String,
    name: String,
    author: String,
    about: String,
    #[serde(default)]
    group: String,
    #[serde(default)]
    icon: Option<String>,
    version: String,
    license: String,
    /// Its repository on GitHub.
    page: String,
    /// The file, among that repository's releases.
    url: String,
    size: usize,
    sha256: String,
    /// `windows`, `macos`, `linux`.
    os: Vec<String>,
    /// Written in JavaScript that runs in Node.js.
    #[serde(default)]
    node: bool,
    /// The program or device it's for, when it does nothing without.
    #[serde(default)]
    needs: Option<String>,
}

impl Entry {
    fn check(&self) -> Result<(), &'static str> {
        let word = |s: &str| {
            s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
        };
        let repo = self.page.strip_prefix("https://github.com/");
        let repo_ok = repo
            .and_then(|r| r.split_once('/'))
            .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && word(a) && word(b));
        let file = self
            .url
            .strip_prefix(&self.page)
            .and_then(|r| r.strip_prefix("/releases/download/"));
        if self.uuid.is_empty() || !word(&self.uuid) {
            Err("its id isn't a plugin's")
        } else if !repo_ok {
            Err("its page isn't a repository on GitHub")
        } else if !file.is_some_and(|f| {
            f.split('/').count() == 2 && !f.contains(['?', '#']) && !f.contains("..")
        }) {
            Err("its file isn't among its author's releases")
        } else if self.sha256.len() != 64 || !self.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            Err("it has no checksum")
        } else if self.size == 0 || self.size > MAX_PLUGIN {
            Err("it's too big")
        } else {
            Ok(())
        }
    }

    fn here(&self) -> bool {
        self.os.iter().any(|o| o == std::env::consts::OS)
    }
}

static CACHE: Mutex<Option<(Instant, Vec<Entry>)>> = Mutex::new(None);

fn read(text: &[u8]) -> anyhow::Result<Vec<Entry>> {
    // The version first: a newer list may hold what this one can't read.
    let j: Json = serde_json::from_slice(text).context("the plugin catalog doesn't read")?;
    if j["version"].as_u64() != Some(1) {
        bail!("the plugin catalog is newer than this MisterHUB: update MisterHUB to browse it");
    }
    let idx: Index = serde_json::from_value(j).context("the plugin catalog doesn't read")?;
    debug_assert_eq!(idx.version, 1);
    for e in &idx.plugins {
        if let Err(why) = e.check() {
            bail!("the plugin catalog lists {:?}, but {why}", e.name);
        }
    }
    Ok(idx.plugins)
}

fn index() -> anyhow::Result<Vec<Entry>> {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, all)) = cache.as_ref()
        && at.elapsed() < FRESH
    {
        return Ok(all.clone());
    }
    let all = read(&gallery::fetch("plugins.json", MAX_INDEX)?)?;
    *cache = Some((Instant::now(), all.clone()));
    Ok(all)
}

/// What the catalog has for this system, with the version of those that are installed and
/// whether the catalog's is newer.
pub fn list(config: &Path) -> anyhow::Result<Json> {
    let (installed, _) = manifest::installed(&crate::plugins::dir(config));
    Ok(index()?
        .iter()
        .filter(|e| e.here())
        .map(|e| {
            let have = installed
                .iter()
                .find(|p| p.uuid.eq_ignore_ascii_case(&e.uuid))
                .map(|p| p.manifest.version.as_str());
            json!({
                "uuid": e.uuid, "name": e.name, "author": e.author, "about": e.about,
                "group": e.group, "icon": e.icon, "version": e.version, "license": e.license,
                "page": e.page, "size": e.size, "sha256": e.sha256, "node": e.node,
                "needs": e.needs, "installed": have,
                "newer": have.is_some_and(|v| crate::update::newer(&e.version, v)),
            })
        })
        .collect())
}

fn find(uuid: &str) -> anyhow::Result<Entry> {
    index()?
        .into_iter()
        .find(|e| e.uuid == uuid && e.here())
        .with_context(|| format!("the catalog has no plugin {uuid:?}"))
}

/// Its author's page, to open in the browser.
pub fn page(uuid: &str) -> anyhow::Result<String> {
    Ok(find(uuid)?.page)
}

/// `bytes`, when they're the file that was tried.
fn checked(e: &Entry, bytes: Vec<u8>) -> anyhow::Result<Package> {
    let sum: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if bytes.len() != e.size || !sum.eq_ignore_ascii_case(&e.sha256) {
        bail!(
            "{} isn't the file that was checked for the catalog, so it wasn't added. Its author may have replaced it.",
            e.name
        );
    }
    let pkg = Package::from_bytes(bytes, 0)?;
    let folder = pkg.folder.to_ascii_lowercase();
    if folder.strip_suffix(".sdplugin") != Some(e.uuid.to_ascii_lowercase().as_str()) {
        bail!("{} holds another plugin than the catalog says", e.name);
    }
    if pkg.manifest.version != e.version {
        bail!("{} holds another version than the catalog says", e.name);
    }
    Ok(pkg)
}

/// How often adding a plugin was called off.
static CALLED_OFF: AtomicU32 = AtomicU32::new(0);

/// The person gave up on the plugin being added: it isn't, unless it was already.
pub fn cancel() {
    CALLED_OFF.fetch_add(1, Ordering::SeqCst);
}

/// Download the plugin `uuid` from its author's releases, check it and add it. `sha256` is the
/// file the person was shown: nothing else is added, even if the list changed since.
pub fn add(config: &Path, uuid: &str, sha256: &str) -> anyhow::Result<Json> {
    let before = CALLED_OFF.load(Ordering::SeqCst);
    let e = find(uuid)?;
    if e.sha256 != sha256 {
        bail!("the catalog has changed: look at {} again", e.name);
    }
    let bytes = crate::http::get_bytes(&e.url, DOWNLOAD, e.size)
        .with_context(|| format!("downloading {}", e.name))?;
    let pkg = checked(&e, bytes)?;
    if CALLED_OFF.load(Ordering::SeqCst) != before {
        bail!("adding {} was called off", e.name);
    }
    log!("settings: adding {} {} from {}", e.name, e.version, e.url);
    plugins::add_package(config, &pkg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> Json {
        json!({
            "uuid": "com.example.clock", "name": "Clock", "author": "Someone", "about": "Tells the time.",
            "version": "1.2.0", "license": "MIT", "page": "https://github.com/someone/clock",
            "url": "https://github.com/someone/clock/releases/download/v1.2.0/clock.streamDeckPlugin",
            "size": 10, "sha256": "ab".repeat(32), "os": ["windows", "macos", "linux"],
        })
    }

    fn list_of(e: Json) -> anyhow::Result<Vec<Entry>> {
        read(&serde_json::to_vec(&json!({ "version": 1, "plugins": [e] })).unwrap())
    }

    #[test]
    fn a_plugin_comes_only_from_its_authors_own_releases() {
        assert_eq!(list_of(entry()).unwrap()[0].name, "Clock");
        for (field, bad) in [
            ("uuid", json!("../x")),
            ("page", json!("https://example.com/a/b")),
            ("page", json!("http://github.com/someone/clock")),
            ("page", json!("https://github.com/someone")),
            (
                "url",
                json!("https://github.com/another/clock/releases/download/v1/a.streamDeckPlugin"),
            ),
            (
                "url",
                json!("https://github.com/someone/clock-x/releases/download/v1/a.streamDeckPlugin"),
            ),
            (
                "url",
                json!("https://github.com/someone/clock/raw/main/a.streamDeckPlugin"),
            ),
            (
                "url",
                json!("https://github.com/someone/clock/releases/download/../x"),
            ),
            ("sha256", json!("ab")),
            ("size", json!(0)),
            ("size", json!(MAX_PLUGIN + 1)),
        ] {
            let mut e = entry();
            e[field] = bad.clone();
            assert!(list_of(e).is_err(), "{field} {bad}");
        }
        let newer = json!({ "version": 2, "plugins": "something else" });
        let e = read(&serde_json::to_vec(&newer).unwrap()).unwrap_err();
        assert!(e.to_string().contains("update MisterHUB"), "{e}");
    }

    /// Run with MISTERHUB_GALLERY=<folder> to download and check every plugin of a catalog before
    /// it's published.
    #[test]
    #[ignore]
    fn a_catalog_checks_out() {
        let all = index().unwrap();
        assert!(!all.is_empty());
        std::thread::scope(|s| {
            for e in &all {
                s.spawn(move || {
                    let bytes = crate::http::get_bytes(&e.url, DOWNLOAD, e.size)
                        .unwrap_or_else(|err| panic!("{}: {err:#}", e.name));
                    checked(e, bytes).unwrap_or_else(|err| panic!("{}: {err:#}", e.name));
                    println!("{} {}", e.name, e.version);
                });
            }
        });
    }

    #[test]
    fn only_the_file_that_was_checked_is_added() {
        use std::io::Write;
        let zip = |folder: &str| {
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let o = zip::write::SimpleFileOptions::default();
            z.start_file(format!("{folder}/manifest.json"), o).unwrap();
            z.write_all(br#"{"Name":"Clock","Version":"1.2.0","Actions":[]}"#)
                .unwrap();
            z.finish().unwrap().into_inner()
        };
        let of = |bytes: &[u8]| {
            let mut e = entry();
            e["size"] = json!(bytes.len());
            let sum = Sha256::digest(bytes);
            e["sha256"] = json!(sum.iter().map(|b| format!("{b:02x}")).collect::<String>());
            list_of(e).unwrap().remove(0)
        };
        let good = zip("com.example.clock.sdPlugin");
        assert!(checked(&of(&good), good.clone()).is_ok());
        let mut changed = good.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(checked(&of(&good), changed).is_err());
        let other = zip("com.example.other.sdPlugin");
        let e = checked(&of(&other), other).err().unwrap();
        assert!(e.to_string().contains("another plugin"), "{e}");
    }
}
