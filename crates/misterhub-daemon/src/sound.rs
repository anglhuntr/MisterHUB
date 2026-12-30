//! Playing sound files from keys: a file, or a random one from a folder.
//!
//! One thread does it all, so nothing here holds up the hub. On Windows the sounds play through
//! Windows' own media player; a Mac has `afplay`, and on Linux it's whichever common player is
//! installed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};

use anyhow::{Context, bail};

use crate::config::{Again, PlaySound, Sound};
use crate::log;

/// The files that count as sounds. Nothing else is opened, whatever a profile says.
pub const TYPES: &[&str] = &["mp3", "wav", "m4a", "aac", "wma", "flac", "ogg", "opus"];

enum Order {
    Play { what: PathBuf, spec: PlaySound },
    Stop,
}

/// Do what a `sound` action says. Paths are from `folder`, where the config is.
pub fn act(sound: &Sound, folder: &Path) {
    let order = match sound {
        Sound::Do(_) => Order::Stop,
        Sound::File(f) => Order::Play {
            what: folder.join(f),
            spec: PlaySound::of(f),
        },
        Sound::Play(p) => {
            let Some(path) = p.file.as_ref().or(p.folder.as_ref()) else {
                return;
            };
            Order::Play {
                what: folder.join(path),
                spec: p.clone(),
            }
        }
    };
    static PLAYER: OnceLock<Option<Sender<Order>>> = OnceLock::new();
    let player = PLAYER.get_or_init(|| {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("sounds".into())
            .spawn(move || run(&rx))
            .ok()
            .map(|_| tx)
    });
    if let Some(p) = player {
        let _ = p.send(order);
    }
}

/// What's playing, by the file or folder that was asked for.
#[derive(Default)]
struct Board {
    playing: HashMap<PathBuf, Vec<platform::Playing>>,
    /// The file each folder played last, so the next is another one.
    last: HashMap<PathBuf, PathBuf>,
}

fn run(orders: &Receiver<Order>) {
    let mut board = Board::default();
    while let Ok(order) = orders.recv() {
        // Let go of what has finished.
        board.playing.retain(|_, v| {
            v.retain_mut(|p| !p.finished());
            !v.is_empty()
        });
        match order {
            Order::Stop => board.playing.clear(),
            Order::Play { what, spec } => {
                if let Err(e) = board.play(&what, &spec) {
                    log!("sound {}: {e:#}", what.display());
                    crate::trouble::tell(crate::trouble::SOUND, format!("{e:#}"));
                }
            }
        }
    }
}

impl Board {
    fn play(&mut self, what: &Path, spec: &PlaySound) -> anyhow::Result<()> {
        if spec.again != Again::Overlap && self.playing.remove(what).is_some() {
            // Dropping it stopped it.
            if spec.again == Again::Stop {
                return Ok(());
            }
        }
        let file = if spec.folder.is_some() {
            let files = sounds_in(what)?;
            let last = self.last.get(what);
            let f = choose(&files, last.map(PathBuf::as_path), random())
                .context("there are no sounds in that folder")?
                .to_owned();
            self.last.insert(what.to_owned(), f.clone());
            f
        } else {
            what.to_owned()
        };
        check(&file)?;
        let playing = platform::play(&file, spec.volume)?;
        self.playing
            .entry(what.to_owned())
            .or_default()
            .push(playing);
        Ok(())
    }
}

/// Whether `file` is one to play: a sound, and on this computer (just opening one on another
/// makes Windows sign in there).
fn check(file: &Path) -> anyhow::Result<()> {
    if crate::config::is_network_path(&file.to_string_lossy()) {
        bail!("it's on another computer");
    }
    if !is_sound(file) {
        bail!("not a sound file ({})", TYPES.join(", "));
    }
    if !file.is_file() {
        bail!("the file isn't there");
    }
    Ok(())
}

