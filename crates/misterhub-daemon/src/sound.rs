//! Playing sound files from keys: a file, or a random one from a folder.
//!
//! One thread does it all, so nothing here holds up the hub. On Windows the sounds play through
//! Windows' own media player, on any of its playback devices; a Mac has `afplay`, and on Linux
//! it's whichever common player is installed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};

use crate::config::{Again, PlaySound, Sound, SoundSettings};
use crate::log;

/// The files that count as sounds. Nothing else is opened, whatever a profile says.
pub const TYPES: &[&str] = &["mp3", "wav", "m4a", "aac", "wma", "flac", "ogg", "opus"];

/// How often what's playing is looked at: often enough for a smooth fade.
const TICK: Duration = Duration::from_millis(30);
/// A push-to-talk key goes down this long before the sound, and up this long after it, so no
/// one misses its start or its end.
const TALK_BEFORE: Duration = Duration::from_millis(150);
const TALK_AFTER: Duration = Duration::from_millis(250);

enum Order {
    Play { what: PathBuf, spec: PlaySound },
    Stop,
}

/// What `[sounds]` says, for sounds that don't say it themselves.
static USUAL: Mutex<SoundSettings> = Mutex::new(SoundSettings::NONE);
/// What's going on, for the keys and for whoever presses the push-to-talk keys.
static NOW: Mutex<Now> = Mutex::new(Now {
    sounds: Vec::new(),
    talk: Vec::new(),
});

struct Now {
    sounds: Vec<On>,
    talk: Vec<String>,
}

/// A sound that's playing.
#[derive(Debug, Clone, PartialEq)]
struct On {
    /// The file or folder that was asked for.
    what: PathBuf,
    ends: Ends,
}

/// How much longer a sound plays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ends {
    /// Nobody knows (yet).
    Unknown,
    /// Not until it's stopped.
    Never,
    At {
        end: Instant,
        total: Duration,
    },
}

