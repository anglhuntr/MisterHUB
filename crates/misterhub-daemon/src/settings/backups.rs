//! Copies of the config kept in `backups\` beside it: one a day when Settings saves, one
//! whenever asked, and one before a backup is put back. The newest [`KEEP`] are kept.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, bail};
use serde_json::{Value as Json, json};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::config::Config;

pub const KEEP: usize = 30;
const DAILY: Duration = Duration::from_secs(24 * 60 * 60);

fn folder(config: &Path) -> PathBuf {
    config.parent().unwrap_or(Path::new(".")).join("backups")
}

/// The backups, newest first.
fn all(config: &Path) -> Vec<(PathBuf, SystemTime, u64)> {
    let mut out: Vec<_> = std::fs::read_dir(folder(config))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| is_backup_name(&e.file_name().to_string_lossy()))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((e.path(), m.modified().ok()?, m.len()))
        })
        .collect();
    out.sort_by_key(|(p, ..)| std::cmp::Reverse(order(p)));
    out
}

/// `config-<stamp>.toml` and `config-<stamp>-<n>.toml` in the order they were made.
fn order(p: &Path) -> (String, u32) {
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stamp: String = stem.chars().skip("config-".len()).take(17).collect();
    let n = stem
        .get("config-".len() + 17..)
        .and_then(|rest| rest.strip_prefix('-'))
        .and_then(|n| n.parse().ok())
        .unwrap_or(1);
    (stamp, n)
}

fn is_backup_name(n: &str) -> bool {
    n.starts_with("config-")
        && n.ends_with(".toml")
        && n.len() <= 64
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

/// Copy `text` (the config as it is now) into a new backup.
pub fn make(config: &Path, text: &str) -> anyhow::Result<PathBuf> {
    let dir = folder(config);
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    let t = unsafe { GetLocalTime() };
    let stamp = format!(
        "{:04}-{:02}-{:02}-{:02}{:02}{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    let mut path = dir.join(format!("config-{stamp}.toml"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("config-{stamp}-{n}.toml"));
        n += 1;
    }
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    for (old, ..) in all(config).into_iter().skip(KEEP) {
        let _ = std::fs::remove_file(old);
    }
    Ok(path)
}

/// Before Settings saves: a backup of the file as it was, if the newest is a day old.
pub fn daily(config: &Path, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    let fresh = all(config)
        .first()
        .is_some_and(|(_, when, _)| when.elapsed().is_ok_and(|age| age < DAILY));
    if !fresh && let Err(e) = make(config, text) {
        crate::log!("settings: backing up: {e:#}");
    }
}

/// For the settings page: name, when (ms since 1970) and size of each backup.
pub fn list(config: &Path) -> Json {
    Json::Array(
        all(config)
            .into_iter()
            .map(|(p, when, bytes)| {
                let ms = when
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                json!({
                    "file": p.file_name().map(|n| n.to_string_lossy().into_owned()),
                    "when": ms,
                    "bytes": bytes,
                })
            })
            .collect(),
    )
}

/// The text of backup `name`, if it is one and reads as a config.
pub fn read(config: &Path, name: &str) -> anyhow::Result<String> {
    if !is_backup_name(name) {
        bail!("{name:?} isn't a backup");
    }
    let path = folder(config).join(name);
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {name}"))?;
    Config::parse(&text).with_context(|| format!("{name} isn't a config MisterHUB can use"))?;
    Ok(text)
}

pub fn open_folder(config: &Path) {
    let dir = folder(config);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_lists_reads_and_prunes() {
        let dir = std::env::temp_dir().join(format!("misterhub-backups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config.toml");
        let text = "[[profiles]]\nname = \"a\"\n";
        daily(&config, text);
        daily(&config, text); // a day hasn't passed: no second one
        assert_eq!(all(&config).len(), 1);
        for _ in 0..KEEP + 3 {
            make(&config, text).unwrap();
        }
        assert_eq!(all(&config).len(), KEEP);
        let listed = list(&config);
        let name = listed[0]["file"].as_str().unwrap();
        assert_eq!(read(&config, name).unwrap(), text);
        assert!(read(&config, "..\\config.toml").is_err());
        std::fs::write(folder(&config).join("config-broken.toml"), "nonsense = [").unwrap();
        assert!(read(&config, "config-broken.toml").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
