//! Carrying out actions: synthetic key presses, media keys, master volume, scrolling,
//! starting programs.

use anyhow::{Context, anyhow};
use enigo::{Axis, Direction, Enigo, Key, Keyboard, Mouse, Settings};

use crate::config::{Action, AppVolume, FaderSets, Media, Mic, RunSpec};
use crate::gestures::Control;

/// A fader's 0..=100 as a MIDI value, 0..=127.
fn midi_value(level: u8) -> u8 {
    ((u16::from(level.min(100)) * 127 + 50) / 100) as u8
}
use crate::foreground;
use crate::log;
use crate::volume::Volume;

/// What an action did that the service loop has to react to.
#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    SwitchProfile(String),
    /// The master volume or mute state may have changed: refresh volume displays.
    VolumeChanged,
    /// A macro: the service runs its steps in turn, waits included.
    Steps(Vec<Action>),
    /// Pause before the next step of a macro.
    Wait(u32),
    /// Make the hub's screens this many percent brighter (or darker).
    HubBrightness(i32),
    /// Set the hub's screens to this brightness, 0..=100.
    HubLevel(u8),
    /// Turn the keypad to another page of the profile.
    Page(crate::config::PageTo),
    /// Flip the lights switch.
    Lights(crate::config::SwitchTo),
    /// Light the LEDs another way.
    Lighting(crate::config::SetLighting),
}

pub struct Runner {
    enigo: Enigo,
    volume: Option<Volume>,
    /// OBS's WebSocket address, from `[obs]`.
    obs: Option<String>,
    /// Home Assistant's address, from `[home_assistant]`.
    home_assistant: Option<String>,
    /// The config's folder, which sound files are given from.
    folder: std::path::PathBuf,
    /// The keys held down for a `hold_keys`, by the control that holds them.
    held: Vec<(Control, Vec<Held>)>,
    /// Keys that wouldn't go up when they were let go (as while Windows asks for permission or
    /// is locked), and when they were last tried.
    stuck: Vec<Held>,
    tried: Option<std::time::Instant>,
}

/// A key held down: by its virtual-key code on Windows, where games are to see it too.
#[cfg(windows)]
type Held = u16;
#[cfg(not(windows))]
type Held = Key;

impl Drop for Runner {
    /// No key stays down after MisterHUB is gone.
    fn drop(&mut self) {
        self.let_go_all();
    }
}

/// The program names that a volume is set for: those given, or the one in front.
fn programs(apps: Option<&crate::config::Apps>) -> anyhow::Result<Vec<String>> {
    match apps {
        Some(a) => Ok(a.names().to_vec()),
        None => foreground::current()
            .filter(|w| !w.exe.is_empty())
            .map(|w| vec![w.exe])
            .context("can't tell which app is in front"),
    }
}

/// Said when a volume was to be set for `apps` and none has any.
fn silent(apps: &[String]) -> anyhow::Error {
    match apps {
        [one] => anyhow!("{one} isn't playing any sound"),
        _ => anyhow!("none of {} is playing any sound", apps.join(", ")),
    }
}

/// Why nothing reaches Home Assistant before it's set up.
const NO_HOME: &str = "Home Assistant isn't set up: add it in Settings › Connections";

impl Runner {
    pub fn new(folder: &std::path::Path) -> anyhow::Result<Self> {
        let enigo =
            Enigo::new(&Settings::default()).map_err(|e| anyhow!("input injection: {e}"))?;
        let volume = match Volume::new() {
            Ok(v) => Some(v),
            Err(e) => {
                crate::log!("master volume unavailable ({e}); volume actions use media keys");
                None
            }
        };
        Ok(Self {
            enigo,
            volume,
            obs: None,
            home_assistant: None,
            folder: folder.to_owned(),
            held: Vec::new(),
            stuck: Vec::new(),
            tried: None,
        })
    }

    /// Take the addresses of other programs from a newly loaded config.
    pub fn connect(&mut self, cfg: &crate::config::Config) {
        crate::sound::set_up(cfg.sounds.as_ref());
        self.obs = cfg.obs.as_ref().map(|o| o.address.clone());
        self.home_assistant = cfg.home_assistant.as_ref().map(|h| h.url.clone());
        crate::obs::watch(self.obs.as_deref());
        crate::streamlabs::watch(cfg.streamlabs.is_some());
        crate::twitch::watch(cfg.twitch.as_ref().map(|t| t.client_id.as_str()));
        crate::discord::watch(cfg.discord.as_ref().map(|d| d.client_id.as_str()));
    }

    pub fn volume(&self) -> Option<&Volume> {
        self.volume.as_ref()
    }