fn lock<T>(m: &'static Mutex<T>) -> MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Take in what the config says of every sound.
pub fn set_up(usual: Option<&SoundSettings>) {
    *lock(&USUAL) = usual.cloned().unwrap_or(SoundSettings::NONE);
}

/// What `sound` plays, by its path; `None` when it stops sounds.
fn path_of(sound: &Sound, folder: &Path) -> Option<PathBuf> {
    match sound {
        Sound::Do(_) => None,
        Sound::File(f) => Some(folder.join(f)),
        Sound::Play(p) => Some(folder.join(p.file.as_ref().or(p.folder.as_ref())?)),
    }
}

/// How much longer what `sound` plays goes on, if it's playing.
pub fn playing(sound: &Sound, folder: &Path) -> Option<Ends> {
    let now = lock(&NOW);
    if now.sounds.is_empty() {
        return None;
    }
    let what = path_of(sound, folder)?;
    // Played on top of itself, the last one counts.
    now.sounds.iter().rfind(|s| s.what == what).map(|s| s.ends)
}

/// The push-to-talk keys to hold down now, for what's playing.
pub fn talk() -> Vec<String> {
    lock(&NOW).talk.clone()
}

/// Do what a `sound` action says. Paths are from `folder`, where the config is.
pub fn act(sound: &Sound, folder: &Path) {
    let order = match (sound, path_of(sound, folder)) {
        (Sound::Do(_), _) => Order::Stop,
        (_, None) => return,
        (Sound::File(f), Some(what)) => Order::Play {
            what,
            spec: PlaySound::of(f).or(&lock(&USUAL)),
        },
        (Sound::Play(p), Some(what)) => Order::Play {
            what,
            spec: p.clone().or(&lock(&USUAL)),
        },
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

/// How loud a sound is at one moment, 0 to 1 of its own volume.
#[derive(Debug, Clone, Copy)]
struct Fade {
    fade_in: Duration,
    fade_out: Duration,
}

impl Fade {
    /// `played`: how long it has played; `left`: how long until it ends, if that's known;
    /// `stopping`: how long ago it was told to stop.
    fn level(&self, played: Duration, left: Option<Duration>, stopping: Option<Duration>) -> f32 {
        let part = |of: Duration, all: Duration| {
            if all.is_zero() {
                1.0
            } else {
                (of.as_secs_f32() / all.as_secs_f32()).min(1.0)
            }
        };
        let up = part(played, self.fade_in);
        let end = left.map_or(1.0, |l| part(l, self.fade_out));
        let stop = stopping.map_or(1.0, |s| 1.0 - part(s, self.fade_out));
        up.min(end) * stop
    }
}

/// One press's worth of sound, on every device it plays on.
struct Sounding {
    what: PathBuf,
    file: PathBuf,
    spec: PlaySound,
    on: Vec<platform::Playing>,
    started: Instant,
    stopping: Option<Instant>,
}

impl Sounding {
    fn total(&self) -> Option<Duration> {
        self.on.iter().find_map(platform::Playing::total)
    }

    fn ends(&self) -> Ends {
        if let Some(at) = self.stopping {
            let total = self.spec.fade_out();
            return Ends::At {
                end: at + total,
                total,
            };
        }
        match self.total() {
            _ if self.spec.looped => Ends::Never,
            Some(total) => Ends::At {
                end: self.started + total,
                total,
            },
            None => Ends::Unknown,
        }
    }

    /// Set how loud it is now, start it over when it's to go on, and say whether it's over.
    fn tick(&mut self, now: Instant) -> bool {
        let fade = Fade {
            fade_in: self.spec.fade_in(),
            fade_out: self.spec.fade_out(),
        };
        let stopping = self.stopping.map(|t| now.saturating_duration_since(t));
        if stopping.is_some_and(|s| s >= fade.fade_out) {
            return true;
        }
        if self.on.iter_mut().all(|p| p.finished()) {
            // Windows' player goes round by itself; the others are started again.
            let again = self.spec.looped && self.on.iter().all(|p| !p.failed());
            if !again {
                return true;
            }
            match start(&self.file, &self.spec, 1.0) {
                Ok(on) => self.on = on,
                Err(_) => return true,
            }
        }
        if !fade.fade_in.is_zero() || !fade.fade_out.is_zero() {
            let left = match self.ends() {
                Ends::At { end, .. } if self.stopping.is_none() => {
                    Some(end.saturating_duration_since(now))
                }
                _ => None,
            };
            let level = fade.level(now.saturating_duration_since(self.started), left, stopping);
            for p in &mut self.on {
                p.set_level(level);
            }
        }
        false
    }
}

#[derive(Default)]
struct Board {
    playing: Vec<Sounding>,
    /// Push-to-talk keys of sounds just over, and when to let go of them.
    talked: Vec<(String, Instant)>,
    /// The file each folder played last, so the next is another one.
    last: HashMap<PathBuf, PathBuf>,
}

fn run(orders: &Receiver<Order>) {
    let mut board = Board::default();
    loop {
        let order = if board.idle() {
            orders.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            orders.recv_timeout(TICK)
        };
        board.tick(Instant::now());
        match order {
            Ok(Order::Stop) => board.stop_all(),
            Ok(Order::Play { what, spec }) => {
                if let Err(e) = board.play(&what, &spec) {
                    log!("sound {}: {e:#}", what.display());
                    crate::trouble::tell(crate::trouble::SOUND, format!("{e:#}"));
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        board.tell();
    }
}

/// Start `file` on every device `spec` names.
fn start(file: &Path, spec: &PlaySound, level: f32) -> anyhow::Result<Vec<platform::Playing>> {
    let usual = [String::new()];
    let to: &[String] = match spec.output.as_ref().map(|o| o.names()) {
        Some(names) if !names.is_empty() => names,
        _ => &usual,
    };
    let mut on = Vec::new();
    let mut wrong = None;
    for device in to {
        match platform::play(file, spec, level, device) {
            Ok(p) => on.push(p),
            Err(e) => wrong = Some(e),
        }
    }
    match wrong {
        // One that isn't plugged in doesn't keep it from playing on the others.
        Some(e) if on.is_empty() => Err(e),
        Some(e) => {
            log!("sound {}: {e:#}", file.display());
            crate::trouble::tell(crate::trouble::SOUND, format!("{e:#}"));
            Ok(on)
        }
        None => Ok(on),
    }
}

impl Board {
    fn idle(&self) -> bool {
        self.playing.is_empty() && self.talked.is_empty()
    }

    fn tick(&mut self, now: Instant) {
        let mut over = Vec::new();
        self.playing.retain_mut(|s| {
            let done = s.tick(now);
            if done {
                over.extend(s.spec.talk().map(str::to_owned));
            }
            !done
        });
        self.talked
            .extend(over.into_iter().map(|t| (t, now + TALK_AFTER)));
        self.talked.retain(|(_, until)| *until > now);
    }

    /// Stop everything, now.
    fn stop_all(&mut self) {
        self.playing.clear();
        self.talked.clear();
    }

    /// Say what's playing, for the keys and the push-to-talk keys.
    fn tell(&self) {
        let sounds = self.playing.iter().map(|s| On {
            what: s.what.clone(),
            ends: s.ends(),
        });
        let mut talk: Vec<String> = Vec::new();
        let keys = self.playing.iter().filter_map(|s| s.spec.talk());
        for t in keys.chain(self.talked.iter().map(|(t, _)| t.as_str())) {
            if !talk.iter().any(|x| x == t) {
                talk.push(t.to_owned());
            }
        }
        let mut now = lock(&NOW);
        now.sounds = sounds.collect();
        now.talk = talk;
    }

    fn play(&mut self, what: &Path, spec: &PlaySound) -> anyhow::Result<()> {
        if spec.again != Again::Overlap {
            let mut was = false;
            let quick = spec.fade_out().is_zero() || spec.again == Again::Restart;
            self.playing.retain_mut(|s| {
                if s.what != what {
                    return true;
                }
                // One that's fading away already doesn't count: pressing plays it anew.
                if s.stopping.is_none() {
                    was = true;
                    if !quick {
                        s.stopping = Some(Instant::now());
                        return true;
                    }
                }
                false
            });
            if was && spec.again == Again::Stop {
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
        if let Some(t) = spec.talk() {
            // The key goes down first, or its start is missed.
            self.talked
                .push((t.to_owned(), Instant::now() + TALK_BEFORE + TALK_AFTER));
            self.tell();
            std::thread::sleep(TALK_BEFORE);
        }
        let level = if spec.fade_in().is_zero() { 1.0 } else { 0.0 };
        let on = start(&file, spec, level)?;
        self.playing.push(Sounding {
            what: what.to_owned(),
            file,
            spec: spec.clone(),
            on,
            started: Instant::now(),
            stopping: None,
        });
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

/// Whether `file` is called what a sound is.
pub fn is_sound(file: &Path) -> bool {
    file.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| TYPES.iter().any(|t| e.eq_ignore_ascii_case(t)))
}

/// The sound files in `folder`, by name.
pub fn sounds_in(folder: &Path) -> anyhow::Result<Vec<PathBuf>> {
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
    use std::time::Duration;

    use anyhow::{Context, bail};
    use windows::Devices::Enumeration::DeviceInformation;
    use windows::Foundation::{TypedEventHandler, Uri};
    use windows::Media::Playback::MediaPlayer;

    use crate::config::PlaySound;

    /// A sound that plays until it ends or this is dropped.
    pub struct Playing {
        player: MediaPlayer,
        volume: f32,
        done: Arc<AtomicBool>,
        failed: Arc<AtomicBool>,
    }

    impl Playing {
        pub fn finished(&mut self) -> bool {
            self.done.load(Ordering::Relaxed)
        }

        pub fn failed(&self) -> bool {
            self.failed.load(Ordering::Relaxed)
        }

        /// How long the whole sound is, once Windows has opened it.
        pub fn total(&self) -> Option<Duration> {
            let d = self.player.PlaybackSession().ok()?.NaturalDuration().ok()?;
            // In tenths of a microsecond.
            let micros = u64::try_from(d.duration).ok()? / 10;
            (micros > 0).then(|| Duration::from_micros(micros))
        }

        /// Play it at this part of its volume.
        pub fn set_level(&mut self, level: f32) {
            let _ = self.player.SetVolume(f64::from(self.volume * level));
        }
    }

    impl Drop for Playing {
        fn drop(&mut self) {
            let _ = self.player.Pause();
            let _ = self.player.Close();
        }
    }

    /// The playback device whose name has `want` in it, as the media player wants it.
    fn device(want: &str) -> anyhow::Result<DeviceInformation> {
        let all = crate::volume::Volume::new()?.devices(false)?;
        let w = want.trim().to_lowercase();
        let Some(d) = all
            .iter()
            .find(|d| d.name.eq_ignore_ascii_case(want.trim()))
            .or_else(|| all.iter().find(|d| d.name.to_lowercase().contains(&w)))
        else {
            bail!("no playback device called \u{201c}{want}\u{201d} is plugged in");
        };
        // The class of audio playback devices (DEVINTERFACE_AUDIO_RENDER).
        let id = format!(
            "\\\\?\\SWD#MMDEVAPI#{}#{{e6327cad-dcec-4949-ae8a-991e976a79d2}}",
            d.id
        );
        DeviceInformation::CreateFromIdAsync(&id.into())?
            .join()
            .with_context(|| format!("Windows can't play on {}", d.name))
    }

    /// Play `file` as `spec` says, at `level` of its volume, on the device called `to`: empty or
    /// `default` for the one Windows plays on.
    pub fn play(file: &Path, spec: &PlaySound, level: f32, to: &str) -> anyhow::Result<Playing> {
        let player = MediaPlayer::new().context("Windows' media player isn't available")?;
        // Not something for the media keys, or for the "now playing" tile.
        player.CommandManager()?.SetIsEnabled(false)?;
        if !crate::config::SoundOutput::is_default(to) {
            player.SetAudioDevice(&device(to)?)?;
        }
        let done = Arc::new(AtomicBool::new(false));
        let ended = done.clone();
        player.MediaEnded(&TypedEventHandler::new(move |_, _| {
            ended.store(true, Ordering::Relaxed);
            Ok(())
        }))?;
        let failed = Arc::new(AtomicBool::new(false));
        let (over, wrong) = (done.clone(), failed.clone());
        let name = file.display().to_string();
        player.MediaFailed(&TypedEventHandler::new(move |_, _| {
            crate::log!("sound {name}: Windows can't play it");
            crate::trouble::tell(crate::trouble::SOUND, format!("Windows can't play {name}"));
            wrong.store(true, Ordering::Relaxed);
            over.store(true, Ordering::Relaxed);
            Ok(())
        }))?;
        let volume = f32::from(spec.volume.min(100)) / 100.0;
        player.SetVolume(f64::from(volume * level))?;
        player.SetIsLoopingEnabled(spec.looped)?;
        player.SetUriSource(&Uri::CreateUri(&super::file_url(file).into())?)?;
        player.Play()?;
        Ok(Playing {
            player,
            volume,
            done,
            failed,
        })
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
    use std::time::Duration;

    use anyhow::bail;

    use crate::config::PlaySound;

    /// A sound that plays until it ends or this is dropped.
    pub struct Playing(Child, bool);

    impl Playing {
        pub fn finished(&mut self) -> bool {
            match self.0.try_wait() {
                Ok(None) => false,
                Ok(Some(how)) => {
                    self.1 = !how.success();
                    true
                }
                Err(_) => {
                    self.1 = true;
                    true
                }
            }
        }

        pub fn failed(&self) -> bool {
            self.1
        }

        /// The players don't say how long a sound is.
        pub fn total(&self) -> Option<Duration> {
            None
        }

        /// Nor can they be made louder or softer once they play.
        pub fn set_level(&mut self, _level: f32) {}
    }

    impl Drop for Playing {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    pub fn play(file: &Path, spec: &PlaySound, _level: f32, to: &str) -> anyhow::Result<Playing> {
        if !crate::config::SoundOutput::is_default(to) {
            bail!("sounds play on another device only on Windows, for now");
        }
        let volume = spec.volume;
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
                Ok(child) => return Ok(Playing(child, false)),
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
    fn fades_in_and_out() {
        let secs = Duration::from_secs_f32;
        let f = Fade {
            fade_in: secs(2.0),
            fade_out: secs(4.0),
        };
        let near = |a: f32, b: f32| assert!((a - b).abs() < 0.001, "{a} isn't {b}");
        near(f.level(secs(0.0), Some(secs(10.0)), None), 0.0);
        near(f.level(secs(1.0), Some(secs(9.0)), None), 0.5);
        near(f.level(secs(5.0), Some(secs(5.0)), None), 1.0);
        near(f.level(secs(9.0), Some(secs(1.0)), None), 0.25);
        // Told to stop while it was still coming in.
        near(f.level(secs(1.0), None, Some(secs(2.0))), 0.25);
        near(f.level(secs(9.0), None, Some(secs(4.0))), 0.0);
        let none = Fade {
            fade_in: Duration::ZERO,
            fade_out: Duration::ZERO,
        };
        near(none.level(secs(0.0), Some(secs(0.0)), None), 1.0);
    }

    #[test]
    fn the_talk_key_stays_down_a_moment_longer() {
        let mut b = Board::default();
        let now = Instant::now();
        b.talked.push(("v".into(), now + TALK_AFTER));
        b.tick(now);
        assert!(!b.idle());
        b.tick(now + TALK_AFTER);
        assert!(b.idle());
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
        let spec = PlaySound {
            volume: 50,
            ..PlaySound::of(&file)
        };
        let wait = |p: &mut platform::Playing| {
            let from = std::time::Instant::now();
            while !p.finished() && from.elapsed() < std::time::Duration::from_secs(10) {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            (p.finished(), from.elapsed())
        };
        let mut p = platform::play(&file, &spec, 1.0, "").unwrap();
        let (ended, took) = wait(&mut p);
        assert!(ended, "it never ended");
        assert!(
            took.as_millis() >= 700,
            "ended after {took:?}: did it play?"
        );
        assert_eq!(p.total().unwrap().as_millis(), 1000);
        // One key, pressed again while it plays, stops it.
        let mut board = Board::default();
        board.play(&file, &spec).unwrap();
        assert_eq!(board.playing.len(), 1);
        board.play(&file, &spec).unwrap();
        assert!(board.playing.is_empty());
        // On the default device by its name too, going round and round, fading once stopped.
        let all = crate::volume::Volume::new()
            .unwrap()
            .devices(false)
            .unwrap();
        let name = all.iter().find(|d| d.default).unwrap().name.clone();
        let spec = PlaySound {
            looped: true,
            fade_out: Some(1),
            output: Some(crate::config::SoundOutput::Several(vec![
                "default".into(),
                name,
            ])),
            ..spec
        };
        board.play(&file, &spec).unwrap();
        assert_eq!(board.playing[0].on.len(), 2);
        let until = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < until {
            board.tick(Instant::now());
            std::thread::sleep(TICK);
        }
        assert_eq!(board.playing.len(), 1, "it stopped by itself");
        assert_eq!(board.playing[0].ends(), Ends::Never);
        board.play(&file, &spec).unwrap();
        board.tick(Instant::now());
        assert_eq!(board.playing.len(), 1, "it stopped without fading");
        std::thread::sleep(Duration::from_millis(1050));
        board.tick(Instant::now());
        assert!(board.idle());
        // A device that isn't there says so.
        let nowhere = PlaySound {
            output: Some(crate::config::SoundOutput::One("No such speakers".into())),
            ..PlaySound::of(&file)
        };
        let e = board.play(&file, &nowhere).unwrap_err().to_string();
        assert!(e.contains("No such speakers"), "{e}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
