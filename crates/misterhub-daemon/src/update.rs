//! Finding out about a newer MisterHUB, and installing it when asked.
//!
//! Once a day MisterHUB asks GitHub's public list of releases for the newest one. The request
//! carries nothing about the PC or its user beyond what every web request does (the address
//! it comes from); `update_check = false` in config.toml stops it. The answer is kept in
//! `%LOCALAPPDATA%\MisterHUB\update.json` for a day, shared by the service and Settings.
//!
//! Installing downloads the release's setup from GitHub, checks it against the SHA-256 that
//! GitHub lists for it, and starts it. The setup quits MisterHUB (`MisterHUB --quit`),
//! replaces it, and starts it again. If the settings window was open, it opens again too, on the
//! page it was on: a note left beside the other files says so ([`take_reopen`]).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use sha2::{Digest, Sha256};

use crate::log;

/// This copy's version.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const LATEST: &str = "https://api.github.com/repos/anglhuntr/MisterHUB/releases/latest";
/// Release pages and setups are only ever taken from here.
const RELEASES: &str = "https://github.com/anglhuntr/MisterHUB/releases/";
/// How long an answer is good for.
pub const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Left behind when a setup starts while the settings window is open, for the new copy.
const REOPEN: &str = "reopen-settings";
/// How old that note may be: a setup that was stopped partway leaves one nobody comes for.
const REOPEN_WITHIN: Duration = Duration::from_secs(15 * 60);
/// A setup bigger than this is refused.
const MAX_SETUP: usize = 200 << 20;

/// A release, as GitHub lists it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Release {
    /// "0.2.0", without the tag's "v".
    pub version: String,
    /// Its page on GitHub, with what changed.
    pub page: String,
    /// Where its setup downloads from, if it has one.
    pub setup: Option<String>,
    /// The setup's SHA-256 (hex), as GitHub lists it.
    pub sha256: Option<String>,
}

impl Release {
    /// Whether this release is newer than the running copy.
    pub fn is_newer(&self) -> bool {
        newer(&self.version, CURRENT)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Cache {
    /// When GitHub was last asked, in seconds since 1970.
    checked: u64,
    latest: Option<Release>,
}

static ENABLED: AtomicBool = AtomicBool::new(true);
/// A newer release the service found, for the tray menu.
static FOUND: Mutex<Option<Release>> = Mutex::new(None);
/// Counts changes to `FOUND` and `STATE`, so the tray knows when to relabel.
static CHANGES: AtomicUsize = AtomicUsize::new(0);
static STATE: AtomicU8 = AtomicU8::new(IDLE);
const IDLE: u8 = 0;
const DOWNLOADING: u8 = 1;

/// Follow `update_check` in config.toml.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::SeqCst);
}

/// The newer release the service has found, if any.
pub fn found() -> Option<Release> {
    FOUND.lock().ok()?.clone()
}

/// Whether the setup is being downloaded.
pub fn downloading() -> bool {
    STATE.load(Ordering::SeqCst) == DOWNLOADING
}

pub fn changes() -> usize {
    CHANGES.load(Ordering::SeqCst)
}

fn cache_path() -> Option<PathBuf> {
    crate::dirs::local().map(|d| d.join("update.json"))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What was found last time, however old.
pub fn cached() -> Option<Release> {
    let text = std::fs::read_to_string(cache_path()?).ok()?;
    serde_json::from_str::<Cache>(&text).ok()?.latest
}

/// The newest release: from the last answer if GitHub was asked within `max_age`, otherwise
/// from GitHub. None when there are no releases yet.
pub fn latest(max_age: Duration) -> anyhow::Result<Option<Release>> {
    let path = cache_path();
    if let Some(p) = &path
        && let Ok(text) = std::fs::read_to_string(p)
        && let Ok(c) = serde_json::from_str::<Cache>(&text)
        // One from the future is from a clock that was wrong.
        && now().checked_sub(c.checked).is_some_and(|age| age < max_age.as_secs())
    {
        return Ok(c.latest);
    }
    let (status, body) = crate::http::request(
        "GET",
        LATEST,
        &[
            ("Accept", "application/vnd.github+json"),
            ("X-GitHub-Api-Version", "2022-11-28"),
        ],
        None,
        Duration::from_secs(15),
        1 << 20,
    )?;
    let latest = match status {
        200 => Some(parse(
            &serde_json::from_slice(&body).context("GitHub's answer")?,
        )?),
        404 => None, // no releases yet
        n => bail!("GitHub answered {n}"),
    };
    if let Some(p) = &path {
        let c = Cache {
            checked: now(),
            latest: latest.clone(),
        };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, serde_json::to_string_pretty(&c)?);
    }
    Ok(latest)
}

/// A release from GitHub's description of it.
fn parse(r: &Json) -> anyhow::Result<Release> {
    let tag = r["tag_name"].as_str().context("the release has no tag")?;
    let version = tag.trim_start_matches(['v', 'V']).to_owned();
    if numbers(&version).is_none() {
        bail!("the release's tag {tag:?} isn't a version");
    }
    let page = r["html_url"]
        .as_str()
        .filter(|u| u.starts_with(RELEASES))
        .map_or_else(|| format!("{RELEASES}tag/{tag}"), str::to_owned);
    let asset = r["assets"].as_array().and_then(|a| {
        a.iter().find(|x| {
            x["name"].as_str().is_some_and(|n| {
                let n = n.to_ascii_lowercase();
                n.starts_with("misterhub-setup") && n.ends_with(".exe")
            })
        })
    });
    let setup = asset
        .and_then(|x| x["browser_download_url"].as_str())
        .filter(|u| u.starts_with(&format!("{RELEASES}download/")))
        .map(str::to_owned);
    let sha256 = asset
        .and_then(|x| x["digest"].as_str())
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase);
    Ok(Release {
        version,
        page,
        setup,
        sha256,
    })
}