    /// Set what a fader sets to `level`, 0..=100 (bottom to top).
    pub fn set_level(&mut self, sets: &FaderSets, level: u8) -> anyhow::Result<Effect> {
        let level = level.min(100);
        let volume = || self.volume.as_ref().context("the volume is unavailable");
        match sets {
            FaderSets::Volume => volume()?.set(level)?,
            FaderSets::AppInFront | FaderSets::AppVolume(_) => {
                let apps = programs(match sets {
                    FaderSets::AppVolume(apps) => Some(apps),
                    _ => None,
                })?;
                if !volume()?.app_set(&apps, level)? {
                    return Err(silent(&apps));
                }
            }
            FaderSets::Mic => volume()?.mic_set(level)?,
            FaderSets::Brightness => crate::brightness::set(None, level),
            FaderSets::Monitor(n) => crate::brightness::set(Some(*n), level),
            FaderSets::HubBrightness => return Ok(Effect::HubLevel(level)),
            FaderSets::Midi(m) => crate::midi::send_in_order(&crate::config::Midi {
                device: m.device.clone(),
                channel: m.channel,
                note: None,
                velocity: 0,
                cc: Some(m.cc),
                value: Some(midi_value(level)),
                program: None,
            }),
            FaderSets::Obs(input) => crate::obs::set_volume(
                self.obs.as_deref().unwrap_or(crate::obs::DEFAULT_ADDRESS),
                input,
                level,
            ),
            FaderSets::Streamlabs(source) => crate::streamlabs::set_volume(source, level),
            FaderSets::Light(entity) => match &self.home_assistant {
                Some(url) => crate::home_assistant::set_light(url, entity, level),
                None => anyhow::bail!(NO_HOME),
            },
        }
        Ok(match sets {
            FaderSets::Volume
            | FaderSets::AppInFront
            | FaderSets::AppVolume(_)
            | FaderSets::Mic => Effect::VolumeChanged,
            _ => Effect::None,
        })
    }

