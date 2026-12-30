//! Copies of the config kept in `backups\` beside it: one a day when Settings saves, one
//! whenever asked, and one before a backup is put back. The newest [`KEEP`] are kept.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, bail};
use serde_json::{Value as Json, json};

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
    let (y, mo, d, h, mi, s) = crate::desktop::local_time();
    let stamp = format!("{y:04}-{mo:02}-{d:02}-{h:02}{mi:02}{s:02}");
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

/// The newest copy of `config` that reads as one, and where it is: `config.toml.bak` (from
/// before Settings last saved) or one of the backups. For when `config` itself doesn't.
pub fn newest_usable(config: &Path) -> Option<(Config, PathBuf)> {
    let bak = config.with_extension("toml.bak");
    let mut copies: Vec<(PathBuf, SystemTime)> = std::fs::metadata(&bak)
        .and_then(|m| m.modified())
        .map(|when| (bak, when))
        .into_iter()
        .chain(all(config).into_iter().map(|(p, when, _)| (p, when)))
        .collect();
    copies.sort_by_key(|(_, when)| std::cmp::Reverse(*when));
    copies.into_iter().find_map(|(p, _)| {
        let mut cfg = Config::parse(&std::fs::read_to_string(&p).ok()?).ok()?;
        // Pictures are given from the config's folder, not from the backup's.
        cfg.resolve_paths(config.parent().unwrap_or(Path::new(".")));
        Some((cfg, p))
    })
}

/// Before the config is replaced: keep `text`, as it was, in `config.toml.bak`. One that can't
/// be used goes with the backups instead, so it's kept without taking a good copy's place.
pub fn keep_last(config: &Path, text: &str) -> anyhow::Result<()> {
    if Config::parse(text).is_err() {
        return make(config, text).map(|_| ());
    }
    let bak = config.with_extension("toml.bak");
    std::fs::write(&bak, text).with_context(|| format!("backing up to {}", bak.display()))
}

pub fn open_folder(config: &Path) {
    let dir = folder(config);
    let _ = std::fs::create_dir_all(&dir);
    crate::desktop::open_folder(&dir);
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

    #[test]
    fn the_newest_copy_that_works_stands_in() {
        let dir = std::env::temp_dir().join(format!("misterhub-stand-in-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(folder(&dir.join("x"))).unwrap();
        let config = dir.join("config.toml");
        let broken = "profiles = [";
        std::fs::write(&config, broken).unwrap();
        assert!(newest_usable(&config).is_none());
        let bak = config.with_extension("toml.bak");
        let put = |file: &Path, text: &str, age: u64| {
            std::fs::write(file, text).unwrap();
            std::fs::File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(SystemTime::now() - Duration::from_secs(age))
                .unwrap();
        };
        let named = |n: &str| {
            format!("[[profiles]]\nname = \"{n}\"\n[profiles.keypad]\nscreen = \"p.png\"\n")
        };
        let daily = folder(&config).join("config-2026-01-01-000000.toml");
        put(&daily, &named("daily"), 100);
        put(&bak, &named("bak"), 50);
        let got = || {
            let (cfg, from) = newest_usable(&config).unwrap();
            // Its pictures are beside the config, wherever the backup is.
            assert_eq!(cfg.profiles[0].keypad.screen, Some(dir.join("p.png")));
            (cfg.profiles[0].name.clone(), from)
        };
        assert_eq!(got(), ("bak".into(), bak.clone()));
        // A backup made since is newer still, and one that's broken is passed over.
        put(&daily, &named("daily"), 10);
        assert_eq!(got(), ("daily".into(), daily.clone()));
        put(&daily, broken, 10);
        assert_eq!(got().0, "bak");
        // Saving over a broken config leaves the good copy, and keeps the broken one too.
        keep_last(&config, broken).unwrap();
        assert_eq!(got().0, "bak");
        let kept = all(&config).into_iter();
        let texts: Vec<_> = kept
            .map(|(p, ..)| std::fs::read_to_string(p).unwrap())
            .collect();
        assert_eq!(texts, [broken, broken]);
        keep_last(&config, &named("last")).unwrap();
        assert_eq!(got().0, "last");
        assert_eq!(std::fs::read_to_string(&config).unwrap(), broken);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