/// "1.2.3" as numbers; a "-beta" or "+build" ending is left out.
fn numbers(v: &str) -> Option<Vec<u64>> {
    let core = v.split(['-', '+']).next()?;
    core.split('.').map(|p| p.parse().ok()).collect()
}

/// Whether version `a` is newer than `b`.
pub fn newer(a: &str, b: &str) -> bool {
    match (numbers(a), numbers(b)) {
        (Some(mut x), Some(mut y)) => {
            let n = x.len().max(y.len());
            x.resize(n, 0);
            y.resize(n, 0);
            x > y
        }
        _ => false,
    }
}

/// In the service: look a minute after start, then every few hours (the saved answer keeps
/// GitHub to once a day), and say when there is something newer.
pub fn watch(stop: Arc<AtomicBool>) {
    let spawned = std::thread::Builder::new()
        .name("updates".into())
        .spawn(move || {
            let mut wait = Duration::from_secs(60);
            loop {
                let until = std::time::Instant::now() + wait;
                while std::time::Instant::now() < until {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
                wait = Duration::from_secs(6 * 60 * 60);
                if !ENABLED.load(Ordering::SeqCst) {
                    continue;
                }
                match latest(DAY) {
                    Ok(Some(r)) if r.is_newer() => {
                        let mut f = FOUND.lock().unwrap_or_else(|e| e.into_inner());
                        if f.as_ref() != Some(&r) {
                            log!("MisterHUB {} is out: {}", r.version, r.page);
                            *f = Some(r);
                            CHANGES.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                    Ok(_) => {}
                    Err(e) => log!("checking for a newer MisterHUB: {e:#}"),
                }
            }
        });
    if let Err(e) = spawned {
        log!("checking for a newer MisterHUB: {e}");
    }
}

/// Download `r`'s setup, check it and start it. With no setup or no checksum to check it
/// against, opens the release's page instead, to download it by hand. Whether the setup started.
pub fn install(r: &Release) -> anyhow::Result<bool> {
    // A portable copy is replaced by hand, from the release's zip; on macOS and Linux every
    // copy is (the setup is Windows').
    let installs_itself = cfg!(windows) && crate::dirs::portable().is_none();
    let (Some(url), Some(want), true) = (&r.setup, &r.sha256, installs_itself) else {
        open_page(r);
        return Ok(false);
    };
    STATE.store(DOWNLOADING, Ordering::SeqCst);
    CHANGES.fetch_add(1, Ordering::SeqCst);
    let result = download_and_start(r, url, want);
    STATE.store(IDLE, Ordering::SeqCst);
    CHANGES.fetch_add(1, Ordering::SeqCst);
    result.map(|()| true)
}

fn download_and_start(r: &Release, url: &str, want: &str) -> anyhow::Result<()> {
    log!("downloading MisterHUB {} from {url}", r.version);
    let bytes = crate::http::get_bytes(url, Duration::from_secs(600), MAX_SETUP)?;
    let got = hex(&Sha256::digest(&bytes));
    if got != want {
        bail!("the download doesn't match the checksum GitHub lists for it, so it wasn't run");
    }
    let dir = crate::dirs::local()
        .map(|d| d.join("updates"))
        .context("%LOCALAPPDATA% is not set")?;
    // Older setups have done their job.
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(format!("MisterHUB-Setup-{}.exe", r.version));
    std::fs::write(&file, &bytes).with_context(|| format!("writing {}", file.display()))?;
    log!("starting {}", file.display());
    // A small progress window, no questions; the setup starts MisterHUB again when it's done.
    std::process::Command::new(&file)
        .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
        .spawn()
        .with_context(|| format!("starting {}", file.display()))?;
    if crate::settings::is_open()
        && let Some(note) = crate::dirs::local().map(|d| d.join(REOPEN))
        && let Err(e) = std::fs::write(&note, now().to_string())
    {
        log!("Settings won't open again after the update: {e}");
    }
    Ok(())
}

/// Whether the settings window was open when the update that led to this start began. Said once:
/// the note about it is gone afterwards.
pub fn take_reopen() -> bool {
    let Some(note) = crate::dirs::local().map(|d| d.join(REOPEN)) else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(&note) else {
        return false;
    };
    let _ = std::fs::remove_file(&note);
    reopens(&text, now())
}

/// Whether a note holding `text` still counts at `now` (both in seconds since 1970).
fn reopens(text: &str, now: u64) -> bool {
    text.trim()
        .parse::<u64>()
        .ok()
        .and_then(|at| now.checked_sub(at))
        .is_some_and(|age| age <= REOPEN_WITHIN.as_secs())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Open the release's page in the browser.
pub fn open_page(r: &Release) {
    if !r.page.starts_with(RELEASES) {
        return;
    }
    crate::desktop::open(&r.page);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("0.2.0", "0.1.0"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("1.0", "0.99.1"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.1.1"));
        assert!(!newer("0.2.0-beta", "0.2.0"));
        assert!(!newer("garbage", "0.1.0"));
    }

    #[test]
    fn settings_reopens_only_after_an_update_just_now() {
        assert!(reopens("1000", 1000));
        assert!(reopens("1000\n", 1000 + 15 * 60));
        assert!(!reopens("1000", 1001 + 15 * 60), "from a setup long ago");
        assert!(!reopens("1000", 999), "from a clock that was wrong");
        assert!(!reopens("", 1000));
    }

    #[test]
    fn a_release_is_read_from_github() {
        let sum = "AB".repeat(32);
        let r = parse(&serde_json::json!({
            "tag_name": "v0.3.1",
            "html_url": "https://github.com/anglhuntr/MisterHUB/releases/tag/v0.3.1",
            "assets": [
                { "name": "MisterHUB-0.3.1-windows-x64.zip",
                  "browser_download_url": "https://github.com/anglhuntr/MisterHUB/releases/download/v0.3.1/MisterHUB-0.3.1-windows-x64.zip" },
                { "name": "MisterHUB-Setup-0.3.1.exe", "digest": format!("sha256:{sum}"),
                  "browser_download_url": "https://github.com/anglhuntr/MisterHUB/releases/download/v0.3.1/MisterHUB-Setup-0.3.1.exe" },
            ],
        }))
        .unwrap();
        assert_eq!(r.version, "0.3.1");
        assert!(r.setup.unwrap().ends_with("/MisterHUB-Setup-0.3.1.exe"));
        assert_eq!(r.sha256.unwrap(), "ab".repeat(32));
    }

    #[test]
    fn setups_from_anywhere_else_are_ignored() {
        let r = parse(&serde_json::json!({
            "tag_name": "v9.0.0",
            "html_url": "https://example.com/release",
            "assets": [{ "name": "MisterHUB-Setup-9.0.0.exe", "digest": format!("sha256:{}", "0".repeat(64)),
                         "browser_download_url": "https://example.com/MisterHUB-Setup-9.0.0.exe" }],
        }))
        .unwrap();
        assert_eq!(r.setup, None);
        assert_eq!(
            r.page,
            "https://github.com/anglhuntr/MisterHUB/releases/tag/v9.0.0"
        );
    }
}