fn is_sound(file: &Path) -> bool {
    file.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| TYPES.iter().any(|t| e.eq_ignore_ascii_case(t)))
}

fn sounds_in(folder: &Path) -> anyhow::Result<Vec<PathBuf>> {
    if crate::config::is_network_path(&folder.to_string_lossy()) {
        bail!("it's on another computer");
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .context("reading the folder")?
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_sound(p) && p.is_file())
        .collect();
    files.sort();
    Ok(files)
}

/// One of `files` by the random number `n`, but not the one played `last` if there's another.
fn choose<'a>(files: &'a [PathBuf], last: Option<&Path>, n: u64) -> Option<&'a Path> {
    let others: Vec<&PathBuf> = files.iter().filter(|f| Some(f.as_path()) != last).collect();
    if others.is_empty() {
        return files.first().map(PathBuf::as_path);
    }
    let i = usize::try_from(n % others.len() as u64).unwrap_or(0);
    Some(others[i].as_path())
}

/// Random enough to choose a sound with.
fn random() -> u64 {
    use std::hash::BuildHasher;
    std::hash::RandomState::new().hash_one(std::time::SystemTime::now())
}

#[cfg(windows)]
mod platform {
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use anyhow::Context;
    use windows::Foundation::{TypedEventHandler, Uri};
    use windows::Media::Playback::MediaPlayer;

    /// A sound that plays until it ends or this is dropped.
    pub struct Playing {
        player: MediaPlayer,
        done: Arc<AtomicBool>,
    }

    impl Playing {
        pub fn finished(&mut self) -> bool {
            self.done.load(Ordering::Relaxed)
        }
    }

    impl Drop for Playing {
        fn drop(&mut self) {
            let _ = self.player.Pause();
            let _ = self.player.Close();
        }
    }

    pub fn play(file: &Path, volume: u8) -> anyhow::Result<Playing> {
        let player = MediaPlayer::new().context("Windows' media player isn't available")?;
        // Not something for the media keys, or for the "now playing" tile.
        player.CommandManager()?.SetIsEnabled(false)?;
        let done = Arc::new(AtomicBool::new(false));
        let ended = done.clone();
        player.MediaEnded(&TypedEventHandler::new(move |_, _| {
            ended.store(true, Ordering::Relaxed);
            Ok(())
        }))?;
        let failed = done.clone();
        let name = file.display().to_string();
        player.MediaFailed(&TypedEventHandler::new(move |_, _| {
            crate::log!("sound {name}: Windows can't play it");
            crate::trouble::tell(crate::trouble::SOUND, format!("Windows can't play {name}"));
            failed.store(true, Ordering::Relaxed);
            Ok(())
        }))?;
        player.SetVolume(f64::from(volume.min(100)) / 100.0)?;
        player.SetUriSource(&Uri::CreateUri(&super::file_url(file).into())?)?;
        player.Play()?;
        Ok(Playing { player, done })
    }
}