    pub fn run(&mut self, action: &Action) -> anyhow::Result<Effect> {
        match action {
            Action::Keys(combo) => {
                let keys = parse_combo(combo).map_err(|e| anyhow!(e))?;
                self.chord(&keys)?;
            }
            Action::Text(t) => self.enigo.text(t).map_err(|e| anyhow!("typing: {e}"))?,
            Action::Media(m) => {
                let key = match m {
                    Media::PlayPause => Key::MediaPlayPause,
                    Media::Next => Key::MediaNextTrack,
                    Media::Previous => Key::MediaPrevTrack,
                    #[cfg(not(target_os = "macos"))]
                    Media::Stop => Key::MediaStop,
                    #[cfg(target_os = "macos")]
                    Media::Stop => anyhow::bail!("Macs have no Stop media key"),
                    Media::Mute => Key::VolumeMute,
                    Media::VolumeUp => Key::VolumeUp,
                    Media::VolumeDown => Key::VolumeDown,
                };
                self.chord(&[key])?;
                if matches!(m, Media::Mute | Media::VolumeUp | Media::VolumeDown) {
                    return Ok(Effect::VolumeChanged);
                }
            }
            Action::Volume(delta) => {
                match &self.volume {
                    Some(v) => {
                        v.change(*delta)?;
                    }
                    // Windows' volume keys step by 2 %.
                    None => {
                        let key = if *delta > 0 {
                            Key::VolumeUp
                        } else {
                            Key::VolumeDown
                        };
                        for _ in 0..(delta.unsigned_abs() / 2).max(1) {
                            self.chord(&[key])?;
                        }
                    }
                }
                return Ok(Effect::VolumeChanged);
            }
            Action::Scroll(n) => self
                .enigo
                .scroll(*n, Axis::Vertical)
                .map_err(|e| anyhow!("scrolling: {e}"))?,
            Action::Run(spec) => {
                let (program, args): (&str, &[String]) = match spec {
                    RunSpec::Program(p) => (p, &[]),
                    RunSpec::Argv(v) => (&v[0], &v[1..]),
                };
                let started = std::process::Command::new(program).args(args).spawn();
                #[cfg(windows)]
                if started.as_ref().is_err_and(shell::can_start) {
                    // Which may ask first: the hub doesn't wait for the answer.
                    return Ok(shell::start(program, args).map(|()| Effect::None)?);
                }
                let _child = started.with_context(|| format!("starting {program}"))?;
                // Waited for in the background, so it doesn't linger as a zombie once it ends.
                #[cfg(unix)]
                crate::unix::reap(_child);
            }
            Action::Profile(name) => return Ok(Effect::SwitchProfile(name.clone())),
            Action::Macro(steps) => return Ok(Effect::Steps(steps.clone())),
            Action::Wait(ms) => return Ok(Effect::Wait(*ms)),
            Action::AppVolume(spec) => {
                // A step to change it by, or None to mute it or unmute it.
                let (apps, step) = match spec {
                    AppVolume::Front(step) => (None, Some(*step)),
                    AppVolume::App { app, step } => (Some(app), Some(*step)),
                    AppVolume::FrontDo(_) => (None, None),
                    AppVolume::AppDo { app, .. } => (Some(app), None),
                };
                let apps = programs(apps)?;
                let volume = self.volume.as_ref().context("app volume is unavailable")?;
                let had_sound = match step {
                    Some(step) => volume.app_change(&apps, step)?,
                    None => volume.app_toggle_mute(&apps)?.is_some(),
                };
                if !had_sound {
                    return Err(silent(&apps));
                }
                return Ok(Effect::VolumeChanged);
            }
            Action::Mic(m) => {
                let volume = self
                    .volume
                    .as_ref()
                    .context("the microphone is unavailable")?;
                match m {
                    Mic::Step(delta) => {
                        volume.mic_change(*delta)?;
                    }
                    Mic::Do(_) => {
                        let muted = volume.mic_toggle_mute()?;
                        log!("microphone {}", if muted { "muted" } else { "on" });
                    }
                }
                return Ok(Effect::VolumeChanged);
            }
            Action::Brightness(b) => crate::brightness::change(b.monitor(), b.step()),
            Action::MonitorInput(m) => {
                let ports = m.input.all().iter().map(|p| p.0).collect();
                crate::brightness::switch_input(m.monitor, ports);
            }
            Action::LetGo(_) => self.let_go(Control::Macro),
            // With nothing to hold them, the keys are pressed and let go.
            Action::GameKeys(combo) | Action::HoldKeys(combo) => {
                let keys = parse_combo(combo).map_err(|e| anyhow!(e))?;
                #[cfg(windows)]
                {
                    let held: Vec<Held> = self.held.iter().flat_map(|(_, k)| k.clone()).collect();
                    game_chord(&keys, &held)?;
                }
                // Elsewhere games read the same key presses as everything else.
                #[cfg(not(windows))]
                self.chord(&keys)?;
            }
            Action::AppKeys(k) => {
                let keys = parse_combo(&k.keys).map_err(|e| anyhow!(e))?;
                let rule = crate::config::AppRule::parse(&k.app).map_err(|e| anyhow!(e))?;
                let in_front =
                    foreground::current().is_some_and(|w| rule.matches(&w.exe, &w.title));
                if in_front {
                    self.chord(&keys)?;
                } else {
                    let Some(borrowed) = foreground::borrow(&rule) else {
                        anyhow::bail!("{} has no window to send {} to", k.app, k.keys);
                    };
                    // Give the window a moment to take the keyboard, and the app to act.
                    std::thread::sleep(std::time::Duration::from_millis(60));
                    let pressed = self.chord(&keys);
                    std::thread::sleep(std::time::Duration::from_millis(80));
                    borrowed.give_back();
                    pressed?;
                }
            }
            Action::Seek(secs) => crate::live::seek(*secs),
            Action::Midi(m) => crate::midi::send(m),
            Action::HomeAssistant(c) => match &self.home_assistant {
                Some(url) => crate::home_assistant::call(url, c),
                None => anyhow::bail!(NO_HOME),
            },
            Action::Obs(what) => crate::obs::act(
                self.obs.as_deref().unwrap_or(crate::obs::DEFAULT_ADDRESS),
                what,
            ),
            Action::Streamlabs(what) => crate::streamlabs::act(what),
            Action::Twitch(what) => crate::twitch::act(what),
            Action::Discord(what) => crate::discord::act(what),
            Action::Close(c) => {
                let app = c.app().map(crate::apps::named);
                let closed = foreground::close(app.as_ref(), c.force())?;
                if closed == 0 {
                    log!(
                        "close {}: it isn't open",
                        c.app().unwrap_or("the app in front")
                    );
                }
            }
            Action::Sound(s) => crate::sound::act(s, &self.folder),
            Action::Lighting(l) => return Ok(Effect::Lighting(*l)),
            // The service switches toggle keys, asks before the keys that want that, runs the
            // timer, the stopwatch and the dial's menu, pins profiles, and has the plugins and
            // Claude Code's sessions.
            Action::Toggle(_)
            | Action::Confirm(_)
            | Action::Timer(_)
            | Action::Stopwatch(_)
            | Action::Claude(_)
            | Action::Pin(_)
            | Action::LastProfile(_)
            | Action::Menu(_)
            | Action::NextJob(_)
            | Action::Plugin(_) => {}
            Action::HubBrightness(n) => return Ok(Effect::HubBrightness(*n)),
            Action::Page(to) => return Ok(Effect::Page(*to)),
            Action::Lights(to) => return Ok(Effect::Lights(*to)),
            Action::ByApp(apps) => {
                let front = foreground::current();
                let (exe, title) = front
                    .as_ref()
                    .map(|w| (w.exe.as_str(), w.title.as_str()))
                    .unwrap_or_default();
                match Action::for_app(apps, exe, title) {
                    Some(a) => return self.run(a),
                    None => log!("nothing set for {exe:?} on this control"),
                }
            }
            Action::Output(want) | Action::Input(want) => {
                let input = matches!(action, Action::Input(_));
                let volume = self
                    .volume
                    .as_ref()
                    .context("audio devices are unavailable")?;
                let name = volume.set_default(input, want)?;
                log!(
                    "default {} device: {name}",
                    if input { "recording" } else { "playback" }
                );
                return Ok(Effect::VolumeChanged);
            }
        }
        Ok(Effect::None)
    }

