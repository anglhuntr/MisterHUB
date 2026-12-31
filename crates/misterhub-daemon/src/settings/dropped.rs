//! Sounds and pictures dropped on the window, which are kept in the config's folder; and
//! listening to a sound before it's on a key.
//!
//! The page only gets a dropped file's name and what's in it, never where it is, so those are
//! copied. Files that are picked play from where they are.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use serde_json::{Value as Json, json};

use super::bundle::{PICTURE_TYPES, is_picture, safe};
use crate::config::{PlaySound, Sound, SoundDo};

/// The largest file taken in, in bytes. The page says so too.
const LARGEST: usize = 20 << 20;

/// Where a dropped file is kept, in the config's folder; `None` for one that's no use.
fn folder(file: &Path) -> Option<PathBuf> {
    let picture = file
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| PICTURE_TYPES.iter().any(|t| e.eq_ignore_ascii_case(t)));
    let kind = match picture {
        true => "pictures",
        false if crate::sound::is_sound(file) => "sounds",
        false => return None,
    };
    Some(Path::new(kind).join("mine"))
}

/// Keep a dropped sound or picture called `name`, with `data` in base64. One that's there already
/// isn't kept twice; another by the same name gets a number.
pub fn keep(dir: &Path, name: &str, data: &str) -> anyhow::Result<Json> {
    let name = safe(name);
    let file = Path::new(&name);
    let folder = folder(file).context("it’s neither a sound nor a picture")?;
    if data.len() / 4 * 3 > LARGEST + 3 {
        bail!("it’s larger than 20 MB");
    }
    let bytes = crate::plugins::draw::base64(data).context("the file didn’t arrive whole")?;
    if bytes.is_empty() {
        bail!("the file is empty");
    }
    if folder.starts_with("pictures") && !is_picture(&name, &bytes) {
        bail!("it isn’t a picture MisterHUB can show");
    }
    let to = dir.join(&folder);
    std::fs::create_dir_all(&to).context("making its folder")?;
    let part = |p: Option<&std::ffi::OsStr>| p.unwrap_or_default().to_string_lossy().into_owned();
    let (stem, ext) = (part(file.file_stem()), part(file.extension()));
    for n in 1..1000 {
        let name = match n {
            1 => format!("{stem}.{ext}"),
            n => format!("{stem}-{n}.{ext}"),
        };
        let at = to.join(&name);
        let kept = |new: bool| json!({ "file": folder.join(&name), "new": new });
        if at.exists() {
            let same = std::fs::metadata(&at).is_ok_and(|m| m.len() == bytes.len() as u64)
                && std::fs::read(&at).is_ok_and(|b| b == bytes);
            if same {
                return Ok(kept(false));
            }
            continue;
        }
        std::fs::write(&at, &bytes).context("saving it")?;
        return Ok(kept(true));
    }
    bail!("there are too many files by that name");
}

/// Remove files that were kept for something nobody made. Nothing but those is touched.
pub fn forget(dir: &Path, files: &[PathBuf]) {
    for file in files {
        let Some(name) = file.file_name() else {
            continue;
        };
        // Exactly where one is kept, or it's something else.
        if folder(file).is_none_or(|f| f.join(name) != *file) {
            continue;
        }
        let at = dir.join(file);
        // One that was just playing is let go of a moment later.
        for _ in 0..10 {
            if std::fs::remove_file(&at).is_ok() || !at.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Play `file` on the computer's own device, in place of the one before it; nothing just stops.
pub fn hear(dir: &Path, file: Option<&Path>) {
    let _ = crate::trouble::take();
    crate::sound::act(&Sound::Do(SoundDo::Stop), dir);
    if let Some(f) = file {
        crate::sound::act(&Sound::Play(PlaySound::of(f)), dir);
    }
}

/// Whether `file` is playing still, and what went wrong if it couldn't.
pub fn heard(dir: &Path, file: &Path) -> Json {
    let on = crate::sound::playing(&Sound::Play(PlaySound::of(file)), dir).is_some();
    let wrong = crate::trouble::take().into_iter().next_back();
    json!({ "on": on, "wrong": wrong.map(|(_, what)| what) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_files_are_kept_once_and_only_those_are_forgotten() {
        let dir = std::env::temp_dir().join(format!("misterhub-mine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let kept = |name: &str, bytes: &[u8]| keep(&dir, name, &crate::obs::base64(bytes));
        let folder = || Path::new("sounds").join("mine");
        let mine = |n: &str| json!(folder().join(n));

        let a = kept("ding dong.WAV", b"one").unwrap();
        assert_eq!(
            (&a["file"], &a["new"]),
            (&mine("ding_dong.WAV"), &json!(true))
        );
        let again = kept("ding dong.WAV", b"one").unwrap();
        assert_eq!((&again["file"], &again["new"]), (&a["file"], &json!(false)));
        let other = kept("ding dong.WAV", b"two").unwrap();
        assert_eq!(other["file"], mine("ding_dong-2.WAV"));
        let out = kept("..\\..\\evil.mp3", b"x").unwrap();
        let out = PathBuf::from(out["file"].as_str().unwrap());
        assert_eq!(out.parent(), Some(folder().as_path()), "{out:?}");

        assert!(kept("tool.exe", b"MZ").is_err());
        assert!(kept("a.mp3", b"").is_err());
        assert!(keep(&dir, "a.mp3", "*").is_err());
        assert!(keep(&dir, "a.mp3", &"A".repeat(LARGEST / 3 * 4 + 64)).is_err());

        let png = b"\x89PNG\r\n\x1a\n and the rest";
        let logo = kept("logo.PNG", png).unwrap();
        assert_eq!(
            logo["file"],
            json!(Path::new("pictures").join("mine").join("logo.PNG"))
        );
        assert!(kept("logo.png", b"MZ").is_err());

        std::fs::write(dir.join("other.wav"), b"mine").unwrap();
        std::fs::write(dir.join("sounds").join("other.wav"), b"mine").unwrap();
        let up = folder().join("..").join("other.wav");
        forget(
            &dir,
            &[
                up,
                "other.wav".into(),
                dir.join("other.wav"),
                folder(),
                folder().join("ding_dong.WAV"),
            ],
        );
        assert!(dir.join("other.wav").exists() && dir.join("sounds").join("other.wav").exists());
        assert!(!dir.join(folder()).join("ding_dong.WAV").exists());
        assert!(dir.join(folder()).join("ding_dong-2.WAV").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