/// `C:\My sounds\50%.mp3` as `file:///C:/My%20sounds/50%25.mp3`.
#[cfg(any(windows, test))]
fn file_url(file: &Path) -> String {
    let mut out = "file:///".to_owned();
    for b in file.to_string_lossy().replace('\\', "/").bytes() {
        if b.is_ascii_alphanumeric() || b"/:-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(unix)]
mod platform {
    use std::path::Path;
    use std::process::{Child, Command, Stdio};

    use anyhow::bail;

    /// A sound that plays until it ends or this is dropped.
    pub struct Playing(Child);

    impl Playing {
        pub fn finished(&mut self) -> bool {
            !matches!(self.0.try_wait(), Ok(None))
        }
    }

    impl Drop for Playing {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    pub fn play(file: &Path, volume: u8) -> anyhow::Result<Playing> {
        let part = format!("{:.2}", f32::from(volume.min(100)) / 100.0);
        #[cfg(target_os = "macos")]
        let players = [("afplay", vec!["-v".to_owned(), part])];
        #[cfg(not(target_os = "macos"))]
        let players = [
            ("pw-play", vec![format!("--volume={part}")]),
            (
                "mpv",
                vec!["--no-video".into(), format!("--volume={volume}")],
            ),
            (
                "ffplay",
                ["-nodisp", "-autoexit", "-loglevel", "quiet", "-volume"]
                    .map(str::to_owned)
                    .into_iter()
                    .chain([volume.to_string()])
                    .collect(),
            ),
        ];
        for (program, args) in players {
            let started = Command::new(program)
                .args(args)
                .arg(file)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            match started {
                Ok(child) => return Ok(Playing(child)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        bail!("no program to play it with: install PipeWire's pw-play, mpv or ffmpeg")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_plays_another_sound_each_time() {
        let files: Vec<PathBuf> = ["a.mp3", "b.mp3", "c.mp3"].map(PathBuf::from).into();
        for n in 0..20 {
            let got = choose(&files, Some(Path::new("b.mp3")), n).unwrap();
            assert_ne!(got, Path::new("b.mp3"));
        }
        let all: std::collections::HashSet<_> = (0..3).map(|n| choose(&files, None, n)).collect();
        assert_eq!(all.len(), 3);
        // The only one there is plays again; an empty folder has none.
        assert_eq!(
            choose(&files[..1], Some(Path::new("a.mp3")), 7),
            Some(Path::new("a.mp3"))
        );
        assert_eq!(choose(&[], None, 7), None);
    }

    #[test]
    fn only_sounds_on_this_computer_are_played() {
        let dir = std::env::temp_dir().join(format!("misterhub-sound-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["b.WAV", "a.mp3", "secret.txt"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        assert_eq!(
            sounds_in(&dir).unwrap(),
            [dir.join("a.mp3"), dir.join("b.WAV")]
        );
        assert!(check(&dir.join("a.mp3")).is_ok());
        assert!(check(&dir.join("secret.txt")).is_err());
        assert!(check(&dir.join("missing.mp3")).is_err());
        assert!(check(Path::new("\\\\host\\share\\a.mp3")).is_err());
        assert!(sounds_in(Path::new("\\\\host\\share")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_path_as_an_address() {
        assert_eq!(
            file_url(Path::new("C:\\My sounds\\50% #1 é.mp3")),
            "file:///C:/My%20sounds/50%25%20%231%20%C3%A9.mp3"
        );
    }

    /// A second of silence through the real player, when asked for (`MISTERHUB_SOUND=1`).
    #[test]
    fn a_real_sound() {
        if std::env::var_os("MISTERHUB_SOUND").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("misterhub-play {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("silence 100%.wav");
        let data = vec![0u8; 16_000];
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + data.len() as u32).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        for n in [1u16, 1] {
            wav.extend(n.to_le_bytes());
        }
        for n in [8000u32, 16_000] {
            wav.extend(n.to_le_bytes());
        }
        for n in [2u16, 16] {
            wav.extend(n.to_le_bytes());
        }
        wav.extend(b"data");
        wav.extend((data.len() as u32).to_le_bytes());
        wav.extend(data);
        std::fs::write(&file, wav).unwrap();
        let wait = |p: &mut platform::Playing| {
            let from = std::time::Instant::now();
            while !p.finished() && from.elapsed() < std::time::Duration::from_secs(10) {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            (p.finished(), from.elapsed())
        };
        let mut p = platform::play(&file, 50).unwrap();
        let (ended, took) = wait(&mut p);
        assert!(ended, "it never ended");
        assert!(
            took.as_millis() >= 700,
            "ended after {took:?}: did it play?"
        );
        // One key, pressed again while it plays, stops it.
        let mut board = Board::default();
        let spec = PlaySound::of(&file);
        board.play(&file, &spec).unwrap();
        assert_eq!(board.playing.len(), 1);
        board.play(&file, &spec).unwrap();
        assert!(board.playing.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