    /// Hold down the keys of `combo` until `by` is let go ([`Self::let_go`]).
    pub fn hold(&mut self, by: Control, combo: &str) -> anyhow::Result<()> {
        self.let_go(by);
        self.hold_too(by, combo)
    }

    /// Hold down the keys of `combo` for the rest of the macro, along with those it holds
    /// already.
    pub fn hold_for_macro(&mut self, combo: &str) -> anyhow::Result<()> {
        self.hold_too(Control::Macro, combo)?;
        // A game that checks the keyboard once a frame has to see them down before the next key.
        std::thread::sleep(std::time::Duration::from_millis(50));
        Ok(())
    }

    fn hold_too(&mut self, by: Control, combo: &str) -> anyhow::Result<()> {
        let keys = parse_combo(combo).map_err(|e| anyhow!(e))?;
        #[cfg(windows)]
        let keys = codes(&keys)?;
        // Before they go down, so there's no moment at which they'd be left that way.
        #[cfg(windows)]
        crate::guard::holds(self.down().chain(&keys));
        let mut down = Vec::new();
        let mut result = Ok(());
        for k in keys {
            #[cfg(windows)]
            let pressed = send_scan(k, false);
            #[cfg(not(windows))]
            let pressed =
                (self.enigo.key(k, Direction::Press)).map_err(|e| anyhow!("pressing {k:?}: {e}"));
            if let Err(e) = pressed {
                result = Err(e);
                break;
            }
            down.push(k);
        }
        self.held.push((by, down));
        if result.is_err() {
            self.let_go(by);
        }
        result
    }

    /// Let go of the keys `by` holds down, if it does.
    pub fn let_go(&mut self, by: Control) {
        if !self.is_holding(by) {
            return;
        }
        while let Some(i) = self.held.iter().position(|(c, _)| *c == by) {
            let (_, keys) = self.held.swap_remove(i);
            for &k in keys.iter().rev() {
                // Another control may be holding it, too.
                if self.held.iter().any(|(_, other)| other.contains(&k)) {
                    continue;
                }
                if !self.up(k) {
                    self.stuck.push(k);
                }
            }
        }
        #[cfg(windows)]
        crate::guard::holds(self.down());
    }

    /// Every key that's down now, also those that wouldn't go up.
    #[cfg(windows)]
    fn down(&self) -> impl Iterator<Item = &Held> {
        let held = self.held.iter().flat_map(|(_, keys)| keys);
        held.chain(&self.stuck)
    }

    fn up(&mut self, k: Held) -> bool {
        #[cfg(windows)]
        return send_scan(k, true).is_ok();
        #[cfg(not(windows))]
        return self.enigo.key(k, Direction::Release).is_ok();
    }

    /// Try again to let go of the keys that wouldn't go up.
    pub fn settle(&mut self) {
        const AGAIN: std::time::Duration = std::time::Duration::from_millis(250);
        if self.stuck.is_empty() || self.tried.is_some_and(|t| t.elapsed() < AGAIN) {
            return;
        }
        self.tried = Some(std::time::Instant::now());
        for k in std::mem::take(&mut self.stuck) {
            // One that's held down again goes up when that is let go.
            if !self.is_held(k) && !self.up(k) {
                self.stuck.push(k);
            }
        }
        #[cfg(windows)]
        crate::guard::holds(self.down());
    }

    fn is_held(&self, k: Held) -> bool {
        self.held.iter().any(|(_, keys)| keys.contains(&k))
    }

    /// Whether a `hold_keys` holds `k` down now.
    fn holds(&self, k: Key) -> bool {
        #[cfg(windows)]
        return virtual_key(k).is_some_and(|(vk, _)| self.is_held(vk));
        #[cfg(not(windows))]
        return self.is_held(k);
    }

    /// Let go of every key held down, but for those a macro holds while it runs.
    pub fn let_go_controls(&mut self) {
        while let Some((by, _)) = self.held.iter().find(|(c, _)| *c != Control::Macro) {
            self.let_go(*by);
        }
    }

    /// Let go of every key held down.
    pub fn let_go_all(&mut self) {
        while let Some((by, _)) = self.held.first() {
            self.let_go(*by);
        }
    }

    /// Whether `by` holds keys down now.
    pub fn is_holding(&self, by: Control) -> bool {
        self.held.iter().any(|(c, _)| *c == by)
    }

    /// The keys `by` holds down now.
    #[cfg(all(test, windows))]
    pub fn held_by(&self, by: Control) -> Vec<Held> {
        let of = self.held.iter().filter(|(c, _)| *c == by);
        of.flat_map(|(_, keys)| keys.clone()).collect()
    }

    /// The controls that hold keys down now.
    #[cfg(test)]
    pub fn holding(&self) -> Vec<Control> {
        self.held.iter().map(|(c, _)| *c).collect()
    }

    /// Press `keys` in order, then release them in reverse.
    fn chord(&mut self, keys: &[Key]) -> anyhow::Result<()> {
        let mut pressed = Vec::new();
        let mut result = Ok(());
        for &k in keys {
            match self.enigo.key(k, Direction::Press) {
                Ok(()) => pressed.push(k),
                Err(e) => {
                    result = Err(anyhow!("pressing {k:?}: {e}"));
                    break;
                }
            }
        }
        // Always release what went down, even after an error, so no modifier sticks.
        // What another control holds down stays down, though.
        for &k in pressed.iter().rev() {
            if !self.holds(k) {
                let _ = self.enigo.key(k, Direction::Release);
            }
        }
        result
    }
}

/// Starting what Windows itself starts when it's double-clicked, but which isn't a program that
/// can simply be run: shortcuts, and programs that need an administrator's say-so.
#[cfg(windows)]
mod shell {
    use anyhow::Context;
    use windows::Win32::Foundation::{ERROR_BAD_EXE_FORMAT, ERROR_ELEVATION_REQUIRED};
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR};

    /// Whether what couldn't be run for this reason may still start this way.
    pub fn can_start(e: &std::io::Error) -> bool {
        [ERROR_BAD_EXE_FORMAT, ERROR_ELEVATION_REQUIRED]
            .iter()
            .any(|w| e.raw_os_error() == Some(w.0 as i32))
    }

    /// Start `program` with `args`, on a thread of its own: Windows may ask whether to first.
    pub fn start(program: &str, args: &[String]) -> std::io::Result<()> {
        let (program, args) = (program.to_owned(), command_line(args));
        std::thread::Builder::new()
            .name("start a program".into())
            .spawn(move || {
                if let Err(e) = open(&program, &args) {
                    crate::log!("{e:#}");
                    crate::trouble::tell(crate::trouble::PROGRAM, format!("{e:#}"));
                }
            })
            .map(|_| ())
    }

    pub fn open(program: &str, args: &str) -> anyhow::Result<()> {
        let (file, parameters) = (HSTRING::from(program), HSTRING::from(args));
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            // This thread ends right after, so it all happens before the call comes back; what
            // goes wrong is logged rather than shown in a box.
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: if args.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(parameters.as_ptr())
            },
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        unsafe {
            let joined = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let started = ShellExecuteExW(&mut info);
            if joined.is_ok() {
                CoUninitialize();
            }
            started
        }
        .with_context(|| format!("starting {program}"))
    }

    /// `args` as one command line that programs take apart into the same again (the rules of
    /// `CommandLineToArgvW` and the C runtime).
    pub fn command_line(args: &[String]) -> String {
        let mut out = String::new();
        for arg in args {
            if !out.is_empty() {
                out.push(' ');
            }
            if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{b}', '"']) {
                out.push_str(arg);
                continue;
            }
            out.push('"');
            let mut slashes = 0;
            for c in arg.chars() {
                match c {
                    '\\' => slashes += 1,
                    // Backslashes before a quote are doubled, and it gets one of its own.
                    '"' => {
                        out.extend(std::iter::repeat_n('\\', slashes + 1));
                        slashes = 0;
                    }
                    _ => slashes = 0,
                }
                out.push(c);
            }
            // As are those before the closing one.
            out.extend(std::iter::repeat_n('\\', slashes));
            out.push('"');
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// `line` taken apart as Windows does it.
        fn taken_apart(line: &str) -> Vec<String> {
            use windows::Win32::Foundation::{HLOCAL, LocalFree};
            use windows::Win32::UI::Shell::CommandLineToArgvW;
            let mut n = 0;
            unsafe {
                let argv = CommandLineToArgvW(&HSTRING::from(line), &mut n);
                assert!(!argv.is_null());
                let args = (0..n as usize)
                    .map(|i| (*argv.add(i)).to_string().unwrap())
                    .collect();
                LocalFree(Some(HLOCAL(argv.cast())));
                args
            }
        }

        #[test]
        fn arguments_arrive_as_they_were_given() {
            let args = [
                "plain",
                "",
                "two words",
                r"C:\Program Files\x\",
                r"C:\no\spaces\",
                r#"say "hi""#,
                r#"a\"b"#,
                r#"a\\" b\\"#,
                "tab\there",
                "%PATH% ^&|",
                "ünïcode",
            ]
            .map(str::to_owned);
            // The first one follows other rules, being the program's own name.
            let line = format!("x.exe {}", command_line(&args));
            assert_eq!(taken_apart(&line)[1..], args, "{line}");
            assert_eq!(command_line(&[]), "");
        }

        #[test]
        fn a_shortcut_starts_with_its_arguments() {
            use windows::Win32::System::Com::{
                CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile,
            };
            use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
            use windows::Win32::UI::WindowsAndMessaging::SW_SHOWMINNOACTIVE;
            use windows::core::Interface;
            let dir =
                std::env::temp_dir().join(format!("misterhub shortcut {}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let link = dir.join("a shortcut.lnk");
            std::thread::spawn({
                let (dir, link) = (dir.clone(), link.clone());
                move || unsafe {
                    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                    let l: IShellLinkW =
                        CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                    let cmd = std::env::var("ComSpec").unwrap();
                    l.SetPath(&HSTRING::from(cmd)).unwrap();
                    l.SetArguments(&HSTRING::from("/d /c echo ran>")).unwrap();
                    l.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))
                        .unwrap();
                    l.SetShowCmd(SW_SHOWMINNOACTIVE).unwrap();
                    let file: IPersistFile = l.cast().unwrap();
                    file.Save(&HSTRING::from(link.as_os_str()), true).unwrap();
                }
            })
            .join()
            .unwrap();
            // Windows can't run it as a program, which is how it's told apart.
            let e = std::process::Command::new(&link).spawn().unwrap_err();
            assert!(can_start(&e), "{e:?}");
            start(&link.display().to_string(), &["here.txt".to_owned()]).unwrap();
            let since = std::time::Instant::now();
            while !std::fs::read_to_string(dir.join("here.txt")).is_ok_and(|t| t.contains("ran")) {
                assert!(since.elapsed().as_secs() < 20, "it didn't start");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn only_what_windows_can_start_goes_to_it() {
            let of = |code: i32| can_start(&std::io::Error::from_raw_os_error(code));
            assert!(of(740) && of(193));
            // Not found, or not allowed: said as it is.
            assert!(!of(2) && !of(5));
            let e = open(r"C:\no such folder\gone.lnk", "").unwrap_err();
            assert!(format!("{e:#}").starts_with("starting C:"), "{e:#}");
        }
    }
}

/// The virtual-key codes that press `keys`, in order.
#[cfg(windows)]
fn codes(keys: &[Key]) -> anyhow::Result<Vec<u16>> {
    let mut codes: Vec<u16> = Vec::new();
    for &k in keys {
        let (vk, with) = virtual_key(k).ok_or_else(|| anyhow!("{k:?} has no key of its own"))?;
        for m in with {
            if !codes.contains(&m) {
                codes.push(m);
            }
        }
        codes.push(vk);
    }
    Ok(codes)
}

/// Press key `vk`, or let it go, by its scan code: its place on the keyboard.
#[cfg(windows)]
pub fn send_scan(vk: u16, up: bool) -> anyhow::Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
        KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW, SendInput,
        VIRTUAL_KEY,
    };
    let sc = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC_EX) };
    if sc == 0 {
        return Err(anyhow!(
            "key {vk:#04x} has no scan code on this keyboard layout"
        ));
    }
    // Pause alone has a code of three parts, which can't be sent as one: it goes by name, with
    // the last part. (By the second it would be Ctrl.)
    let three = sc & 0xFF00 == 0xE100;
    let mut flags = if three {
        KEYBD_EVENT_FLAGS(0)
    } else {
        KEYEVENTF_SCANCODE
    };
    if sc & 0xFF00 == 0xE000 {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(if three { vk } else { 0 }),
                wScan: if three { 0x45 } else { (sc & 0xFF) as u16 },
                dwFlags: KEYBD_EVENT_FLAGS(flags.0),
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let sent = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
    if sent == 1 {
        Ok(())
    } else {
        Err(anyhow!("Windows didn't take the key press"))
    }
}

/// Press `keys` the way a game reads the keyboard: by scan code (the key's place on the
/// keyboard), one after another, holding them all a moment before letting go in reverse. Many
/// games only look at scan codes, and only check the keyboard once a frame. Those in `held` stay
/// down.
#[cfg(windows)]
fn game_chord(keys: &[Key], held: &[Held]) -> anyhow::Result<()> {
    let codes = codes(keys)?;
    let mut down: Vec<u16> = Vec::new();
    let mut result = Ok(());
    for &vk in &codes {
        if let Err(e) = send_scan(vk, false) {
            result = Err(e);
            break;
        }
        down.push(vk);
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    for &vk in down.iter().rev().filter(|vk| !held.contains(vk)) {
        let _ = send_scan(vk, true);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    result
}

/// A key's Windows virtual-key code, and the modifiers a character needs on this keyboard
/// layout (`+` is shift and `=` on many).
#[cfg(windows)]
fn virtual_key(k: Key) -> Option<(u16, Vec<u16>)> {
    const SHIFT: u16 = 0x10;
    const CTRL: u16 = 0x11;
    const ALT: u16 = 0x12;
    let vk = match k {
        Key::Control => CTRL,
        Key::Shift => SHIFT,
        Key::Alt => ALT,
        Key::Meta => 0x5B,
        Key::Return => 0x0D,
        Key::Escape => 0x1B,
        Key::Tab => 0x09,
        Key::Space => 0x20,
        Key::Backspace => 0x08,
        Key::Delete => 0x2E,
        Key::Insert => 0x2D,
        Key::Home => 0x24,
        Key::End => 0x23,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::UpArrow => 0x26,
        Key::DownArrow => 0x28,
        Key::LeftArrow => 0x25,
        Key::RightArrow => 0x27,
        Key::Other(vk) => u16::try_from(vk).ok()?,
        Key::Unicode(c) => {
            let mut buf = [0u16; 2];
            let unit = *c.encode_utf16(&mut buf).first()?;
            let r = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::VkKeyScanW(unit) };
            if r == -1 {
                return None;
            }
            let (vk, shifts) = ((r & 0xFF) as u16, (r >> 8) & 0xFF);
            let mut with = Vec::new();
            for (bit, m) in [(1, SHIFT), (2, CTRL), (4, ALT)] {
                if shifts & bit != 0 {
                    with.push(m);
                }
            }
            return Some((vk, with));
        }
        _ => return None,
    };
    Some((vk, Vec::new()))
}

/// Parse `"ctrl+shift+m"` into keys. Errors name the part that was not understood.
pub fn parse_combo(combo: &str) -> Result<Vec<Key>, String> {
    let mut keys = Vec::new();
    for part in combo.split('+') {
        let p = part.trim().to_ascii_lowercase();
        let key = match p.as_str() {
            "ctrl" | "control" => Key::Control,
            "shift" => Key::Shift,
            "alt" => Key::Alt,
            "win" | "windows" | "meta" | "super" | "cmd" => Key::Meta,
            "enter" | "return" => Key::Return,
            "esc" | "escape" => Key::Escape,
            "tab" => Key::Tab,
            "space" => Key::Space,
            "backspace" => Key::Backspace,
            "delete" | "del" => Key::Delete,

            "home" => Key::Home,
            "end" => Key::End,
            "pageup" | "pgup" => Key::PageUp,
            "pagedown" | "pgdn" => Key::PageDown,
            "up" => Key::UpArrow,
            "down" => Key::DownArrow,
            "left" => Key::LeftArrow,
            "right" => Key::RightArrow,
            "plus" => Key::Unicode('+'),
            n if n.len() == 4 && n.starts_with("num") && n.as_bytes()[3].is_ascii_digit() => {
                numpad(n.as_bytes()[3] - b'0')
            }
            f if f.len() >= 2
                && f.starts_with('f')
                && f[1..].chars().all(|c| c.is_ascii_digit()) =>
            {
                match f[1..].parse::<u32>() {
                    Ok(n @ 1..=24) => function_key(n).ok_or_else(|| {
                        format!("key {part:?} in {combo:?}: this system has F keys up to f20")
                    })?,
                    _ => {
                        return Err(format!(
                            "key {part:?} in {combo:?}: F keys go from f1 to f24"
                        ));
                    }
                }
            }
            name if special_key(name).is_some() => {
                special_key(name).flatten().ok_or_else(|| {
                    format!("key {part:?} in {combo:?} isn't on this system's keyboards")
                })?
            }
            // Not the likes of ^A and ^[: those press Ctrl or Esc under another name.
            single if single.chars().count() == 1 && !single.contains(char::is_control) => {
                Key::Unicode(single.chars().next().unwrap())
            }
            _ => {
                return Err(format!(
                    "key {part:?} in {combo:?} is not a key name I know"
                ));
            }
        };
        keys.push(key);
    }
    Ok(keys)
}

/// Keys with no character, by name: `Some(None)` for one this system has no code for.
#[cfg(windows)]
fn special_key(name: &str) -> Option<Option<Key>> {
    // Windows virtual-key codes.
    let vk = match name {
        "insert" | "ins" => return Some(Some(Key::Insert)),
        "printscreen" | "prtsc" => 0x2C,
        "pause" => 0x13,
        "capslock" => 0x14,
        "numlock" => 0x90,
        "scrolllock" => 0x91,
        _ => return None,
    };
    Some(Some(Key::Other(vk)))
}

/// Keys with no character, by name: `Some(None)` for one this system has no code for. A Mac
/// has the keys a PC keyboard's turn into there: Help for Insert, F13 to F15 for Print Screen,
/// Scroll Lock and Pause, and the number pad's Clear for Num Lock.
#[cfg(target_os = "macos")]
fn special_key(name: &str) -> Option<Option<Key>> {
    Some(Some(match name {
        "capslock" => Key::CapsLock,
        "insert" | "ins" => Key::Help,
        "printscreen" | "prtsc" => Key::F13,
        "scrolllock" => Key::F14,
        "pause" => Key::F15,
        // kVK_ANSI_KeypadClear.
        "numlock" => Key::Other(0x47),
        _ => return None,
    }))
}

/// Keys with no character, by name: `Some(None)` for one this system has no code for.
#[cfg(all(unix, not(target_os = "macos")))]
fn special_key(name: &str) -> Option<Option<Key>> {
    Some(Some(match name {
        "insert" | "ins" => Key::Insert,
        "printscreen" | "prtsc" => Key::PrintScr,
        "pause" => Key::Pause,
        "capslock" => Key::CapsLock,
        "numlock" => Key::Numlock,
        "scrolllock" => Key::ScrollLock,
        _ => return None,
    }))
}

/// Number pad key `n` (0 to 9).
#[cfg(windows)]
fn numpad(n: u8) -> Key {
    // VK_NUMPAD0 (0x60) .. VK_NUMPAD9.
    Key::Other(0x60 + u32::from(n))
}

/// Number pad key `n` (0 to 9).
#[cfg(not(windows))]
fn numpad(n: u8) -> Key {
    [
        Key::Numpad0,
        Key::Numpad1,
        Key::Numpad2,
        Key::Numpad3,
        Key::Numpad4,
        Key::Numpad5,
        Key::Numpad6,
        Key::Numpad7,
        Key::Numpad8,
        Key::Numpad9,
    ][usize::from(n.min(9))]
}

/// F key `n` (1 to 24), if this system has it.
#[cfg(windows)]
fn function_key(n: u32) -> Option<Key> {
    // Windows virtual-key codes VK_F1 (0x70) .. VK_F24 (0x87).
    Some(Key::Other(0x6F + n))
}

/// F key `n` (1 to 24), if this system has it.
#[cfg(not(windows))]
fn function_key(n: u32) -> Option<Key> {
    let keys = [
        Key::F1,
        Key::F2,
        Key::F3,
        Key::F4,
        Key::F5,
        Key::F6,
        Key::F7,
        Key::F8,
        Key::F9,
        Key::F10,
        Key::F11,
        Key::F12,
        Key::F13,
        Key::F14,
        Key::F15,
        Key::F16,
        Key::F17,
        Key::F18,
        Key::F19,
        Key::F20,
        #[cfg(not(target_os = "macos"))]
        Key::F21,
        #[cfg(not(target_os = "macos"))]
        Key::F22,
        #[cfg(not(target_os = "macos"))]
        Key::F23,
        #[cfg(not(target_os = "macos"))]
        Key::F24,
    ];
    keys.get(usize::try_from(n).ok()?.checked_sub(1)?).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fader_spans_the_whole_midi_range() {
        assert_eq!(midi_value(0), 0);
        assert_eq!(midi_value(50), 64);
        assert_eq!(midi_value(100), 127);
        assert_eq!(midi_value(200), 127);
    }

    #[test]
    fn combos() {
        for hidden in ["ctrl+\u{1b}", "\u{1}", "a+\u{7f}"] {
            assert!(parse_combo(hidden).is_err(), "{hidden:?}");
        }
        assert_eq!(
            parse_combo("Ctrl+Shift+M").unwrap(),
            vec![Key::Control, Key::Shift, Key::Unicode('m')]
        );
        assert_eq!(
            parse_combo("win+d").unwrap(),
            vec![Key::Meta, Key::Unicode('d')]
        );
        #[cfg(windows)]
        assert_eq!(parse_combo("f13").unwrap(), vec![Key::Other(0x7C)]);
        #[cfg(not(windows))]
        assert_eq!(parse_combo("f13").unwrap(), vec![Key::F13]);
        assert_eq!(
            parse_combo("ctrl+plus").unwrap(),
            vec![Key::Control, Key::Unicode('+')]
        );
        assert!(parse_combo("f25").unwrap_err().contains("f1 to f24"));
        assert!(parse_combo("ctrl+nope").unwrap_err().contains("nope"));
    }

    /// Without pressing anything: what's held is only noted.
    #[cfg(windows)]
    #[test]
    fn a_chord_leaves_what_is_held_down() {
        let mut r = Runner::new(std::path::Path::new(".")).unwrap();
        assert!(!r.holds(Key::Shift));
        r.held.push((Control::Key(0), vec![0x10, 0x57]));
        assert!(r.holds(Key::Shift) && r.holds(Key::Unicode('w')));
        assert!(!r.holds(Key::Control));
        // One that was let go but wouldn't go up, and is held again meanwhile, is left alone.
        r.stuck = vec![0x10];
        r.settle();
        assert!(r.stuck.is_empty() && r.is_held(0x10));
        r.held.clear();
    }
}
