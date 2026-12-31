//! The TOML configuration: named profiles that bind each control to an action and give each
//! key a face. See `examples/config.toml` for a commented example.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::{Deserialize, Deserializer};

use crate::actions;
use crate::claude::{ClaudeDo, Which};
use crate::icons::IconName;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Profile active at start; defaults to the first one.
    pub profile: Option<String>,
    /// TrueType/OpenType font for key labels; defaults to a Windows system font.
    pub font: Option<PathBuf>,
    /// LEDs of the base, knob and slider modules, for every profile.
    #[serde(default)]
    pub lighting: Lighting,
    /// How long a press must last to count as a hold, and how soon a second press must follow
    /// to count as a double press.
    #[serde(default)]
    pub timing: Timing,
    /// The local API for scripts and AI assistants; off unless turned on.
    #[serde(default)]
    pub api: Api,
    /// `[claude]`: Claude Code tells MisterHUB what its sessions are doing.
    #[serde(default)]
    pub claude: Claude,
    /// `[on_screen]`: the hub on phones. (On this computer's screen it needs no setting.)
    #[serde(default)]
    pub on_screen: OnScreen,
    /// How the hub sits. Standing up, key and dial pictures are turned to read upright.
    #[serde(default)]
    pub orientation: Orientation,
    /// How the Settings window looks. Here so the config is checked; the window reads it
    /// from the file itself ([`Theme::in_text`]), even when the rest won't read.
    #[serde(default)]
    #[allow(dead_code)]
    pub theme: Theme,
    /// `language = "de"`: the language of Settings, the tray menu and the words MisterHUB draws
    /// on the hub. Unset or `"system"`: Windows' own, when MisterHUB speaks it. See
    /// [`crate::i18n::LANGUAGES`].
    pub language: Option<String>,
    /// Where the weather tiles show the weather for.
    pub weather: Option<Weather>,
    /// `[obs]`: OBS Studio's WebSocket server, for `obs` actions. Its password is kept apart
    /// (see [`crate::secrets`]).
    pub obs: Option<ObsServer>,
    /// `[home_assistant]`: where Home Assistant is, for `home_assistant` actions. Its token is
    /// kept apart (see [`crate::secrets`]).
    pub home_assistant: Option<HomeAssistant>,
    /// `[streamlabs]`: use Streamlabs Desktop, for `streamlabs` actions.
    pub streamlabs: Option<Streamlabs>,
    /// `[twitch]`: the app that signed in to Twitch, for `twitch` actions. Who signed in is
    /// kept apart (see [`crate::secrets`]).
    pub twitch: Option<SignInApp>,
    /// `[discord]`: the same for Discord and `discord` actions.
    pub discord: Option<SignInApp>,
    /// `[sounds]`: where sounds play and what's held down meanwhile, for those that don't say so
    /// themselves.
    pub sounds: Option<SoundSettings>,
    /// What the keypad and dial screens do when the hub is left alone a while.
    pub screensaver: Option<Screensaver>,
    /// LEDs that show what's going on, over the profiles' lighting. For each LED module the
    /// first that applies wins.
    #[serde(default)]
    pub status_lights: Vec<StatusLight>,
    /// What's done with no key pressed, when something starts or ends.
    #[serde(default)]
    pub automatic: Vec<Automatic>,
    /// Whether to say so when the base keeps the computer awake (its tilt reports, standing at
    /// an angle). Off for a hub that stays on a stand: nothing can stop the reports there.
    #[serde(default = "yes")]
    pub tilt_warning: bool,
    /// Whether the hub's keys, knobs and dial do nothing while the PC is locked.
    #[serde(default = "yes")]
    pub rest_while_locked: bool,
    /// What a note on the computer's own screen says (see [`crate::notice`]).
    #[serde(default)]
    pub notices: Notices,
    /// Whether to look once a day for a newer MisterHUB (see [`crate::update`]).
    #[serde(default = "yes")]
    pub update_check: bool,
    /// What the Settings window's Actions and Apps lists hold besides their own.
    #[serde(default)]
    #[allow(dead_code)]
    pub library: Library,
    pub profiles: Vec<Profile>,
}

fn yes() -> bool {
    true
}

/// `[library]`: your own additions to Settings' lists, and what you've hidden from them. Only
/// Settings reads it; it is never part of a profile.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub struct Library {
    /// `[[library.actions]]`: actions of your own, saved from a key, knob or the dial.
    #[serde(default)]
    pub actions: Vec<SavedAction>,
    /// `[[library.programs]]`: programs added to the Apps list by hand.
    #[serde(default)]
    pub programs: Vec<Program>,
    /// Actions (`group/name`) and apps (`app:name`) left out of the lists.
    #[serde(default)]
    pub hidden: Vec<String>,
}

/// An action of your own: its name in the list, and what goes on a key (or knob or dial)
/// when it's put there, as in a profile.
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
pub struct SavedAction {
    pub name: String,
    #[serde(flatten)]
    pub what: toml::Table,
}

/// A program on the Apps list that the Start menu doesn't have.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub struct Program {
    pub name: String,
    pub path: PathBuf,
}

/// `[[automatic]]`: `starts` is done when `when` comes to hold and `ends` when it no longer does.
/// Profiles have none of their own, so one from someone else does nothing unasked.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Automatic {
    pub when: When,
    pub starts: Option<Action>,
    pub ends: Option<Action>,
}

impl Automatic {
    fn check(&self, profiles: &[&str]) -> Result<(), String> {
        self.when.check()?;
        if self.when == When::Always {
            return Err("\"always\" never starts or ends".into());
        }
        for a in self.starts.iter().chain(&self.ends) {
            check_action(a, profiles, false)?;
            if a.holds() {
                return Err("hold_keys needs a key to let go of; use a macro".into());
            }
            if a.has(&|a| matches!(a, Action::Claude(ClaudeDo::Allow | ClaudeDo::Deny))) {
                return Err("what Claude asks is answered by a person, with a key".into());
            }
        }
        Ok(())
    }
}

/// `[[status_lights]]`: while `when` holds, `lights` show `color` with `effect` at
/// `brightness`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusLight {
    pub when: When,
    #[serde(default)]
    pub lights: Lights,
    pub color: Option<Color>,
    pub effect: Option<LedEffect>,
    /// 0..=100, or `"volume"` / `"mic"` to follow that level.
    pub brightness: Option<Level>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum When {
    /// The default microphone is muted.
    MicMuted,
    /// The sound is muted.
    Muted,
    /// An app is using a microphone (Windows' "in use" icon).
    MicInUse,
    /// An app is using a camera.
    CameraInUse,
    /// Something is playing in an app that shows in Windows' media controls.
    Playing,
    /// The `timer` countdown is going.
    TimerRunning,
    /// The `timer` countdown just ran out (for a minute).
    TimerDone,
    /// OBS is recording (with `[obs]` set).
    ObsRecording,
    /// OBS is streaming (with `[obs]` set).
    ObsStreaming,
    /// The same for Streamlabs Desktop (with `[streamlabs]` set).
    StreamlabsRecording,
    StreamlabsStreaming,
    /// Muted or deafened in Discord (with `[discord]` set).
    DiscordMuted,
    DiscordDeafened,
    /// In a voice channel in Discord.
    DiscordInVoice,
    /// The hub is pinned to its profile (see [`Action::Pin`]).
    Pinned,
    /// A Claude Code session waits for permission or an answer (with `[claude]` on).
    ClaudeNeedsYou,
    /// One is at work.
    ClaudeWorking,
    /// One finished, and you haven't opened it from the hub since.
    ClaudeDone,
    /// This app is in front: `when = { app = "spotify" }`, named as in a profile's `apps`.
    App(AppRule),
    /// It's between these times: `when = { time = "22:00-07:00" }`.
    Time(Hours),
    /// The load has been over this many percent for a few seconds: `when = { cpu_over = 80 }`.
    CpuOver(u8),
    RamOver(u8),
    GpuOver(u8),
    /// The temperature is over this many °C (read as the `cpu_temp` reading is).
    CpuTempOver(u8),
    GpuTempOver(u8),
    /// The computer's battery is under this many percent, and isn't charging.
    BatteryUnder(u8),
    /// Something in Home Assistant is on, open, playing or home: `when = { home = { entity =
    /// "light.desk" } }`; or is as it's said to be, `{ entity = "climate.hall", is = "heat" }`.
    Home(HomeIs),
    /// The PC is locked.
    Locked,
    Always,
}

/// See [`When::Home`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeIs {
    pub entity: String,
    pub is: Option<String>,
}

/// Says when `entity` isn't written as Home Assistant writes one.
fn check_entity(entity: &str) -> Result<(), String> {
    if crate::home_assistant::is_entity(entity) {
        Ok(())
    } else {
        Err(format!(
            "{entity:?} isn't a Home Assistant entity; they look like light.desk"
        ))
    }
}

impl When {
    /// What has to be read to know whether it holds, beyond what always is.
    pub fn needs(&self) -> Option<Live> {
        match self {
            When::Playing => Some(Live::NowPlaying),
            When::GpuOver(_) => Some(Live::Gpu),
            _ => None,
        }
    }

    fn check(&self) -> Result<(), String> {
        match self {
            When::CpuOver(n) | When::RamOver(n) | When::GpuOver(n) if *n > 99 => {
                Err(format!("a load can't go over {n} percent"))
            }
            When::BatteryUnder(n) if !(1..=100).contains(n) => {
                Err(format!("battery_under {n}: use 1 to 100"))
            }
            When::Home(h) => check_entity(&h.entity),
            _ => Ok(()),
        }
    }
}

/// A part of the day, in minutes since midnight: `"09:00-17:30"`, or over midnight,
/// `"22:00-07:00"`. The end isn't part of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Hours {
    from: u16,
    to: u16,
}

impl Hours {
    pub fn parse(s: &str) -> Result<Self, String> {
        let at = |t: &str| -> Option<u16> {
            let (h, m) = t.trim().split_once(':')?;
            let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
            if h.is_empty() || h.len() > 2 || m.len() != 2 || !digits(h) || !digits(m) {
                return None;
            }
            let (h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
            (h < 24 && m < 60).then_some(h * 60 + m)
        };
        s.split_once('-')
            .and_then(|(a, b)| Some((at(a)?, at(b)?)))
            .filter(|(from, to)| from != to)
            .map(|(from, to)| Self { from, to })
            .ok_or_else(|| format!("time {s:?}: write it like \"09:00-17:30\""))
    }

    /// Whether `minute` of the day is in it.
    pub fn has(&self, minute: u16) -> bool {
        if self.from < self.to {
            (self.from..self.to).contains(&minute)
        } else {
            minute >= self.from || minute < self.to
        }
    }
}

impl<'de> Deserialize<'de> for Hours {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Hours::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// `[obs]`: where OBS's WebSocket server listens.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObsServer {
    #[serde(default = "obs_address")]
    pub address: String,
}

fn obs_address() -> String {
    crate::obs::DEFAULT_ADDRESS.to_owned()
}

/// `[streamlabs]`: there is nothing to set, as it lets in any program on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Streamlabs {}

/// `[twitch]` and `[discord]`: the app registered with the service, by its public id.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignInApp {
    #[serde(default)]
    pub client_id: String,
}

/// `[home_assistant]`: Home Assistant's address, e.g. `url = "http://homeassistant.local:8123"`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeAssistant {
    pub url: String,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lights {
    #[default]
    All,
    Base,
    Knobs,
    Sliders,
}

impl Lights {
    pub fn covers(self, m: LedModule) -> bool {
        match self {
            Lights::All => true,
            Lights::Base => m == LedModule::Base,
            Lights::Knobs => m == LedModule::Knobs,
            Lights::Sliders => m == LedModule::Sliders,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Level {
    Fixed(u8),
    Follow(Follow),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Follow {
    Volume,
    Mic,
}

/// `[screensaver]`: after `after` minutes with no touch on the hub, the keypad and dial screens
/// go `off`, `dim`, or show a `clock` or a `picture`. The next touch only brings them back.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Screensaver {
    #[serde(default = "Screensaver::default_after")]
    pub after: u16,
    #[serde(default)]
    pub show: SaverShow,
    /// The screens' brightness meanwhile: for `dim` 10 when left out, otherwise the profile's.
    pub brightness: Option<u8>,
    /// For `picture`: on the dial (a GIF plays) and across the keys.
    pub image: Option<PathBuf>,
}

impl Screensaver {
    pub const AFTER_RANGE: std::ops::RangeInclusive<u16> = 1..=240;

    fn default_after() -> u16 {
        10
    }

    pub fn after(&self) -> std::time::Duration {
        std::time::Duration::from_secs(u64::from(self.after) * 60)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SaverShow {
    #[default]
    Dim,
    Off,
    Clock,
    Picture,
}

/// `[weather]`: `place = "Berlin"` (or `"52.52, 13.41"`), and `units = "fahrenheit"` for °F.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Weather {
    pub place: String,
    #[serde(default)]
    pub units: Units,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Units {
    #[default]
    Celsius,
    Fahrenheit,
}

/// `orientation = "horizontal"` (lying flat, the default) or `"vertical"` (standing up, turned a
/// quarter turn anticlockwise from lying flat). The base's tilt sensor can't be trusted to tell.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Orientation {
    #[default]
    Horizontal,
    Vertical,
}

/// `theme = "system"` (follow Windows, the default), `"light"` or `"dark"`: the Settings
/// window's colours.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    /// The theme `config.toml`'s text asks for, even when the rest of it can't be read, so the
    /// window opens in the right colours either way.
    pub fn in_text(text: &str) -> Self {
        let table: toml::Table = text.parse().unwrap_or_default();
        table
            .get("theme")
            .and_then(|v| Self::deserialize(v.clone()).ok())
            .unwrap_or_default()
    }
}

/// `[api]`: HTTP on 127.0.0.1 only, with a token, for scripts and `MisterHUB --mcp`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Api {
    #[serde(default)]
    pub enabled: bool,
    /// Default 4746.
    pub port: Option<u16>,
}

impl Api {
    pub const DEFAULT_PORT: u16 = 4746;

    fn port(&self) -> u16 {
        self.port.unwrap_or(Self::DEFAULT_PORT)
    }
}

/// `[claude]`: Claude Code's sessions on keys (see [`crate::claude`]). Its hooks reach MisterHUB
/// on the API's port, which is open to them alone while the API itself is off.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claude {
    #[serde(default)]
    pub enabled: bool,
    /// Whether keys can allow or deny what Claude asks to do.
    #[serde(default)]
    pub answer: bool,
}

/// `[on_screen]`: a page that shows the hub and works like it (see [`crate::on_screen`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnScreen {
    /// Let phones that were linked in Settings connect over the network. Off unless turned on.
    #[serde(default)]
    pub phones: bool,
    /// Default 4748.
    pub port: Option<u16>,
}

impl OnScreen {
    pub const DEFAULT_PORT: u16 = 4748;

    pub fn port(&self) -> u16 {
        self.port.unwrap_or(Self::DEFAULT_PORT)
    }
}

#[derive(Debug, Default, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timing {
    /// Milliseconds; default 500.
    pub hold_ms: Option<u32>,
    /// Milliseconds; default 300.
    pub double_ms: Option<u32>,
}

impl Timing {
    pub const HOLD_RANGE: std::ops::RangeInclusive<u32> = 150..=5000;
    pub const DOUBLE_RANGE: std::ops::RangeInclusive<u32> = 100..=1000;

    pub fn hold(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.hold_ms.unwrap_or(500).into())
    }

    pub fn double(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.double_ms.unwrap_or(300).into())
    }
}

/// LED settings. The top-level fields apply to every LED module; `base`, `knobs` and
/// `sliders` override them for one kind of module.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lighting {
    pub effect: Option<LedEffect>,
    pub color: Option<Color>,
    /// 0..=100.
    pub brightness: Option<u8>,
    pub base: Option<Light>,
    pub knobs: Option<Light>,
    pub sliders: Option<Light>,
}

/// LED settings for one kind of module.
#[derive(Debug, Default, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Light {
    pub effect: Option<LedEffect>,
    pub color: Option<Color>,
    pub brightness: Option<u8>,
}

impl Light {
    pub fn or(self, other: Light) -> Light {
        Light {
            effect: self.effect.or(other.effect),
            color: self.color.or(other.color),
            brightness: self.brightness.or(other.brightness),
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Light::default()
    }
}

/// Which kind of LED module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedModule {
    Base,
    Knobs,
    Sliders,
}

impl LedModule {
    pub const ALL: [Self; 3] = [Self::Base, Self::Knobs, Self::Sliders];
}

impl Lighting {
    /// This level's settings for `module`: its own section first, then the shared fields. A
    /// colour set without an effect is a steady colour, here: the level below doesn't change
    /// it into another effect.
    fn for_module(&self, module: LedModule) -> Light {
        let own = match module {
            LedModule::Base => self.base,
            LedModule::Knobs => self.knobs,
            LedModule::Sliders => self.sliders,
        };
        let l = own.unwrap_or_default().or(Light {
            effect: self.effect,
            color: self.color,
            brightness: self.brightness,
        });
        Light {
            effect: l.effect.or(l.color.map(|_| LedEffect::Static)),
            ..l
        }
    }

    fn levels(&self) -> impl Iterator<Item = Option<u8>> {
        [self.brightness]
            .into_iter()
            .chain([self.base, self.knobs, self.sliders].map(|l| l.and_then(|l| l.brightness)))
    }
}

/// LED effects, numbered as the modules number them (the vendor app's list).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LedEffect {
    Off,
    Static,
    Breathing,
    Strobe,
    Spring,
    Cycling,
    Random,
    Wave,
    Water,
    Rainbow,
}

impl LedEffect {
    pub fn mode(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    /// Another profile this one is built on: whatever this one leaves out comes from it (see
    /// [`crate::inherit`]). Already filled in by the time the config is read.
    #[allow(dead_code)]
    pub base: Option<String>,
    #[serde(default)]
    pub keypad: Keypad,
    /// The keys, for a profile with one page. Once the config is read, the keys of the page on
    /// show (see [`Profile::show_page`]).
    #[serde(default)]
    pub keys: Vec<KeyBinding>,
    /// Pages of keys, for a profile with more than one: `[[profiles.pages]]`, each with its
    /// own `[[profiles.pages.keys]]`. Once read, the page on show has its keys in `keys`.
    #[serde(default)]
    pub pages: Vec<Page>,
    /// The page on show, from 0.
    #[serde(skip)]
    pub page: usize,
    /// How many jobs on the knobs and the dial (`None`) are: see [`Self::next_job`].
    #[serde(skip)]
    pub jobs_at: BTreeMap<Option<KnobPos>, usize>,
    #[serde(default)]
    pub dial: Dial,
    #[serde(default)]
    pub knobs: BTreeMap<KnobPos, Knob>,
    #[serde(default)]
    pub wheels: BTreeMap<WheelSide, Wheel>,
    /// The fader module's sliders, by number: `[profiles.faders.1]` for the first.
    #[serde(default)]
    pub faders: BTreeMap<FaderNo, Fader>,
    /// Overrides the top-level `[lighting]` while this profile is active.
    #[serde(default)]
    pub lighting: Lighting,
    /// Apps this profile takes over for while they are in front, e.g. `["obs64",
    /// "chrome: YouTube"]`.
    #[serde(default)]
    pub apps: Vec<AppRule>,
    /// The profile's icon in Settings, for when none of its `apps` is installed (when one is,
    /// Settings shows that app's own icon). Not passed on to profiles built on it.
    #[allow(dead_code)]
    pub icon: Option<IconName>,
    /// Stay on the hub while one of its `apps` uses the microphone or camera (a call), even
    /// when another app comes to the front.
    #[serde(default)]
    pub stay_in_calls: bool,
}

/// One page of a profile's keys.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    /// A name for the page's tab in Settings ("Layers"); the hub doesn't show it.
    #[allow(dead_code)]
    pub name: Option<String>,
    #[serde(default)]
    pub keys: Vec<KeyBinding>,
}

/// An app a profile follows: a program (`"obs64"` or `"obs64.exe"`), and optionally words its
/// window title must contain (`"chrome: YouTube"`). Both ignore case.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppRule {
    /// Program file name, lower case, without `.exe`.
    pub exe: String,
    /// Lower case.
    pub title: Option<String>,
}

impl AppRule {
    pub fn parse(s: &str) -> Result<Self, String> {
        let bytes = s.trim().as_bytes();
        let is_path = bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/');
        if is_path {
            return Err(format!("app {s:?}: give the program's name, not its path"));
        }
        let (exe, title) = match s.split_once(':') {
            Some((e, t)) => (e.trim(), Some(t.trim())),
            None => (s.trim(), None),
        };
        let exe = exe.to_lowercase();
        let exe = exe.strip_suffix(".exe").unwrap_or(&exe).to_owned();
        if exe.is_empty() || exe.contains(['\\', '/']) {
            return Err(format!("app {s:?}: give a program name such as \"obs64\""));
        }
        let title = title.filter(|t| !t.is_empty()).map(str::to_lowercase);
        Ok(Self { exe, title })
    }

    /// Whether a window of program `exe` (e.g. `Chrome.exe`) titled `title` matches.
    pub fn matches(&self, exe: &str, title: &str) -> bool {
        let exe = exe.to_lowercase();
        let exe = exe.strip_suffix(".exe").unwrap_or(&exe);
        exe == self.exe
            && self
                .title
                .as_ref()
                .is_none_or(|t| title.to_lowercase().contains(t.as_str()))
    }
}

impl std::fmt::Display for AppRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.title {
            Some(t) => write!(f, "{}: {t}", self.exe),
            None => f.write_str(&self.exe),
        }
    }
}

impl<'de> Deserialize<'de> for AppRule {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        AppRule::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keypad {
    /// Screen brightness 0..=100.
    pub backlight: Option<u8>,
    /// Image behind the keys.
    pub screen: Option<PathBuf>,
    /// A picture (an animated GIF plays) spread across all 15 keys, behind their icons and
    /// labels. Keys with a picture or colour of their own keep it.
    pub scene: Option<PathBuf>,
    /// Background of keys that set no colour of their own.
    pub key_color: Option<Color>,
    /// Label colour of keys that set none of their own.
    pub text_color: Option<Color>,
    /// How the keys, and the dial's readings, are drawn; as they always were when left out.
    pub style: Option<KeyStyle>,
}

/// How a profile's keys are drawn (see [`crate::keystyle`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyStyle {
    /// As MisterHUB drew them before there were styles.
    #[default]
    Classic,
    /// Flat colours, solid icons.
    Solid,
    /// The key's colour shaded from top to bottom, solid icons.
    Gradient,
    /// Black, with the icon shining in the key's colour.
    Glow,
}

/// What a level is drawn as on a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gauge {
    /// Three quarters of a circle, round the number.
    Ring,
    /// The last forty seconds as a line; for the CPU, memory and graphics card.
    Graph,
}

/// How often a held key can repeat, in milliseconds.
const REPEAT_MIN: u16 = 30;
const REPEAT_MAX: u16 = 10_000;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyBinding {
    /// 0..=14, row by row from the top-left.
    pub key: u8,
    pub label: Option<String>,
    pub image: Option<PathBuf>,
    pub color: Option<Color>,
    pub text_color: Option<Color>,
    /// On a press (or, when `hold` or `double` is set too, on a short press).
    pub action: Option<Action>,
    /// When held down.
    pub hold: Option<Action>,
    /// When pressed twice in quick succession.
    pub double: Option<Action>,
    /// Do the press action again every so many milliseconds while the key is held: `repeat =
    /// 100`. Not for a key with a `hold`, `double`, `toggle` or `confirm`.
    pub repeat: Option<u16>,
    /// Something live on the key instead of its label and picture.
    pub show: Option<Live>,
    /// How a live level is drawn. Left out, it's a bar, or a ring in a key style.
    pub gauge: Option<Gauge>,
    /// A Stream Deck plugin's action, which then gets the presses and draws the key.
    pub plugin: Option<PluginAction>,
    /// For a clock: a Windows time zone, e.g. `zone = "Tokyo Standard Time"`. The key's
    /// label, if it has one, then names the place under the time.
    pub zone: Option<String>,
    /// For a key that shows or acts on a Claude Code session: which, by its number (`session =
    /// 1`) or its project's folder (`session = "MisterHUB"`).
    pub session: Option<Which>,
    /// For a key that shows `home`: what of Home Assistant's, e.g. `entity = "sensor.hall"`.
    pub entity: Option<String>,
    /// A second state: each short press runs the action of the state the key is in, then
    /// switches to the other one, which the key then looks like.
    pub toggle: Option<KeyToggle>,
    /// An icon (see [`crate::icons`]): `"mute"`, `"tabler:brand-spotify"`, ...
    pub icon: Option<IconName>,
    /// The icon's colour; the text colour when left out.
    pub icon_color: Option<Color>,
    /// An installed app whose own icon the key shows, by its name or program (`"Firefox"`,
    /// `"spotify"`), read from Windows. Where the app isn't installed, the key shows `icon`.
    pub app_icon: Option<String>,
    /// Where the label goes. In the middle, unless there is an icon: then at the bottom.
    pub label_position: Option<LabelPosition>,
    /// What shows of a key with both an icon and a label: both when left out, or only one.
    /// The other is kept, for when it's wanted again.
    pub display: Option<KeyDisplay>,
    /// The label's size in pixels (the key is 72 across); as large as fits when left out.
    pub label_size: Option<u8>,
    /// How the picture sits on the key: filling it (cut to fit), or whole inside it.
    #[serde(default)]
    pub image_fit: ImageFit,
    /// An app to watch, by its name or program: the key has a green dot while it's open.
    pub running: Option<String>,
    /// With `running`: `true` starts the program again on each press. Otherwise a press brings
    /// the app's window forward when it has one.
    #[serde(default)]
    pub start_again: bool,
    /// `false` leaves out the dot a key for OBS, Streamlabs Desktop, Twitch or Discord has while
    /// what it does is on.
    pub dot: Option<bool>,
    /// Other looks, each while its condition holds: the first that holds wins.
    #[serde(default)]
    pub looks: Vec<KeyLook>,
    /// For what shouldn't happen by accident: a press only asks, and a second one within a few
    /// seconds does it. (A hold and a double press do theirs at once.)
    #[serde(default)]
    pub confirm: bool,
    /// With `confirm`, the press action the service sees, filled in on loading.
    #[serde(skip)]
    pub(crate) ask: Option<Action>,
}

impl KeyBinding {
    /// How often the press action is done again while the key is held. One that asks first never
    /// is, or holding it would be the answer; nor is one with something else to do then.
    pub fn repeats(&self) -> Option<std::time::Duration> {
        let once = self.confirm
            || self.hold.is_some()
            || self.double.is_some()
            || self.toggle.is_some()
            || matches!(self.action, Some(Action::Claude(_)));
        (self.repeat.filter(|_| !once)).map(|ms| std::time::Duration::from_millis(ms.into()))
    }

    /// What a press does, past any asking.
    pub fn press(&self) -> Option<&Action> {
        self.toggle
            .as_ref()
            .and_then(|t| t.flip.as_ref())
            .or(self.action.as_ref())
    }
}

/// Where a key's label goes. With an icon, `Top` and `Bottom` are above and below it (the icon
/// shrinks to make room), `Middle` is over a faded icon, and `OverTop` / `OverBottom` are over
/// the icon at full size, at its top or bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelPosition {
    Top,
    Middle,
    Bottom,
    OverTop,
    OverBottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyDisplay {
    /// Only the icon.
    Icon,
    /// Only the label.
    Label,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFit {
    #[default]
    Fill,
    Fit,
}

/// How a key looks while `when` holds. What it leaves out is as the key otherwise looks.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyLook {
    pub when: When,
    pub label: Option<String>,
    pub image: Option<PathBuf>,
    pub icon: Option<IconName>,
    pub color: Option<Color>,
    pub text_color: Option<Color>,
    pub icon_color: Option<Color>,
}

/// What a key looks like at a moment: its own look, over which its second state (when it's in
/// it) and the look whose condition holds are laid.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct LookNow<'a> {
    pub label: Option<&'a str>,
    pub image: Option<&'a Path>,
    pub icon: Option<&'a IconName>,
    pub color: Option<Color>,
    pub text_color: Option<Color>,
    pub icon_color: Option<Color>,
}

impl Keypad {
    pub fn style(&self) -> KeyStyle {
        self.style.unwrap_or_default()
    }
}

impl KeyBinding {
    /// How the key looks in its second state (`toggled`) and with look `look` holding.
    pub fn look_now(&self, toggled: bool, look: Option<usize>) -> LookNow<'_> {
        let mut now = LookNow {
            label: self.label.as_deref(),
            image: self.image.as_deref(),
            icon: self.icon.as_ref(),
            color: self.color,
            text_color: self.text_color,
            icon_color: self.icon_color,
        };
        if let Some(t) = self.toggle.as_ref().filter(|_| toggled) {
            now.lay(t.label.as_deref(), t.image.as_deref(), t.icon.as_ref());
            now.colors(t.color, t.text_color, t.icon_color);
        }
        if let Some(l) = look.and_then(|i| self.looks.get(i)) {
            now.lay(l.label.as_deref(), l.image.as_deref(), l.icon.as_ref());
            now.colors(l.color, l.text_color, l.icon_color);
        }
        now
    }

    /// The first look whose condition `holds`.
    pub fn look_holding(&self, mut holds: impl FnMut(&When) -> bool) -> Option<usize> {
        self.looks.iter().position(|l| holds(&l.when))
    }
}

impl<'a> LookNow<'a> {
    fn lay(&mut self, label: Option<&'a str>, image: Option<&'a Path>, icon: Option<&'a IconName>) {
        self.label = label.or(self.label);
        self.image = image.or(self.image);
        self.icon = icon.or(self.icon);
    }

    fn colors(&mut self, color: Option<Color>, text: Option<Color>, icon: Option<Color>) {
        self.color = color.or(self.color);
        self.text_color = text.or(self.text_color);
        self.icon_color = icon.or(self.icon_color);
    }
}

/// A key's second state. What it leaves out is as in the first state.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyToggle {
    pub label: Option<String>,
    pub image: Option<PathBuf>,
    pub icon: Option<IconName>,
    pub icon_color: Option<Color>,
    pub color: Option<Color>,
    pub text_color: Option<Color>,
    /// What a press does in this state; the key's own action when left out.
    pub action: Option<Action>,
    /// The press action the service sees: a switch of state, filled in on loading.
    #[serde(skip)]
    pub(crate) flip: Option<Action>,
}

/// One use of a plugin's action: which action (its UUID in the plugin's manifest) and an id of
/// its own, under which the plugin keeps its settings for it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginAction {
    pub action: String,
    pub id: String,
    /// Run as an action (a step, a hold...): which of the plugin action's states it should go
    /// to, from 0. Left out, a two-state one goes to its other state.
    pub state: Option<u8>,
}

/// One line of a dial menu.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuItem {
    pub label: Option<String>,
    pub icon: Option<IconName>,
    pub action: Option<Action>,
}

/// One more thing a knob or the dial turns: a press goes on to the next.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    /// What it does, in a word or two ("Brush size").
    pub label: Option<String>,
    pub turn: Option<Turn>,
    /// The knob's LED while this is its job; its usual colour when left out.
    pub color: Option<Color>,
    /// What the dial's screen shows meanwhile; what it usually shows when left out.
    pub screen: Option<Screen>,
    pub zone: Option<String>,
}

/// How many more jobs a knob or the dial can have, besides its first.
pub const JOBS_MAX: usize = 8;

/// How many lines a dial menu can have.
pub const MENU_MAX: usize = 30;

/// What the dial does with its menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuDo {
    Next,
    Previous,
    /// Do what the line on show does.
    Run,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dial {
    /// What turning it does, for Settings, as for knobs.
    #[allow(dead_code)]
    pub label: Option<String>,
    pub backlight: Option<u8>,
    pub screen: Option<Screen>,
    /// For a clock on the screen: a Windows time zone, e.g. `zone = "Tokyo Standard Time"`.
    pub zone: Option<String>,
    pub turn: Option<Turn>,
    pub press: Option<Action>,
    pub hold: Option<Action>,
    pub double: Option<Action>,
    /// A menu on the screen: turning goes through it, and a press does what the line on show
    /// does, in place of `turn`, `press` and `screen`.
    #[serde(default)]
    pub menu: Vec<MenuItem>,
    /// More things for it to turn. With any, a press goes on to the next, round and round, in
    /// place of `press`. The one it's on is in the dial's own fields, the ones after it here, in
    /// order: see [`Profile::next_job`].
    #[serde(default)]
    pub jobs: VecDeque<Job>,
    /// A Stream Deck plugin's dial action: gets turns and presses, and draws the screen.
    pub plugin: Option<PluginAction>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Knob {
    /// What it does, in a word or two ("Brush size"), for Settings; the hub doesn't show it.
    #[allow(dead_code)]
    pub label: Option<String>,
    pub turn: Option<Turn>,
    pub press: Option<Action>,
    pub hold: Option<Action>,
    pub double: Option<Action>,
    /// More things for it to turn, as on the dial.
    #[serde(default)]
    pub jobs: VecDeque<Job>,
    /// A Stream Deck plugin's dial action: gets turns and presses.
    pub plugin: Option<PluginAction>,
    /// This knob's LED colour, over the lighting colour.
    pub color: Option<Color>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wheel {
    /// What it does, for Settings, as for knobs.
    #[allow(dead_code)]
    pub label: Option<String>,
    /// "Clockwise" is rolling the wheel down, toward you.
    pub turn: Option<Turn>,
}

/// Knob position as seen from the front.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnobPos {
    Left,
    Middle,
    Right,
}

impl KnobPos {
    /// The knob module numbers its knobs left 0, right 1, middle 2 (confirmed on hardware).
    pub fn from_index(index: u8) -> Option<Self> {
        match index {
            0 => Some(Self::Left),
            1 => Some(Self::Right),
            2 => Some(Self::Middle),
            _ => None,
        }
    }

    /// The same numbering addresses the knob LEDs (confirmed on hardware).
    pub fn index(self) -> u8 {
        match self {
            Self::Left => 0,
            Self::Right => 1,
            Self::Middle => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WheelSide {
    Left,
    Right,
}

impl WheelSide {
    /// Roller module: index 0 = right, 1 = left (confirmed on hardware).
    pub fn from_index(index: u8) -> Option<Self> {
        match index {
            0 => Some(Self::Right),
            1 => Some(Self::Left),
            _ => None,
        }
    }
}

/// A slider of the fader module, 1 to 5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FaderNo(u8);

impl FaderNo {
    pub const COUNT: u8 = 5;

    /// The module reports its sliders' places in this order, and numbers their LEDs the same.
    pub fn from_index(index: u8) -> Option<Self> {
        (index < Self::COUNT).then_some(Self(index + 1))
    }

    pub fn index(self) -> u8 {
        self.0 - 1
    }
}

impl<'de> Deserialize<'de> for FaderNo {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        match s.trim().parse::<u8>() {
            Ok(n) if (1..=Self::COUNT).contains(&n) => Ok(Self(n)),
            _ => Err(serde::de::Error::custom(format!(
                "fader {s:?}: the faders are numbered 1 to {}",
                Self::COUNT
            ))),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fader {
    /// What it does, for Settings, as for knobs.
    #[allow(dead_code)]
    pub label: Option<String>,
    /// What the slider's place sets: bottom is 0 %, top 100 %.
    pub sets: Option<FaderSets>,
    /// This slider's LED colour, over the lighting colour.
    pub color: Option<Color>,
}

/// Something a slider sets to where it stands. It's sent only when the slider moves, so a
/// slider doesn't jump a level when MisterHUB starts or the profile changes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaderSets {
    /// The master volume: `sets = "volume"`.
    Volume,
    /// The volume of the app in front: `sets = "app_in_front"`.
    AppInFront,
    /// One app's volume: `sets = { app_volume = "spotify" }`, or several apps':
    /// `sets = { app_volume = ["spotify", "vlc"] }`.
    AppVolume(Apps),
    /// The default microphone's level: `sets = "mic"`.
    Mic,
    /// Every monitor's brightness, over DDC/CI: `sets = "brightness"`.
    Brightness,
    /// One monitor's: `sets = { monitor = 2 }`, counted from 1.
    Monitor(usize),
    /// The hub's screens (the keypad and the dial), until MisterHUB stops.
    HubBrightness,
    /// A MIDI control change, 0 to 127: `sets = { midi = { cc = 7 } }`.
    Midi(FaderMidi),
    /// An OBS source's volume: `sets = { obs = "Mic/Aux" }`.
    Obs(String),
    /// A Streamlabs Desktop source's: `sets = { streamlabs = "Mic/Aux" }`.
    Streamlabs(String),
    /// A Home Assistant light's brightness; the bottom turns it off:
    /// `sets = { light = "light.desk" }`.
    Light(String),
}

/// The control change a slider sends: see [`FaderSets::Midi`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaderMidi {
    /// Part of the output's name; the first output when left out.
    pub device: Option<String>,
    #[serde(default = "midi_channel")]
    pub channel: u8,
    pub cc: u8,
}

impl FaderSets {
    /// The least time between two levels sent, so a slider moved fast doesn't flood what it
    /// sets (the module reports about 120 times a second). The last level always goes.
    pub fn gap(&self) -> std::time::Duration {
        std::time::Duration::from_millis(match self {
            FaderSets::Light(_) => 250,
            FaderSets::Obs(_)
            | FaderSets::Streamlabs(_)
            | FaderSets::Brightness
            | FaderSets::Monitor(_) => 50,
            _ => 30,
        })
    }

    fn check(&self) -> Result<(), String> {
        let part = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        match self {
            FaderSets::AppVolume(apps) => apps.check()?,
            FaderSets::Monitor(0) => return Err("monitors are counted from 1".into()),
            FaderSets::Midi(m) if !(1..=16).contains(&m.channel) => {
                return Err(format!("MIDI channel {}: use 1 to 16", m.channel));
            }
            FaderSets::Midi(m) if m.cc > 127 => {
                return Err(format!("MIDI controller {}: use 0 to 127", m.cc));
            }
            FaderSets::Obs(name) if name.trim().is_empty() => {
                return Err("OBS: name the source".into());
            }
            FaderSets::Streamlabs(name) if name.trim().is_empty() => {
                return Err("Streamlabs Desktop: name the source".into());
            }
            FaderSets::Light(e) if !matches!(e.split_once('.'), Some((d, o)) if part(d) && part(o)) =>
            {
                return Err(format!(
                    "Home Assistant light {e:?}: use domain.name, like light.desk"
                ));
            }
            _ => {}
        }
        Ok(())
    }
}

/// What a screen shows.
#[derive(Debug, Clone, PartialEq)]
pub enum Screen {
    Live(Live),
    Image(PathBuf),
}

impl<'de> Deserialize<'de> for Screen {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(match Live::from_name(&s) {
            Some(l) => Screen::Live(l),
            None => Screen::Image(s.into()),
        })
    }
}

/// Something a key or the dial can show live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Live {
    /// Time, and the date under it.
    Clock,
    /// Master volume.
    Volume,
    /// Volume of the app in front.
    AppVolume,
    Cpu,
    Ram,
    /// The busiest 3D engine of the graphics card.
    Gpu,
    /// What's playing (any app that shows in Windows' media controls), with its cover.
    NowPlaying,
    /// The default microphone's level, and whether it's muted.
    Mic,
    /// The countdown the `timer` action starts.
    Timer,
    /// What the `stopwatch` action counts.
    Stopwatch,
    /// The weather now at the `[weather]` place.
    Weather,
    /// The CPU's temperature (from LibreHardwareMonitor).
    CpuTemp,
    /// The graphics card's temperature (LibreHardwareMonitor, or NVIDIA's own tool).
    GpuTemp,
    /// How much is coming in and going out over the network, a second.
    NetDown,
    NetUp,
    /// How busy the busiest drive is.
    Disk,
    /// The computer's own battery.
    Battery,
    /// What a Claude Code session is doing: the key's `session`, or the one that wants you most.
    Claude,
    /// How the key's `entity` is in Home Assistant: a temperature, a light's brightness.
    Home,
}

impl Live {
    pub const ALL: [Live; 19] = [
        Live::Clock,
        Live::Volume,
        Live::AppVolume,
        Live::Cpu,
        Live::Ram,
        Live::Gpu,
        Live::NowPlaying,
        Live::Mic,
        Live::Timer,
        Live::Weather,
        Live::CpuTemp,
        Live::GpuTemp,
        Live::NetDown,
        Live::NetUp,
        Live::Disk,
        Live::Battery,
        Live::Stopwatch,
        Live::Claude,
        Live::Home,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Live::Clock => "clock",
            Live::Volume => "volume",
            Live::AppVolume => "app_volume",
            Live::Cpu => "cpu",
            Live::Ram => "ram",
            Live::Gpu => "gpu",
            Live::NowPlaying => "now_playing",
            Live::Mic => "mic",
            Live::Timer => "timer",
            Live::Weather => "weather",
            Live::CpuTemp => "cpu_temp",
            Live::GpuTemp => "gpu_temp",
            Live::NetDown => "net_down",
            Live::NetUp => "net_up",
            Live::Disk => "disk",
            Live::Battery => "battery",
            Live::Stopwatch => "stopwatch",
            Live::Claude => "claude",
            Live::Home => "home",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|l| l.name().eq_ignore_ascii_case(s.trim()))
    }
}

impl<'de> Deserialize<'de> for Live {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Live::from_name(&s).ok_or_else(|| {
            let names: Vec<&str> = Live::ALL.iter().map(|l| l.name()).collect();
            serde::de::Error::custom(format!("show {s:?}: use one of {}", names.join(", ")))
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color(pub [u8; 3]);

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        let hex = s.trim_start_matches('#');
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(serde::de::Error::custom(format!(
                "color {s:?}: use #RRGGBB"
            )));
        }
        let mut rgb = [0u8; 3];
        for (i, c) in rgb.iter_mut().enumerate() {
            *c = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)
                .map_err(|_| serde::de::Error::custom(format!("color {s:?}: use #RRGGBB")))?;
        }
        Ok(Color(rgb))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Press a key combination, e.g. `"ctrl+shift+m"`, `"win+d"`, `"f13"`.
    Keys(String),
    /// Type text.
    Text(String),
    Media(Media),
    /// Change the master volume by this many percent (negated when turned anticlockwise).
    Volume(i32),
    /// Scroll by this many notches; positive scrolls down (negated when turned anticlockwise).
    Scroll(i32),
    /// Start a program: `"notepad.exe"` or `["program", "arg", ...]`.
    Run(RunSpec),
    /// Switch to another profile.
    Profile(String),
    /// Go back to the profile that was on before this one: `last_profile = true`.
    LastProfile(bool),
    /// Several actions in a row, e.g. `[{ keys = "ctrl+c" }, { wait = 200 }, { text = "x" }]`.
    Macro(Vec<Action>),
    /// Inside a macro: pause this many milliseconds.
    Wait(u32),
    /// Change one app's volume by this many percent: the app in front (`app_volume = 2`) or a
    /// named one (`app_volume = { app = "spotify", step = 2 }`). Negated anticlockwise.
    /// `"mute"` in place of the percent mutes the app, or unmutes it: `app_volume = "mute"`.
    /// Several apps change together with `app = ["spotify", "vlc"]`.
    AppVolume(AppVolume),
    /// The default microphone: change its level by this many percent (`mic = 5`, negated
    /// anticlockwise), or `mic = "mute"` to mute it or unmute it.
    Mic(Mic),
    /// Make a playback device the default: the first whose name has this in it
    /// (`output = "Headphones"`), or `output = "next"` to go round them in turn.
    Output(String),
    /// The same for recording devices (`input = "USB mic"`, `input = "next"`).
    Input(String),
    /// Press keys as a game reads them: by their place on the keyboard (scan codes), each held
    /// a moment, e.g. `game_keys = "shift+f5"`.
    GameKeys(String),
    /// Hold a key combination for as long as the control is held down, as push-to-talk needs:
    /// `hold_keys = "ctrl+shift+m"`. It has the press to itself: with it, `hold` and `double` do
    /// nothing. Run any other way, it's a short press. As a step of a macro it holds the keys
    /// down while the steps after it run, until the macro ends or a [`Self::LetGo`].
    HoldKeys(String),
    /// Inside a macro: let go of the keys it holds down before it ends (`let_go = "all"`).
    LetGo(LetGo),
    /// Seek in what's playing by this many seconds (negated anticlockwise).
    Seek(i32),
    /// A countdown: `timer = 25` starts 25 minutes, or pauses or resumes the one going;
    /// `timer = "stop"` clears it.
    Timer(Timer),
    /// Count up: `stopwatch = "start"` starts it, or pauses or resumes the one going;
    /// `stopwatch = "reset"` clears it.
    Stopwatch(StopwatchDo),
    /// Switch the state of a toggle key (made on loading, not written in a config).
    #[serde(skip)]
    Toggle(u8),
    /// Ask before doing what a key with `confirm` does (made on loading, too).
    #[serde(skip)]
    Confirm(u8),
    /// Go through the dial's menu, or run its line (made on loading, too).
    #[serde(skip)]
    Menu(MenuDo),
    /// Go on to the next job of a knob, or of the dial (made on loading, too).
    #[serde(skip)]
    NextJob(Option<KnobPos>),
    /// Press a Stream Deck plugin's action, as a step of a Stream Deck multi-action does:
    /// `{ plugin = { action = "<action UUID>", id = "<any id>" } }`.
    Plugin(PluginAction),
    /// Make the monitors brighter by this many percent, over DDC/CI (negated anticlockwise):
    /// every monitor (`brightness = 10`) or one (`brightness = { monitor = 2, step = 10 }`).
    Brightness(Brightness),
    /// Switch a monitor to another of its inputs, over DDC/CI: `monitor_input = { monitor = 1,
    /// input = "hdmi1" }`; with a list of them, to the one after the one it's on.
    MonitorInput(MonitorInput),
    /// Make the hub's screens (the keypad and the dial) brighter by this many percent
    /// (negated anticlockwise), until MisterHUB stops.
    HubBrightness(i32),
    /// A different action for each app, by the app in front when it runs: `by_app = { spotify
    /// = { keys = "alt+shift+b" }, "*" = { media = "next" } }`. An app is named as in a
    /// profile's `apps` (`"chrome: YouTube"` too); `"*"` is any other app.
    ByApp(BTreeMap<String, Action>),
    /// Keep the hub on the profile it's on, whatever app comes to the front: `pin = "toggle"`,
    /// `"on"` or `"off"`.
    Pin(PinTo),
    /// Turn the keypad to another page of the profile: `page = "next"` or `"previous"` (going
    /// round), or `page = 2` (counted from 1).
    Page(PageTo),
    /// The lights switch over every profile: `lights = "off"`, `"dim"`, `"on"`, `"toggle"`
    /// (off, or back on) or `"cycle"` (on, dim, off).
    Lights(SwitchTo),
    /// Press keys in one app even while another is in front: `app_keys = { app = "zoom", keys
    /// = "alt+a" }`. MisterHUB brings the app's window forward, presses them, and puts the
    /// window you were in back.
    AppKeys(AppKeys),
    /// Send MIDI: `midi = { note = 60 }`, `{ cc = 7, value = 100 }` or `{ program = 5 }`, to the
    /// first output (or `device = "loopMIDI"`) on `channel` 1 (or 1 to 16).
    Midi(Midi),
    /// Call a Home Assistant service: `home_assistant = { service = "light.toggle", entity =
    /// "light.desk" }`, with any extra `data = { brightness_pct = 50 }`.
    HomeAssistant(HaCall),
    /// Tell OBS to do something: `obs = "record"`, `"stream"`, `"pause"` (the recording),
    /// `"replay"` (save the replay buffer), `"virtualcam"`, `"replay_buffer"`, `"studio_mode"`,
    /// `"transition"`; `obs = { scene = "Gaming" }`; `obs = { mute = "Mic/Aux" }`; see [`ObsDo`]
    /// for the others.
    Obs(ObsDo),
    /// Tell Streamlabs Desktop to do something: `streamlabs = "record"`, `"stream"`,
    /// `"replay"`, `"replay_buffer"`, `"studio_mode"`, `"transition"`; `{ scene = "Gaming" }`,
    /// `{ mute = "Mic/Aux" }` or `{ source = "Webcam" }`, as for OBS.
    Streamlabs(SlDo),
    /// Do something on your Twitch channel: `twitch = "clip"`, `"marker"`, `"snooze_ad"`,
    /// `"clear_chat"`, `"slow_chat"`, `"followers_only"`, `"subscribers_only"`,
    /// `"emotes_only"`, `"shield"`; see [`TwitchDo`] for the others.
    Twitch(TwitchDo),
    /// Discord's voice controls: `discord = "mute"`, `"deafen"`, `"push_to_talk"`,
    /// `"noise_suppression"`, `"leave"`; `{ join = "a channel's id" }`.
    Discord(DiscordDo),
    /// Close an app: `close = "spotify"` closes its windows as their close buttons do, so it can
    /// ask about unsaved work; `close = "app_in_front"` the window in front; `close = { app =
    /// "spotify", force = true }` ends it there and then, unsaved work and all.
    Close(CloseApp),
    /// For a Claude Code session, the key's `session` or the one that wants you most: bring its
    /// window to the front (`claude = "open"`), or answer what it asks (`"allow"`, `"deny"`).
    /// Allowing takes two presses of a key, the first of which shows what's asked.
    Claude(ClaudeDo),
    /// Play a sound file: `sound = "sounds/ding.mp3"`, or `{ file = "...", volume = 50 }`; a
    /// random one with `{ folder = "sounds" }`. `sound = "stop"` stops all of them.
    Sound(Sound),
    /// Light the LEDs another way: `lighting = { effect = "breathing", color = "#FF0000" }`,
    /// with `brightness` and `lights` if wanted. The same again puts the profile's lighting
    /// back, as do `lighting = "profile"` and switching profiles.
    Lighting(SetLighting),
}

impl Action {
    /// What sort of action it is, without what it's told: `Text`, `Run`.
    pub fn kind(&self) -> String {
        let all = format!("{self:?}");
        all.split(['(', ' ', '{']).next().unwrap_or("").to_owned()
    }
}

/// See [`Action::LetGo`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LetGo {
    All,
}

/// See [`Action::Close`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum CloseApp {
    Named(String),
    How(CloseHow),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloseHow {
    pub app: String,
    #[serde(default)]
    pub force: bool,
}

impl CloseApp {
    pub const IN_FRONT: &str = "app_in_front";

    /// The app's name, or `None` for the one in front.
    pub fn app(&self) -> Option<&str> {
        let name = match self {
            CloseApp::Named(n) => n,
            CloseApp::How(h) => &h.app,
        };
        (name != Self::IN_FRONT).then_some(name.as_str())
    }

    pub fn force(&self) -> bool {
        matches!(self, CloseApp::How(h) if h.force)
    }
}

/// See [`Action::Sound`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Sound {
    Do(SoundDo),
    File(PathBuf),
    Play(PlaySound),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundDo {
    /// Stop every sound MisterHUB is playing.
    Stop,
}

/// A sound to play: exactly one of `file` and `folder`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaySound {
    pub file: Option<PathBuf>,
    pub folder: Option<PathBuf>,
    /// 0..=100, of the computer's own volume.
    #[serde(default = "full_volume")]
    pub volume: u8,
    #[serde(default)]
    pub again: Again,
    /// Over and over, until it's stopped.
    #[serde(default, rename = "loop")]
    pub looped: bool,
    /// Seconds it takes to come up to its volume, and to die away at its end or when it's
    /// stopped by its own key: 0 to [`PlaySound::LONGEST_FADE`].
    pub fade_in: Option<u8>,
    pub fade_out: Option<u8>,
    /// Where it plays: a playback device by part of its name, `"default"`, or several.
    pub output: Option<SoundOutput>,
    /// A key to hold down while it plays, as push-to-talk needs: `"v"`; `""` for none, whatever
    /// `[sounds]` says.
    pub push_to_talk: Option<String>,
}

/// See [`PlaySound::output`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum SoundOutput {
    One(String),
    Several(Vec<String>),
}

impl SoundOutput {
    pub fn names(&self) -> &[String] {
        match self {
            SoundOutput::One(s) => std::slice::from_ref(s),
            SoundOutput::Several(v) => v,
        }
    }

    /// Whether `name` means the device Windows plays on.
    pub fn is_default(name: &str) -> bool {
        let n = name.trim();
        n.is_empty() || n.eq_ignore_ascii_case("default")
    }
}

/// `[sounds]`: what goes for every sound that doesn't say it itself.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundSettings {
    pub output: Option<SoundOutput>,
    pub push_to_talk: Option<String>,
}

impl SoundSettings {
    pub const NONE: Self = Self {
        output: None,
        push_to_talk: None,
    };

    fn check(&self) -> Result<(), String> {
        check_talk(self.push_to_talk.as_deref())
    }
}

fn check_talk(keys: Option<&str>) -> Result<(), String> {
    match keys.map(str::trim) {
        None | Some("") => Ok(()),
        Some(k) => crate::actions::parse_combo(k)
            .map(|_| ())
            .map_err(|e| format!("push_to_talk: {e}")),
    }
}

impl PlaySound {
    pub const LONGEST_FADE: u8 = 10;

    /// `file`, played with everything as it is when left out.
    pub fn of(file: &Path) -> Self {
        Self {
            file: Some(file.to_owned()),
            folder: None,
            volume: full_volume(),
            again: Again::default(),
            looped: false,
            fade_in: None,
            fade_out: None,
            output: None,
            push_to_talk: None,
        }
    }

    /// It, with what it leaves out as `usual` says.
    pub fn or(mut self, usual: &SoundSettings) -> Self {
        self.output = self.output.or_else(|| usual.output.clone());
        self.push_to_talk = self.push_to_talk.or_else(|| usual.push_to_talk.clone());
        self
    }

    pub fn fade_in(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.fade_in.unwrap_or(0).into())
    }

    pub fn fade_out(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.fade_out.unwrap_or(0).into())
    }

    /// The key to hold down while it plays.
    pub fn talk(&self) -> Option<&str> {
        self.push_to_talk
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
    }
}

fn full_volume() -> u8 {
    100
}

/// What a press does while the same sound still plays.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Again {
    #[default]
    Stop,
    Restart,
    Overlap,
}

/// See [`Action::Lighting`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum SetLighting {
    Do(LightingDo),
    Set(LightSet),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightingDo {
    /// Back to the profile's own lighting.
    Profile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightSet {
    pub effect: Option<LedEffect>,
    pub color: Option<Color>,
    /// 0..=100.
    pub brightness: Option<u8>,
    #[serde(default)]
    pub lights: Lights,
}

/// Lighting set from a key, over the profile's, for each kind of LED module.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct LightingOver([Option<Light>; 3]);

impl LightingOver {
    /// Set it as `set` says. What's set already is taken off again, if `again_off`: a key does that
    /// when it's pressed again.
    pub fn press(&mut self, set: &SetLighting, again_off: bool) {
        let s = match set {
            SetLighting::Do(LightingDo::Profile) => {
                *self = Self::default();
                return;
            }
            SetLighting::Set(s) => s,
        };
        let light = Light {
            // A colour on its own is a steady one, whatever effect the profile has.
            effect: s.effect.or(s.color.map(|_| LedEffect::Static)),
            color: s.color,
            brightness: s.brightness,
        };
        let covered = || LedModule::ALL.into_iter().filter(|m| s.lights.covers(*m));
        let on = again_off && covered().all(|m| self.0[m as usize] == Some(light));
        for m in covered() {
            self.0[m as usize] = (!on).then_some(light);
        }
    }

    pub fn get(&self, m: LedModule) -> Option<Light> {
        self.0[m as usize]
    }
}

/// A MIDI message: see [`Action::Midi`]. Exactly one of `note`, `cc` and `program`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Midi {
    /// Part of the output's name; the first output when left out.
    pub device: Option<String>,
    #[serde(default = "midi_channel")]
    pub channel: u8,
    /// A note (0..=127, 60 is middle C), played for a moment.
    pub note: Option<u8>,
    #[serde(default = "midi_velocity")]
    pub velocity: u8,
    /// A control change: the controller (0..=127) and its `value`.
    pub cc: Option<u8>,
    pub value: Option<u8>,
    /// A program change (0..=127).
    pub program: Option<u8>,
}

fn midi_channel() -> u8 {
    1
}

fn midi_velocity() -> u8 {
    100
}

/// A Home Assistant service call: see [`Action::HomeAssistant`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HaCall {
    /// `domain.service`, e.g. `light.toggle`.
    pub service: String,
    pub entity: Option<String>,
    #[serde(default)]
    pub data: BTreeMap<String, HaValue>,
}

/// A value in a service call's data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum HaValue {
    Bool(bool),
    Int(i64),
    Text(String),
    Ints(Vec<i64>),
}

/// What an `obs` action does: see [`Action::Obs`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum ObsDo {
    Verb(ObsVerb),
    // These two before `Scene`, which has part of what they do.
    Filter(ObsFilter),
    Source(ObsSource),
    Scene {
        scene: String,
    },
    Mute {
        mute: String,
    },
    /// Studio mode's preview.
    Preview {
        preview: String,
    },
    Transition(ObsTransition),
}

/// `{ source = "Webcam" }`: show or hide a source, in `scene` or else the one on air.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObsSource {
    pub source: String,
    pub scene: Option<String>,
    /// Always show it (or always hide it), rather than the other way each time.
    pub show: Option<bool>,
}

/// `{ filter = "Blur", source = "Webcam" }`: turn a source's filter on or off.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObsFilter {
    pub filter: String,
    pub source: String,
    /// Always on (or always off), rather than the other way each time.
    pub on: Option<bool>,
}

/// `{ transition = "Fade", duration = 300 }`: the transition between scenes from now on.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObsTransition {
    pub transition: String,
    /// In milliseconds.
    pub duration: Option<u32>,
}

impl ObsDo {
    fn check(&self) -> Result<(), String> {
        let named = match self {
            ObsDo::Verb(_) => true,
            ObsDo::Scene { scene: n } | ObsDo::Mute { mute: n } | ObsDo::Preview { preview: n } => {
                !n.trim().is_empty()
            }
            ObsDo::Source(s) => {
                !s.source.trim().is_empty() && s.scene.as_ref().is_none_or(|n| !n.trim().is_empty())
            }
            ObsDo::Filter(f) => !f.filter.trim().is_empty() && !f.source.trim().is_empty(),
            ObsDo::Transition(t) => {
                if t.duration.is_some_and(|d| !(50..=20_000).contains(&d)) {
                    return Err("OBS: a transition takes 50 to 20000 milliseconds".into());
                }
                !t.transition.trim().is_empty()
            }
        };
        if named {
            Ok(())
        } else {
            Err("OBS: name the scene, source, filter or transition".into())
        }
    }

    /// Whether what it turns on is worth a warning colour: the audience sees or hears it (or
    /// doesn't hear what they should).
    pub fn is_live(&self) -> bool {
        matches!(
            self,
            ObsDo::Verb(ObsVerb::Record | ObsVerb::Stream | ObsVerb::Pause)
                | ObsDo::Scene { .. }
                | ObsDo::Mute { .. }
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObsVerb {
    /// Start or stop recording.
    Record,
    /// Start or stop streaming.
    Stream,
    /// Pause or resume the recording.
    Pause,
    /// Save the replay buffer.
    Replay,
    /// Start or stop the virtual camera.
    Virtualcam,
    /// Start or stop the replay buffer.
    ReplayBuffer,
    /// Turn studio mode on or off.
    StudioMode,
    /// Studio mode: put the preview on air.
    Transition,
}

/// What a `streamlabs` action does: see [`Action::Streamlabs`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum SlDo {
    Verb(SlVerb),
    // Before `Scene`, which has part of what it does.
    Source(ObsSource),
    Scene { scene: String },
    Mute { mute: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlVerb {
    /// Start or stop recording.
    Record,
    /// Start or stop streaming.
    Stream,
    /// Save the replay buffer.
    Replay,
    /// Start or stop the replay buffer.
    ReplayBuffer,
    /// Turn studio mode on or off.
    StudioMode,
    /// Studio mode: put the preview on air.
    Transition,
}

impl SlDo {
    fn check(&self) -> Result<(), String> {
        let named = match self {
            SlDo::Verb(_) => true,
            SlDo::Scene { scene: n } | SlDo::Mute { mute: n } => !n.trim().is_empty(),
            SlDo::Source(s) => {
                !s.source.trim().is_empty() && s.scene.as_ref().is_none_or(|n| !n.trim().is_empty())
            }
        };
        if named {
            Ok(())
        } else {
            Err("Streamlabs Desktop: name the scene or source".into())
        }
    }

    /// As [`ObsDo::is_live`].
    pub fn is_live(&self) -> bool {
        matches!(
            self,
            SlDo::Verb(SlVerb::Record | SlVerb::Stream) | SlDo::Scene { .. } | SlDo::Mute { .. }
        )
    }
}

/// What a `twitch` action does: see [`Action::Twitch`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum TwitchDo {
    Verb(TwitchVerb),
    /// Play an ad this many seconds long: `{ ad = 60 }`.
    Ad {
        ad: u16,
    },
    /// Mark this moment of the stream, with a few words: `{ marker = "Boss fight" }`.
    Mark {
        marker: String,
    },
    /// Give the stream another title: `{ title = "..." }`.
    Title {
        title: String,
    },
    /// Say something in your chat: `{ say = "Back in five minutes" }`.
    Say {
        say: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TwitchVerb {
    /// Make a clip of the last half minute.
    Clip,
    /// Mark this moment of the stream.
    Marker,
    /// Put the next ad off by five minutes.
    SnoozeAd,
    /// Remove every message from the chat.
    ClearChat,
    /// Chat modes, on or off.
    SlowChat,
    FollowersOnly,
    SubscribersOnly,
    EmotesOnly,
    /// Shield mode, on or off.
    Shield,
}

impl TwitchDo {
    fn check(&self) -> Result<(), String> {
        let (what, words, max) = match self {
            TwitchDo::Verb(_) => return Ok(()),
            TwitchDo::Ad { ad } if (30..=180).contains(ad) && ad % 30 == 0 => return Ok(()),
            TwitchDo::Ad { ad } => {
                return Err(format!(
                    "Twitch: an ad of {ad} seconds: use 30, 60, 90, 120, 150 or 180"
                ));
            }
            TwitchDo::Mark { marker } => ("marker", marker, 140),
            TwitchDo::Title { title } => ("title", title, 140),
            TwitchDo::Say { say } => ("message", say, 500),
        };
        if words.trim().is_empty() {
            return Err(format!("Twitch: the {what} is empty"));
        }
        if words.chars().count() > max {
            return Err(format!("Twitch: a {what} has at most {max} letters"));
        }
        Ok(())
    }
}

/// What a `discord` action does: see [`Action::Discord`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum DiscordDo {
    Verb(DiscordVerb),
    Join(DiscordJoin),
    Sound(DiscordSound),
}

/// `{ soundboard = "1106714396018884649", server = "81384788765712384" }`: play one of Discord's
/// own soundboard sounds in the voice channel.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscordSound {
    /// The sound's id.
    pub soundboard: String,
    /// The server it belongs to; none for Discord's own.
    pub server: Option<String>,
    /// What it's called, for Settings.
    #[allow(dead_code)]
    pub name: Option<String>,
}

/// `{ join = "81384788765712384" }`: join a voice channel, or leave it when in it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscordJoin {
    /// The channel's id.
    pub join: String,
    /// What it's called, for Settings.
    #[allow(dead_code)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscordVerb {
    /// Mute the microphone, or turn it back on.
    Mute,
    /// Deafen, or hear again.
    Deafen,
    /// Push to talk, or voice activity.
    PushToTalk,
    NoiseSuppression,
    /// Leave the voice channel.
    Leave,
}

impl DiscordDo {
    fn check(&self) -> Result<(), String> {
        match self {
            DiscordDo::Join(j)
                if j.join.is_empty() || !j.join.bytes().all(|b| b.is_ascii_digit()) =>
            {
                Err("Discord: choose a voice channel".into())
            }
            DiscordDo::Sound(s)
                if [Some(&s.soundboard), s.server.as_ref()]
                    .iter()
                    .flatten()
                    .any(|id| id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit())) =>
            {
                Err("Discord: choose a sound".into())
            }
            _ => Ok(()),
        }
    }
}

/// Keys for one app, wherever it is: see [`Action::AppKeys`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppKeys {
    /// Named as in a profile's `apps` (`"zoom"`, `"chrome: Meet"`).
    pub app: String,
    pub keys: String,
}

/// The lights switch over every profile's lighting: the LEDs show the profile's colours and
/// effects, the same dimmed, or nothing. Kept between runs in [`crate::state`], never in a
/// profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightSwitch {
    #[default]
    On,
    Dim,
    Off,
}

impl LightSwitch {
    /// How much of its brightness a dimmed light keeps, in percent.
    pub const DIM_PERCENT: u16 = 25;

    /// A brightness (0..=100) as the switch lets it show.
    pub fn scale(self, level: u8) -> u8 {
        match self {
            LightSwitch::On => level,
            LightSwitch::Dim => (u16::from(level) * Self::DIM_PERCENT / 100).max(1) as u8,
            LightSwitch::Off => 0,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            LightSwitch::On => "on",
            LightSwitch::Dim => "dim",
            LightSwitch::Off => "off",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [LightSwitch::On, LightSwitch::Dim, LightSwitch::Off]
            .into_iter()
            .find(|s| s.name() == name)
    }
}

/// What the `lights` action does to the switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchTo {
    On,
    Dim,
    Off,
    Toggle,
    Cycle,
}

impl SwitchTo {
    pub fn from(self, now: LightSwitch) -> LightSwitch {
        match (self, now) {
            (SwitchTo::On, _) => LightSwitch::On,
            (SwitchTo::Dim, _) => LightSwitch::Dim,
            (SwitchTo::Off, _) => LightSwitch::Off,
            (SwitchTo::Toggle, LightSwitch::Off) => LightSwitch::On,
            (SwitchTo::Toggle, _) => LightSwitch::Off,
            (SwitchTo::Cycle, LightSwitch::On) => LightSwitch::Dim,
            (SwitchTo::Cycle, LightSwitch::Dim) => LightSwitch::Off,
            (SwitchTo::Cycle, LightSwitch::Off) => LightSwitch::On,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum PageTo {
    Number(u8),
    Step(PageStep),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageStep {
    Next,
    Previous,
}

impl PageTo {
    /// The page (from 0) this goes to from page `now` of `count`.
    pub fn from(self, now: usize, count: usize) -> usize {
        let count = count.max(1);
        match self {
            PageTo::Number(n) => usize::from(n.max(1) - 1).min(count - 1),
            PageTo::Step(PageStep::Next) => (now + 1) % count,
            PageTo::Step(PageStep::Previous) => (now + count - 1) % count,
        }
    }
}

/// The most pages a profile can have.
pub const MAX_PAGES: usize = 10;

/// Any other app, in a [`Action::ByApp`].
pub const OTHER_APP: &str = "*";

impl Action {
    /// Whether it may hold keys down for as long as its control is.
    pub fn holds(&self) -> bool {
        match self {
            Action::HoldKeys(_) => true,
            Action::ByApp(apps) => apps.values().any(Action::holds),
            _ => false,
        }
    }

    /// Whether it does what `is` says, itself or in what it's made of.
    fn has(&self, is: &impl Fn(&Action) -> bool) -> bool {
        match self {
            Action::Macro(steps) => steps.iter().any(|a| a.has(is)),
            Action::ByApp(apps) => apps.values().any(|a| a.has(is)),
            a => is(a),
        }
    }

    /// For a [`Action::ByApp`]: the action for a window of `exe` titled `title`. A rule that names
    /// words in the title wins over one for the whole program, and either over `"*"`.
    pub fn for_app<'a>(
        apps: &'a BTreeMap<String, Action>,
        exe: &str,
        title: &str,
    ) -> Option<&'a Action> {
        let rules: Vec<(AppRule, &Action)> = apps
            .iter()
            .filter(|(k, _)| k.as_str() != OTHER_APP)
            .filter_map(|(k, a)| AppRule::parse(k).ok().map(|r| (r, a)))
            .collect();
        let find = |with_title: bool| {
            rules
                .iter()
                .find(|(r, _)| r.title.is_some() == with_title && r.matches(exe, title))
                .map(|(_, a)| *a)
        };
        find(true)
            .or_else(|| find(false))
            .or_else(|| apps.get(OTHER_APP))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Timer {
    Minutes(u32),
    Do(TimerDo),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimerDo {
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopwatchDo {
    /// Start, pause or resume.
    Start,
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinTo {
    Toggle,
    On,
    Off,
}

impl PinTo {
    pub fn from(self, now: bool) -> bool {
        match self {
            PinTo::Toggle => !now,
            PinTo::On => true,
            PinTo::Off => false,
        }
    }
}

/// See [`Action::MonitorInput`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MonitorInput {
    /// Counted from 1, as for brightness.
    #[serde(default = "first_monitor")]
    pub monitor: usize,
    pub input: Inputs,
}

fn first_monitor() -> usize {
    1
}

/// The input to switch to, or several to go round.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Inputs {
    One(InputPort),
    Round(Vec<InputPort>),
}

impl Inputs {
    pub fn all(&self) -> &[InputPort] {
        match self {
            Inputs::One(i) => std::slice::from_ref(i),
            Inputs::Round(all) => all,
        }
    }
}

/// A monitor's input, as the number monitors know it by (MCCS, VCP code 0x60).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputPort(pub u8);

impl InputPort {
    /// The names MCCS gives them. USB-C has none of its own: 27 is what most monitors use.
    const NAMES: [(&str, u8); 9] = [
        ("dp1", 15),
        ("dp2", 16),
        ("hdmi1", 17),
        ("hdmi2", 18),
        ("usbc", 27),
        ("dvi1", 3),
        ("dvi2", 4),
        ("vga1", 1),
        ("vga2", 2),
    ];
}

impl std::fmt::Display for InputPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match Self::NAMES.iter().find(|(_, n)| *n == self.0) {
            Some((name, _)) => f.write_str(name),
            None => write!(f, "input {}", self.0),
        }
    }
}

impl<'de> Deserialize<'de> for InputPort {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Number(u8),
            Name(String),
        }
        match Written::deserialize(d)? {
            Written::Number(n) => Ok(Self(n)),
            Written::Name(s) => Self::NAMES
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(s.trim()))
                .map(|(_, n)| Self(*n))
                .ok_or_else(|| {
                    let names: Vec<&str> = Self::NAMES.iter().map(|(n, _)| *n).collect();
                    serde::de::Error::custom(format!(
                        "monitor input {s:?}: use one of {}, or the monitor's own number",
                        names.join(", ")
                    ))
                }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Brightness {
    All(i32),
    One { monitor: usize, step: i32 },
}

impl Brightness {
    pub fn monitor(&self) -> Option<usize> {
        match self {
            Brightness::All(_) => None,
            Brightness::One { monitor, .. } => Some(*monitor),
        }
    }

    pub fn step(&self) -> i32 {
        match self {
            Brightness::All(s) | Brightness::One { step: s, .. } => *s,
        }
    }

    fn reversed(&self) -> Self {
        match self {
            Brightness::All(s) => Brightness::All(-s),
            Brightness::One { monitor, step } => Brightness::One {
                monitor: *monitor,
                step: -step,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Mic {
    Step(i32),
    Do(MicDo),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicDo {
    /// Mute if it's on, unmute if it's muted.
    Mute,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum AppVolume {
    Front(i32),
    App {
        app: Apps,
        step: i32,
    },
    /// Mute the app in front if it's playing, unmute it if it's muted.
    FrontDo(MicDo),
    /// The same for a named app.
    AppDo {
        app: Apps,
        step: MicDo,
    },
}

/// One app by its program's name, or several that are set together.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Apps {
    One(String),
    Many(Vec<String>),
}

impl Apps {
    pub fn names(&self) -> &[String] {
        match self {
            Apps::One(a) => std::slice::from_ref(a),
            Apps::Many(all) => all,
        }
    }

    fn check(&self) -> Result<(), String> {
        if self.names().is_empty() {
            return Err("app_volume: name an app".into());
        }
        self.names()
            .iter()
            .try_for_each(|a| AppRule::parse(a).map(|_| ()))
    }
}

impl AppVolume {
    fn reversed(&self) -> Self {
        match self {
            AppVolume::Front(n) => AppVolume::Front(-n),
            AppVolume::App { app, step } => AppVolume::App {
                app: app.clone(),
                step: -step,
            },
            AppVolume::FrontDo(_) | AppVolume::AppDo { .. } => self.clone(),
        }
    }
}

/// What is noted on the computer's own screen as it changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Notices {
    Off,
    /// The levels the hub sets, and what a knob with a name does.
    #[default]
    Levels,
    /// Those, and the profile that comes up.
    All,
}

/// Limits on macros, so a slip in the config can't keep the deck busy for long.
pub const MACRO_STEPS: usize = 100;
pub const WAIT_MAX_MS: u32 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum RunSpec {
    Program(String),
    Argv(Vec<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Media {
    PlayPause,
    Next,
    Previous,
    Stop,
    Mute,
    VolumeUp,
    VolumeDown,
}

/// A binding for something that turns.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Turn {
    /// A different action for each direction.
    Split {
        clockwise: Action,
        anticlockwise: Action,
    },
    /// One action; `volume` and `scroll` follow the direction, anything else fires either way.
    Same(Action),
}

impl Turn {
    pub fn action(&self, clockwise: bool) -> Action {
        match self {
            Turn::Split {
                clockwise: cw,
                anticlockwise: acw,
            } => if clockwise { cw } else { acw }.clone(),
            Turn::Same(a) => match (a, clockwise) {
                (Action::Volume(n), false) => Action::Volume(-n),
                (Action::Scroll(n), false) => Action::Scroll(-n),
                (Action::AppVolume(v), false) => Action::AppVolume(v.reversed()),
                (Action::Mic(Mic::Step(n)), false) => Action::Mic(Mic::Step(-n)),
                (Action::Brightness(b), false) => Action::Brightness(b.reversed()),
                (Action::HubBrightness(n), false) => Action::HubBrightness(-n),
                (Action::Seek(n), false) => Action::Seek(-n),
                (Action::Page(PageTo::Step(PageStep::Next)), false) => {
                    Action::Page(PageTo::Step(PageStep::Previous))
                }
                (Action::Page(PageTo::Step(PageStep::Previous)), false) => {
                    Action::Page(PageTo::Step(PageStep::Next))
                }
                // Each app's action follows the direction as it would on its own.
                (Action::ByApp(apps), false) => Action::ByApp(
                    apps.iter()
                        .map(|(app, a)| (app.clone(), Turn::Same(a.clone()).action(false)))
                        .collect(),
                ),
                _ => a.clone(),
            },
        }
    }
}

impl Config {
    /// Where the config lives when `--config` is not given: `%APPDATA%\MisterHUB\config.toml`,
    /// or beside a portable copy (see [`crate::dirs`]).
    pub fn default_path() -> Option<PathBuf> {
        crate::dirs::roaming().map(|d| d.join("config.toml"))
    }

    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let mut cfg = Self::parse(&text).with_context(|| format!("in {}", path.display()))?;
        // Image paths are relative to the config file.
        let base = path.parent().unwrap_or(Path::new("."));
        cfg.resolve_paths(base);
        Ok(cfg)
    }

    pub fn parse(text: &str) -> anyhow::Result<Self> {
        // Read as written first, so mistakes are reported with their place in the file.
        let mut cfg: Config = toml::from_str(text)?;
        cfg.validate()?;
        let mut doc: toml::Table = toml::from_str(text)?;
        if crate::inherit::resolve(&mut doc)? {
            cfg = toml::Value::Table(doc).try_into()?;
            cfg.validate()?;
        }
        for p in &mut cfg.profiles {
            for k in p.all_keys_mut() {
                if let Some(t) = &mut k.toggle {
                    t.flip = Some(Action::Toggle(k.key));
                }
                // Allowing what Claude asks does its own asking.
                let asks = matches!(k.press(), Some(Action::Claude(ClaudeDo::Allow)));
                if k.confirm && !asks && k.press().is_some() {
                    k.ask = Some(Action::Confirm(k.key));
                }
            }
            if !p.dial.menu.is_empty() {
                p.dial.turn = Some(Turn::Split {
                    clockwise: Action::Menu(MenuDo::Next),
                    anticlockwise: Action::Menu(MenuDo::Previous),
                });
                p.dial.press = Some(Action::Menu(MenuDo::Run));
            }
            let d = &mut p.dial;
            if d.plugin.is_some() || !d.menu.is_empty() {
                d.jobs.clear();
            } else if !d.jobs.is_empty() {
                for j in d.jobs.iter_mut().filter(|j| j.screen.is_none()) {
                    j.screen = d.screen.clone();
                    j.zone = d.zone.clone();
                }
                d.press = Some(Action::NextJob(None));
            }
            for (pos, k) in &mut p.knobs {
                if k.plugin.is_some() {
                    k.jobs.clear();
                } else if !k.jobs.is_empty() {
                    for j in &mut k.jobs {
                        j.color = j.color.or(k.color);
                    }
                    k.press = Some(Action::NextJob(Some(*pos)));
                }
            }
            // The first page goes on show.
            if !p.pages.is_empty() {
                p.keys = std::mem::take(&mut p.pages[0].keys);
            }
        }
        Ok(cfg)
    }

    /// Pictures and fonts relative to the config's folder become full paths. One on another
    /// computer is left out: just opening it would make Windows sign in there (handing over a
    /// hash of the password), and a shared profile could point anywhere.
    pub(crate) fn resolve_paths(&mut self, base: &Path) {
        let fix = |p: &mut Option<PathBuf>| {
            let Some(path) = p.as_mut() else { return };
            if is_network_path(&path.to_string_lossy()) {
                crate::log!("not using {}: it's on another computer", path.display());
                *p = None;
            } else if path.is_relative() {
                *path = base.join(&*path);
            }
        };
        let fix_icon = |icon: &mut Option<IconName>| {
            if let Some(IconName::Picture(p)) = icon {
                let mut path = Some(std::mem::take(&mut p.path));
                fix(&mut path);
                *icon = path.map(|p| IconName::Picture(crate::icons::OwnPicture::new(p)));
            }
        };
        fix(&mut self.font);
        if let Some(s) = self.screensaver.as_mut() {
            fix(&mut s.image);
        }
        for p in &mut self.profiles {
            fix(&mut p.keypad.screen);
            fix(&mut p.keypad.scene);
            fix_icon(&mut p.icon);
            for m in &mut p.dial.menu {
                fix_icon(&mut m.icon);
            }
            if let Some(Screen::Image(s)) = &p.dial.screen {
                let mut s = Some(s.clone());
                fix(&mut s);
                p.dial.screen = s.map(Screen::Image);
            }
            for j in &mut p.dial.jobs {
                if let Some(Screen::Image(s)) = &j.screen {
                    let mut s = Some(s.clone());
                    fix(&mut s);
                    j.screen = s.map(Screen::Image);
                }
            }
            for k in p.all_keys_mut() {
                fix(&mut k.image);
                fix_icon(&mut k.icon);
                if let Some(t) = k.toggle.as_mut() {
                    fix(&mut t.image);
                    fix_icon(&mut t.icon);
                }
                for l in &mut k.looks {
                    fix(&mut l.image);
                    fix_icon(&mut l.icon);
                }
            }
        }
    }

    fn validate(&self) -> anyhow::Result<()> {
        if self.profiles.is_empty() {
            bail!("no [[profiles]] defined");
        }
        let names: Vec<&str> = self.profiles.iter().map(|p| p.name.as_str()).collect();
        for (i, n) in names.iter().enumerate() {
            if names[..i].contains(n) {
                bail!("profile {n:?} is defined twice");
            }
        }
        if let Some(p) = &self.profile
            && !names.contains(&p.as_str())
        {
            bail!("start profile {p:?} does not exist");
        }
        if let Some(level) = self.lighting.levels().flatten().find(|&l| l > 100) {
            bail!("lighting brightness {level} is over 100");
        }
        let mut claimed: Vec<(&AppRule, &str)> = Vec::new();
        for p in &self.profiles {
            for rule in &p.apps {
                if let Some((_, other)) = claimed.iter().find(|(r, _)| *r == rule) {
                    bail!(
                        "app \"{rule}\" is in both profile {other:?} and {:?}",
                        p.name
                    );
                }
                claimed.push((rule, &p.name));
            }
        }
        for p in &self.profiles {
            if !p.keys.is_empty() && !p.pages.is_empty() {
                bail!(
                    "profile {:?}: list its keys under keys or under pages, not both",
                    p.name
                );
            }
            if p.pages.len() > MAX_PAGES {
                bail!(
                    "profile {:?} has {} pages; {MAX_PAGES} at most",
                    p.name,
                    p.pages.len()
                );
            }
        }
        for p in &self.profiles {
            for (n, keys) in p.key_lists() {
                let ctx = |what: String| {
                    if p.pages.is_empty() {
                        format!("profile {:?}: {what}", p.name)
                    } else {
                        format!("profile {:?}, page {}: {what}", p.name, n + 1)
                    }
                };
                let mut seen = [false; 15];
                for k in keys {
                    if k.key > 14 {
                        bail!(ctx(format!("key {} is out of range 0..=14", k.key)));
                    }
                    if std::mem::replace(&mut seen[k.key as usize], true) {
                        bail!(ctx(format!("key {} is bound twice", k.key)));
                    }
                    if let Some(px) = k.label_size
                        && !(6..=48).contains(&px)
                    {
                        bail!(ctx(format!(
                            "key {}: label_size {px} is outside 6..=48",
                            k.key
                        )));
                    }
                    if let Some(app) = &k.running {
                        crate::apps::check(app)
                            .map_err(|e| anyhow::anyhow!(ctx(format!("key {}: {e}", k.key))))?;
                    }
                    if let Some(s) = &k.session {
                        s.check()
                            .map_err(|e| anyhow::anyhow!(ctx(format!("key {}: {e}", k.key))))?;
                    }
                    if let Some(ms) = k.repeat
                        && !(REPEAT_MIN..=REPEAT_MAX).contains(&ms)
                    {
                        bail!(ctx(format!(
                            "key {}: repeat {ms} is outside {REPEAT_MIN}..={REPEAT_MAX} milliseconds",
                            k.key
                        )));
                    }
                    if let Some(e) = &k.entity {
                        check_entity(e)
                            .map_err(|e| anyhow::anyhow!(ctx(format!("key {}: {e}", k.key))))?;
                    }
                    for l in &k.looks {
                        l.when
                            .check()
                            .map_err(|e| anyhow::anyhow!(ctx(format!("key {}: {e}", k.key))))?;
                    }
                    if let Some(i) = k.looks.iter().position(|l| l.when == When::Always) {
                        bail!(ctx(format!(
                            "key {}: look {} is for \"always\"; set that on the key itself",
                            k.key,
                            i + 1
                        )));
                    }
                }
            }
            let ctx = |what: String| format!("profile {:?}: {what}", p.name);
            for level in [p.keypad.backlight, p.dial.backlight].into_iter().flatten() {
                if level > 100 {
                    bail!(ctx(format!("backlight {level} is over 100")));
                }
            }
            if let Some(level) = p.lighting.levels().flatten().find(|&l| l > 100) {
                bail!(ctx(format!("lighting brightness {level} is over 100")));
            }
            // Only a key's own press may allow what Claude asks: the key shows what that is.
            let own_press = |a: &Action| {
                p.key_lists()
                    .flat_map(|(_, keys)| keys)
                    .filter(|k| k.toggle.is_none())
                    .filter_map(|k| k.action.as_ref())
                    .any(|x| std::ptr::eq(x, a))
            };
            for a in p.all_actions() {
                if *a == Action::Claude(ClaudeDo::Allow) && own_press(a) {
                    continue;
                }
                check_action(a, &names, false).map_err(|e| anyhow::anyhow!(ctx(e)))?;
            }
            for (no, f) in &p.faders {
                if let Some(s) = &f.sets {
                    s.check()
                        .map_err(|e| anyhow::anyhow!(ctx(format!("fader {}: {e}", no.0))))?;
                }
            }
            if p.dial.menu.len() > MENU_MAX {
                bail!(ctx(format!("the dial's menu has over {MENU_MAX} lines")));
            }
            for jobs in p.knobs.values().map(|k| &k.jobs).chain([&p.dial.jobs]) {
                if jobs.len() > JOBS_MAX {
                    bail!(ctx(format!(
                        "a knob or the dial has over {JOBS_MAX} more jobs"
                    )));
                }
            }
            let home = Some(Screen::Live(Live::Home));
            if p.dial.screen == home || p.dial.jobs.iter().any(|j| j.screen == home) {
                bail!(ctx("\"home\" is for keys, which say what of it".into()));
            }
            if p.dial.jobs.iter().any(|j| j.color.is_some()) {
                bail!(ctx(
                    "a job's color is for knobs: the dial has no light".into()
                ));
            }
            if (p.knobs.values().flat_map(|k| &k.jobs)).any(|j| j.screen.is_some()) {
                bail!(ctx("a job's screen is for the dial: knobs have none".into()));
            }
            let mut ids: Vec<&str> = Vec::new();
            for (what, pa) in p.plugin_actions() {
                if pa.state.is_some() && what != STEP {
                    bail!(ctx(format!(
                        "{what}: state is for plugin actions run as a step"
                    )));
                }
                if pa.action.trim().is_empty() || pa.id.trim().is_empty() {
                    bail!(ctx(format!(
                        "{what}: a plugin action needs an action and an id"
                    )));
                }
                if ids.contains(&pa.id.as_str()) {
                    bail!(ctx(format!("plugin action id {:?} is used twice", pa.id)));
                }
                ids.push(&pa.id);
            }
        }
        if let Some(ms) = self.timing.hold_ms
            && !Timing::HOLD_RANGE.contains(&ms)
        {
            bail!("timing.hold_ms {ms} is outside {:?}", Timing::HOLD_RANGE);
        }
        if let Some(w) = &self.weather
            && w.place.trim().is_empty()
        {
            bail!("[weather] needs a place");
        }
        if let Some(s) = &self.screensaver {
            if !Screensaver::AFTER_RANGE.contains(&s.after) {
                bail!(
                    "screensaver.after {} is outside {:?} minutes",
                    s.after,
                    Screensaver::AFTER_RANGE
                );
            }
            if let Some(b) = s.brightness
                && b > 100
            {
                bail!("screensaver.brightness {b} is over 100");
            }
            if s.show == SaverShow::Picture && s.image.is_none() {
                bail!("a picture screensaver needs an image");
            }
        }
        if let Some(Err(e)) = self.sounds.as_ref().map(SoundSettings::check) {
            bail!("[sounds] {e}");
        }
        let names: Vec<&str> = self.profiles.iter().map(|p| p.name.as_str()).collect();
        for (i, a) in self.automatic.iter().enumerate() {
            if let Err(e) = a.check(&names) {
                bail!("automatic action {}: {e}", i + 1);
            }
        }
        for (i, s) in self.status_lights.iter().enumerate() {
            if let Err(e) = s.when.check() {
                bail!("status light {}: {e}", i + 1);
            }
            if let Some(Level::Fixed(l)) = s.brightness
                && l > 100
            {
                bail!("status light {}: brightness {l} is over 100", i + 1);
            }
            if s.color.is_none() && s.effect.is_none() && s.brightness.is_none() {
                bail!(
                    "status light {}: set a color, an effect or a brightness",
                    i + 1
                );
            }
        }
        if let Some(port) = self.api.port
            && port < 1024
        {
            bail!("api.port {port} is below 1024");
        }
        if let Some(port) = self.on_screen.port
            && port < 1024
        {
            bail!("on_screen.port {port} is below 1024");
        }
        if self.on_screen.phones && self.api_port() == Some(self.on_screen.port()) {
            bail!(
                "api.port and on_screen.port are both {}",
                self.on_screen.port()
            );
        }
        if let Some(ms) = self.timing.double_ms
            && !Timing::DOUBLE_RANGE.contains(&ms)
        {
            bail!(
                "timing.double_ms {ms} is outside {:?}",
                Timing::DOUBLE_RANGE
            );
        }
        Ok(())
    }

    /// The port to listen on for scripts, or for Claude Code's hooks alone.
    pub fn api_port(&self) -> Option<u16> {
        (self.api.enabled || self.claude.enabled).then(|| self.api.port())
    }

    /// Whether what Claude asks can be answered here: it's turned on, and there's a key for it.
    pub fn answers_claude(&self) -> bool {
        self.claude.enabled
            && self.claude.answer
            && self.profiles.iter().any(|p| {
                let answers =
                    |a: &Action| matches!(a, Action::Claude(ClaudeDo::Allow | ClaudeDo::Deny));
                p.all_actions().into_iter().any(|a| a.has(&answers))
            })
    }

    pub fn start_profile(&self) -> usize {
        self.profile
            .as_deref()
            .and_then(|n| self.index_of(n))
            .unwrap_or(0)
    }

    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.profiles.iter().position(|p| p.name == name)
    }

    /// Whether `a` could be bound in this config (for actions that come from the API).
    pub fn check(&self, a: &Action) -> Result<(), String> {
        let names: Vec<&str> = self.profiles.iter().map(|p| p.name.as_str()).collect();
        check_action(a, &names, false)
    }

    /// The profile that takes over while a window of `exe` titled `title` is in front: a rule
    /// that names words in the title wins over one for the whole program; otherwise the first
    /// profile listed.
    pub fn profile_for_app(&self, exe: &str, title: &str) -> Option<usize> {
        let find = |with_title: bool| {
            self.profiles.iter().position(|p| {
                p.apps
                    .iter()
                    .any(|r| r.title.is_some() == with_title && r.matches(exe, title))
            })
        };
        find(true).or_else(|| find(false))
    }

    /// The first profile that stays on in calls with an app among `in_call` (as
    /// [`crate::in_use::apps`] names them).
    pub fn profile_for_call(&self, in_call: &[String]) -> Option<usize> {
        self.profiles.iter().position(|p| {
            p.stay_in_calls
                && p.apps
                    .iter()
                    .any(|r| in_call.iter().any(|a| crate::in_use::same_app(&r.exe, a)))
        })
    }

    /// LED settings for `module` under profile `p`: the profile's lighting first, then the
    /// top-level lighting; within each, the module's own section before the shared fields.
    pub fn light(&self, p: &Profile, module: LedModule) -> Light {
        p.lighting
            .for_module(module)
            .or(self.lighting.for_module(module))
    }
}

/// The furthest one step of a knob, or a press, may go: far past the end of anything it sets.
const STEP_MAX: u32 = 1000;
/// The same for `seek`, in seconds: a day.
const SEEK_MAX: u32 = 86_400;

/// How far `a` moves something in one go, and the furthest it may.
fn step_of(a: &Action) -> Option<(i32, u32)> {
    match a {
        Action::Volume(n) | Action::Scroll(n) | Action::HubBrightness(n) => Some((*n, STEP_MAX)),
        Action::Seek(n) => Some((*n, SEEK_MAX)),
        Action::Brightness(b) => Some((b.step(), STEP_MAX)),
        Action::Mic(Mic::Step(n))
        | Action::AppVolume(AppVolume::Front(n) | AppVolume::App { step: n, .. }) => {
            Some((*n, STEP_MAX))
        }
        _ => None,
    }
}

fn check_action(a: &Action, profiles: &[&str], in_macro: bool) -> Result<(), String> {
    if let Some((n, most)) = step_of(a)
        && n.unsigned_abs() > most
    {
        return Err(format!("a step of {n}: use -{most} to {most}"));
    }
    match a {
        Action::Keys(combo) => {
            actions::parse_combo(combo)?;
        }
        Action::Profile(t) if !profiles.contains(&t.as_str()) => {
            return Err(format!("switches to unknown profile {t:?}"));
        }
        Action::LastProfile(false) => {
            return Err("last_profile = false does nothing: leave it out".into());
        }
        Action::Run(RunSpec::Argv(v)) if v.is_empty() => {
            return Err("run = [] has no program".into());
        }
        Action::Wait(_) if !in_macro => {
            return Err("wait only works inside a macro".into());
        }
        Action::LetGo(_) if !in_macro => {
            return Err("let_go only works inside a macro".into());
        }
        Action::Wait(ms) if *ms > WAIT_MAX_MS => {
            return Err(format!("wait {ms} is over {WAIT_MAX_MS} ms"));
        }
        Action::Macro(_) if in_macro => return Err("a macro can't hold another macro".into()),
        Action::Macro(steps) if steps.is_empty() => return Err("macro = [] has no steps".into()),
        Action::Macro(steps) if steps.len() > MACRO_STEPS => {
            return Err(format!("a macro has over {MACRO_STEPS} steps"));
        }
        Action::Macro(steps) => {
            for s in steps {
                check_action(s, profiles, true)?;
            }
        }
        Action::AppVolume(AppVolume::App { app, .. } | AppVolume::AppDo { app, .. }) => {
            app.check()?;
        }
        Action::Output(name) | Action::Input(name) if name.trim().is_empty() => {
            return Err("name a device, or say \"next\"".into());
        }
        Action::Brightness(Brightness::One { monitor: 0, .. }) => {
            return Err("monitors are counted from 1".into());
        }
        Action::GameKeys(combo) => {
            crate::actions::parse_combo(combo)?;
        }
        Action::HoldKeys(combo) => {
            crate::actions::parse_combo(combo)?;
        }
        Action::MonitorInput(MonitorInput { monitor: 0, .. }) => {
            return Err("monitors are counted from 1".into());
        }
        Action::MonitorInput(m) if m.input.all().is_empty() => {
            return Err("monitor_input: name an input".into());
        }
        Action::AppKeys(k) => {
            AppRule::parse(&k.app)?;
            crate::actions::parse_combo(&k.keys)?;
        }
        Action::Midi(m) => {
            let kinds = [m.note.is_some(), m.cc.is_some(), m.program.is_some()];
            if kinds.iter().filter(|&&k| k).count() != 1 {
                return Err("MIDI: give one of note, cc or program".into());
            }
            if !(1..=16).contains(&m.channel) {
                return Err(format!("MIDI channel {}: use 1 to 16", m.channel));
            }
            if m.cc.is_some() && m.value.is_none() {
                return Err("MIDI: a cc needs a value".into());
            }
            let big = [m.note, m.cc, m.value, m.program, Some(m.velocity)];
            if let Some(n) = big.into_iter().flatten().find(|&n| n > 127) {
                return Err(format!("MIDI value {n}: use 0 to 127"));
            }
        }
        Action::HomeAssistant(c) => {
            let part = |s: &str| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            };
            match c.service.split_once('.') {
                Some((d, s)) if part(d) && part(s) => {}
                _ => {
                    return Err(format!(
                        "Home Assistant service {:?}: use domain.service, like light.toggle",
                        c.service
                    ));
                }
            }
            if let Some(e) = &c.entity
                && !matches!(e.split_once('.'), Some((d, o)) if part(d) && part(o))
            {
                return Err(format!(
                    "Home Assistant entity {e:?}: use domain.name, like light.desk"
                ));
            }
        }
        Action::Obs(what) => what.check()?,
        Action::Streamlabs(what) => what.check()?,
        Action::Twitch(what) => what.check()?,
        Action::Discord(what) => what.check()?,
        Action::Close(c) => {
            if let Some(app) = c.app() {
                crate::apps::check(app)?;
            }
        }
        Action::Sound(Sound::Play(s)) => {
            if s.file.is_some() == s.folder.is_some() {
                return Err("sound: give either a file or a folder".into());
            }
            if s.volume > 100 {
                return Err(format!("sound: volume {} is over 100", s.volume));
            }
            let longest = PlaySound::LONGEST_FADE;
            if s.fade_in.max(s.fade_out).is_some_and(|f| f > longest) {
                return Err(format!("sound: fades take up to {longest} seconds"));
            }
            check_talk(s.push_to_talk.as_deref())?;
        }
        Action::Lighting(SetLighting::Set(s)) => {
            if s.effect.is_none() && s.color.is_none() && s.brightness.is_none() {
                return Err("lighting: give an effect, a color or a brightness".into());
            }
            if let Some(b) = s.brightness.filter(|&b| b > 100) {
                return Err(format!("lighting brightness {b} is over 100"));
            }
        }
        Action::Claude(ClaudeDo::Allow) => {
            return Err("claude = \"allow\" is only for a key's own press".into());
        }
        Action::Toggle(_) => return Err("a toggle is set on the key, not as an action".into()),
        Action::Confirm(_) => return Err("confirm is set on the key, not as an action".into()),
        Action::Menu(_) => return Err("a menu is set on the dial, not as an action".into()),
        Action::NextJob(_) => return Err("jobs are set on a knob, not as an action".into()),
        Action::Timer(Timer::Minutes(m)) if !(1..=24 * 60).contains(m) => {
            return Err(format!("a timer of {m} minutes: use 1 to 1440"));
        }
        Action::Page(PageTo::Number(n)) if *n == 0 || usize::from(*n) > MAX_PAGES => {
            return Err(format!("page {n}: pages go from 1 to {MAX_PAGES}"));
        }
        Action::ByApp(apps) if apps.is_empty() => {
            return Err("by_app = {} names no app".into());
        }
        Action::ByApp(apps) => {
            for (app, a) in apps {
                if app != OTHER_APP {
                    AppRule::parse(app)?;
                }
                if matches!(a, Action::ByApp(_)) {
                    return Err(format!("by_app: {app:?} can't depend on the app again"));
                }
                check_action(a, profiles, in_macro).map_err(|e| format!("for {app}: {e}"))?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Where [`Profile::plugin_actions`] says a plugin action run as an action is.
const STEP: &str = "a plugin step";

impl Action {
    /// The plugin actions this runs, its steps' and each app's included.
    pub fn plugins<'a>(&'a self, out: &mut Vec<&'a PluginAction>) {
        match self {
            Action::Plugin(pa) => out.push(pa),
            Action::Macro(steps) => steps.iter().for_each(|s| s.plugins(out)),
            Action::ByApp(apps) => {
                for a in apps.values() {
                    a.plugins(out);
                }
            }
            _ => {}
        }
    }
}

impl Profile {
    fn all_actions(&self) -> Vec<&Action> {
        self.actions_with(self.key_lists().flat_map(|(_, keys)| keys))
    }

    /// The plugin actions the controls on show run as actions, rather than being given over to.
    pub fn plugin_steps(&self) -> Vec<&PluginAction> {
        let mut v = Vec::new();
        for a in self.actions_with(self.keys.iter()) {
            a.plugins(&mut v);
        }
        v
    }

    /// How many jobs the knob at `pos`, or the dial, has.
    pub fn job_count(&self, pos: Option<KnobPos>) -> usize {
        1 + match pos {
            Some(pos) => self.knobs.get(&pos).map_or(0, |k| k.jobs.len()),
            None => self.dial.jobs.len(),
        }
    }

    /// Put each knob and the dial on the job it's on in `was`, where it has as many still.
    pub fn keep_jobs(&mut self, was: &Self) {
        for (&pos, &at) in &was.jobs_at {
            if self.job_count(pos) == was.job_count(pos) {
                for _ in 0..at {
                    self.next_job(pos);
                }
            }
        }
    }

    /// Go on to the next job of the knob at `pos`, or of the dial. Whether it has another.
    pub fn next_job(&mut self, pos: Option<KnobPos>) -> bool {
        let n = self.job_count(pos);
        if n > 1 {
            let at = self.jobs_at.entry(pos).or_default();
            *at = (*at + 1) % n;
        }
        let Some(pos) = pos else {
            let d = &mut self.dial;
            let Some(next) = d.jobs.pop_front() else {
                return false;
            };
            d.jobs.push_back(Job {
                label: std::mem::replace(&mut d.label, next.label),
                turn: std::mem::replace(&mut d.turn, next.turn),
                color: None,
                screen: std::mem::replace(&mut d.screen, next.screen),
                zone: std::mem::replace(&mut d.zone, next.zone),
            });
            return true;
        };
        let Some(k) = self.knobs.get_mut(&pos) else {
            return false;
        };
        let Some(next) = k.jobs.pop_front() else {
            return false;
        };
        k.jobs.push_back(Job {
            label: std::mem::replace(&mut k.label, next.label),
            turn: std::mem::replace(&mut k.turn, next.turn),
            color: std::mem::replace(&mut k.color, next.color),
            screen: None,
            zone: None,
        });
        true
    }

    /// Every action of `keys` and of the other controls.
    fn actions_with<'a>(&'a self, keys: impl Iterator<Item = &'a KeyBinding>) -> Vec<&'a Action> {
        let mut v: Vec<&Action> = Vec::new();
        fn turn_actions<'a>(t: &'a Option<Turn>, v: &mut Vec<&'a Action>) {
            match t {
                Some(Turn::Split {
                    clockwise,
                    anticlockwise,
                }) => {
                    v.push(clockwise);
                    v.push(anticlockwise);
                }
                Some(Turn::Same(a)) => v.push(a),
                None => {}
            }
        }
        for k in keys {
            v.extend([&k.action, &k.hold, &k.double].into_iter().flatten());
            v.extend(k.toggle.as_ref().and_then(|t| t.action.as_ref()));
        }
        turn_actions(&self.dial.turn, &mut v);
        v.extend(self.dial.menu.iter().filter_map(|m| m.action.as_ref()));
        v.extend(
            [&self.dial.press, &self.dial.hold, &self.dial.double]
                .into_iter()
                .flatten(),
        );
        for j in &self.dial.jobs {
            turn_actions(&j.turn, &mut v);
        }
        for k in self.knobs.values() {
            turn_actions(&k.turn, &mut v);
            for j in &k.jobs {
                turn_actions(&j.turn, &mut v);
            }
            v.extend([&k.press, &k.hold, &k.double].into_iter().flatten());
        }
        for w in self.wheels.values() {
            turn_actions(&w.turn, &mut v);
        }
        v
    }

    /// Plugin actions in this profile, with where each is ("key 3", "dial", "knob left", or
    /// [`STEP`]).
    pub fn plugin_actions(&self) -> Vec<(String, &PluginAction)> {
        let mut v: Vec<(String, &PluginAction)> = Vec::new();
        for (n, keys) in self.key_lists() {
            for k in keys {
                if let Some(pa) = &k.plugin {
                    let page = if self.pages.is_empty() {
                        String::new()
                    } else {
                        format!("page {}, ", n + 1)
                    };
                    v.push((format!("{page}key {}", k.key), pa));
                }
            }
        }
        if let Some(pa) = &self.dial.plugin {
            v.push(("dial".into(), pa));
        }
        for (pos, k) in &self.knobs {
            if let Some(pa) = &k.plugin {
                v.push((format!("knob {pos:?}").to_lowercase(), pa));
            }
        }
        let mut steps = Vec::new();
        for a in self.all_actions() {
            a.plugins(&mut steps);
        }
        v.extend(steps.into_iter().map(|pa| (STEP.to_owned(), pa)));
        v
    }

    /// A key of the page on show.
    pub fn key(&self, index: u8) -> Option<&KeyBinding> {
        self.keys.iter().find(|k| k.key == index)
    }

    /// Each page's list of keys, with the page's number from 0: the page on show first.
    pub fn key_lists(&self) -> impl Iterator<Item = (usize, &Vec<KeyBinding>)> {
        // The page on show lives in `keys`; its slot in `pages` is empty meanwhile.
        std::iter::once((self.page, &self.keys)).chain(
            self.pages
                .iter()
                .enumerate()
                .filter(move |(n, _)| *n != self.page)
                .map(|(n, p)| (n, &p.keys)),
        )
    }

    fn all_keys_mut(&mut self) -> impl Iterator<Item = &mut KeyBinding> {
        self.keys
            .iter_mut()
            .chain(self.pages.iter_mut().flat_map(|p| p.keys.iter_mut()))
    }

    pub fn page_count(&self) -> usize {
        self.pages.len().max(1)
    }

    /// Put page `n` (from 0) on show. Whether that changed anything.
    pub fn show_page(&mut self, n: usize) -> bool {
        if n == self.page || n >= self.pages.len() {
            return false;
        }
        let shown = std::mem::take(&mut self.keys);
        self.pages[self.page].keys = shown;
        self.keys = std::mem::take(&mut self.pages[n].keys);
        self.page = n;
        true
    }
}

/// Whether `s` names a file on another computer: `\\server\share\…`, `//server/…`, or a
/// Windows device path (`\\?\`, `\\.\`, `\??\`), which can reach one too.
pub fn is_network_path(s: &str) -> bool {
    let s = s.trim();
    s.starts_with("\\\\")
        || s.starts_with("//")
        || s.starts_with("\\??\\")
        || s.starts_with("\\/")
        || s.starts_with("/\\")
}
#[cfg(test)]
mod tests {
    use super::*;

    /// What's in profile "A" with `lines`, or why it isn't taken.
    fn profile(lines: &str) -> Result<Profile, String> {
        let text = format!("[[profiles]]\nname = \"A\"\n{lines}");
        let cfg = Config::parse(&text).map_err(|e| format!("{e:#}"))?;
        Ok(cfg.profiles.into_iter().next().unwrap())
    }

    fn action(a: &str) -> Result<Action, String> {
        let p = profile(&format!("[[profiles.keys]]\nkey = 0\naction = {a}"))?;
        Ok(p.key(0).unwrap().action.clone().unwrap())
    }

    #[test]
    fn hours_go_over_midnight() {
        let h = |s| Hours::parse(s).unwrap();
        let day = h("09:00-17:30");
        assert!(day.has(9 * 60) && day.has(17 * 60 + 29));
        assert!(!day.has(17 * 60 + 30) && !day.has(8 * 60 + 59));
        let night = h("22:00 - 7:00");
        assert!(night.has(23 * 60) && night.has(0) && night.has(6 * 60 + 59));
        assert!(!night.has(7 * 60) && !night.has(12 * 60));
        for bad in [
            "",
            "9-17",
            "09:00",
            "24:00-07:00",
            "09:60-10:00",
            "9:0-10:00",
            "+9:00-10:00",
            "09:00-09:00",
        ] {
            assert!(Hours::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn looks_go_by_the_app_the_time_and_the_load() {
        let key = |when: &str| {
            profile(&format!(
                "[[profiles.keys]]\nkey = 0\n[[profiles.keys.looks]]\nwhen = {when}\ncolor = \"#ff0000\""
            ))
            .map(|p| p.key(0).unwrap().looks[0].when.clone())
        };
        let app = AppRule::parse("chrome: YouTube").unwrap();
        assert_eq!(
            key(r#"{ app = "Chrome.exe: YouTube" }"#),
            Ok(When::App(app))
        );
        let hours = Hours::parse("22:00-07:00").unwrap();
        assert_eq!(key(r#"{ time = "22:00-07:00" }"#), Ok(When::Time(hours)));
        assert_eq!(key("{ cpu_over = 80 }"), Ok(When::CpuOver(80)));
        assert_eq!(key("{ battery_under = 20 }"), Ok(When::BatteryUnder(20)));
        assert_eq!(key("\"pinned\""), Ok(When::Pinned));
        for bad in [
            "{ cpu_over = 100 }",
            "{ battery_under = 0 }",
            "{ battery_under = 101 }",
            "{ time = \"noon\" }",
            "{ app = \"\" }",
            "{ cpu_over = 80, ram_over = 80 }",
        ] {
            assert!(key(bad).is_err(), "{bad}");
        }
        // A status light goes by the same.
        let light = "[[status_lights]]\nwhen = { ram_over = 100 }\ncolor = \"#ff0000\"";
        assert!(Config::parse(&format!("[[profiles]]\nname = \"A\"\n{light}")).is_err());
    }

    #[test]
    fn apps_can_go_together() {
        let both = Apps::Many(vec!["spotify".into(), "vlc".into()]);
        assert_eq!(
            action(r#"{ app_volume = { app = ["spotify", "vlc"], step = "mute" } }"#),
            Ok(Action::AppVolume(AppVolume::AppDo {
                app: both.clone(),
                step: MicDo::Mute
            }))
        );
        let p = profile("faders.1.sets = { app_volume = [\"spotify\", \"vlc\"] }").unwrap();
        let sets = p.faders.values().next().unwrap().sets.clone();
        assert_eq!(sets, Some(FaderSets::AppVolume(both)));
        assert!(action("{ app_volume = { app = [], step = 2 } }").is_err());
        assert!(profile("faders.1.sets = { app_volume = [\"\"] }").is_err());
    }

    #[test]
    fn monitor_inputs_have_names() {
        let inputs = |a: &str| match action(a) {
            Ok(Action::MonitorInput(m)) => Ok((m.monitor, m.input.all().to_vec())),
            Ok(_) => panic!("{a}"),
            Err(e) => Err(e),
        };
        assert_eq!(
            inputs(r#"{ monitor_input = { input = "HDMI1" } }"#),
            Ok((1, vec![InputPort(17)]))
        );
        assert_eq!(
            inputs(r#"{ monitor_input = { monitor = 2, input = ["dp1", "usbc", 144] } }"#),
            Ok((2, vec![InputPort(15), InputPort(27), InputPort(144)]))
        );
        assert_eq!(InputPort(16).to_string(), "dp2");
        assert_eq!(InputPort(144).to_string(), "input 144");
        for bad in [
            r#"{ monitor_input = { monitor = 0, input = "dp1" } }"#,
            r#"{ monitor_input = { input = "scart" } }"#,
            r#"{ monitor_input = { input = [] } }"#,
            r#"{ monitor_input = { input = 256 } }"#,
        ] {
            assert!(inputs(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn keys_are_held_by_a_press_only() {
        assert!(action(r#"{ hold_keys = "ctrl+shift+m" }"#).is_ok());
        assert!(action(r#"{ hold_keys = "nokey" }"#).is_err());
        // In a macro they're held for its next steps instead.
        assert!(
            !action(r#"{ macro = [{ hold_keys = "f13" }] }"#)
                .unwrap()
                .holds()
        );
        // Which app is in front may decide.
        assert!(action(r#"{ by_app = { discord = { hold_keys = "f13" } } }"#).is_ok());
    }

    #[test]
    fn a_key_can_ask_first() {
        let p = profile(
            "[[profiles.keys]]\nkey = 3\nconfirm = true\naction = { stopwatch = \"reset\" }",
        )
        .unwrap();
        let k = p.key(3).unwrap();
        assert_eq!(k.ask, Some(Action::Confirm(3)));
        assert_eq!(k.press(), Some(&Action::Stopwatch(StopwatchDo::Reset)));
        // With nothing to do there's nothing to ask.
        let p = profile("[[profiles.keys]]\nkey = 3\nconfirm = true").unwrap();
        assert_eq!(p.key(3).unwrap().ask, None);
    }

    #[test]
    fn example_config_parses() {
        let cfg = Config::parse(include_str!("../../../examples/config.toml")).unwrap();
        assert_eq!(cfg.start_profile(), 0);
        assert_eq!(cfg.orientation, Orientation::Horizontal);
        let names: Vec<_> = cfg.profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Home", "Media", "Gaming", "Base"]);
        // Something on every key.
        for p in &cfg.profiles[..3] {
            for key in 0..15 {
                assert!(p.key(key).is_some(), "{} key {key}", p.name);
            }
        }
        // Its Base is the one Settings adds with a gallery profile, in the starters' style.
        let ours = include_str!("settings/base.toml").replace("\r\n", "\n");
        let ours = ours.split_once("[[profiles]]").unwrap().1.trim();
        let example = include_str!("../../../examples/config.toml").replace("\r\n", "\n");
        let base = example
            .rsplit_once("[[profiles]]\nname = \"Base\"")
            .unwrap()
            .1;
        let base = base.replacen("style = \"gradient\"\n", "", 1);
        let ours = ours.strip_prefix("name = \"Base\"").unwrap();
        assert!(base.starts_with(ours), "Base differs");
    }

    #[test]
    fn closing_sounds_and_lighting() {
        let action = |a: &str| {
            let text =
                format!("[[profiles]]\nname = \"a\"\n[[profiles.keys]]\nkey = 0\naction = {a}\n");
            Config::parse(&text).map(|mut c| c.profiles.remove(0).keys.remove(0).action.unwrap())
        };
        let close = |a: &str| match action(a).unwrap() {
            Action::Close(c) => (c.app().map(str::to_owned), c.force()),
            other => panic!("{other:?}"),
        };
        assert_eq!(close(r#"{ close = "app_in_front" }"#), (None, false));
        assert_eq!(
            close(r#"{ close = "Visual Studio Code" }"#),
            (Some("Visual Studio Code".into()), false)
        );
        assert_eq!(
            close(r#"{ close = { app = "spotify", force = true } }"#),
            (Some("spotify".into()), true)
        );
        assert!(action(r#"{ close = "" }"#).is_err());
        assert!(action(r#"{ close = 'C:\x\y.exe' }"#).is_err());

        assert_eq!(
            action(r#"{ sound = "stop" }"#).unwrap(),
            Action::Sound(Sound::Do(SoundDo::Stop))
        );
        assert_eq!(
            action(r#"{ sound = "a.mp3" }"#).unwrap(),
            Action::Sound(Sound::File("a.mp3".into()))
        );
        assert_eq!(
            action(r#"{ sound = { folder = "x", volume = 40, again = "overlap" } }"#).unwrap(),
            Action::Sound(Sound::Play(PlaySound {
                file: None,
                folder: Some("x".into()),
                volume: 40,
                again: Again::Overlap,
                ..PlaySound::of(Path::new(""))
            }))
        );
        assert!(action(r#"{ sound = { volume = 40 } }"#).is_err());
        assert!(action(r#"{ sound = { file = "a.mp3", folder = "x" } }"#).is_err());
        assert!(action(r#"{ sound = { file = "a.mp3", volume = 101 } }"#).is_err());

        assert_eq!(
            action(r#"{ lighting = "profile" }"#).unwrap(),
            Action::Lighting(SetLighting::Do(LightingDo::Profile))
        );
        assert!(action(r##"{ lighting = { color = "#FF0000", lights = "knobs" } }"##).is_ok());
        assert!(action(r#"{ lighting = { lights = "knobs" } }"#).is_err());
        assert!(action(r#"{ lighting = { brightness = 101 } }"#).is_err());
    }

    #[test]
    fn a_lighting_key_goes_over_the_profile_and_back() {
        let red = LightSet {
            effect: None,
            color: Some(Color([255, 0, 0])),
            brightness: None,
            lights: Lights::Knobs,
        };
        let mut over = LightingOver::default();
        over.press(&SetLighting::Set(red), true);
        assert_eq!(over.get(LedModule::Base), None);
        let knobs = over.get(LedModule::Knobs).unwrap();
        assert_eq!(knobs.effect, Some(LedEffect::Static));
        // Something else for every module takes over from it.
        let wave = LightSet {
            effect: Some(LedEffect::Wave),
            color: None,
            brightness: Some(50),
            lights: Lights::All,
        };
        over.press(&SetLighting::Set(wave), true);
        for m in LedModule::ALL {
            assert_eq!(over.get(m).unwrap().effect, Some(LedEffect::Wave));
        }
        // With the knobs red and the rest waving, the wave key isn't "on": it takes the knobs
        // back rather than turning off.
        over.press(&SetLighting::Set(red), true);
        over.press(&SetLighting::Set(wave), true);
        assert_eq!(
            over.get(LedModule::Knobs).unwrap().effect,
            Some(LedEffect::Wave)
        );
        over.press(&SetLighting::Set(wave), true);
        assert_eq!(over, LightingOver::default());
        // By itself it only ever goes on.
        over.press(&SetLighting::Set(red), false);
        let once = over;
        over.press(&SetLighting::Set(red), false);
        assert_eq!(over, once);
        over = LightingOver::default();
        over.press(&SetLighting::Set(red), true);
        over.press(&SetLighting::Do(LightingDo::Profile), true);
        assert_eq!(over, LightingOver::default());
    }

    #[test]
    fn theme() {
        let one = "[[profiles]]\nname = \"a\"\n";
        assert_eq!(Config::parse(one).unwrap().theme, Theme::System);
        let cfg = Config::parse(&format!("theme = \"light\"\n{one}")).unwrap();
        assert_eq!(cfg.theme, Theme::Light);
        assert!(Config::parse(&format!("theme = \"pink\"\n{one}")).is_err());
        // The window finds it even in a file that doesn't read as a config.
        assert_eq!(
            Theme::in_text("theme = \"dark\"\nprofiles = 3\n"),
            Theme::Dark
        );
        assert_eq!(Theme::in_text("theme = \"pink\""), Theme::System);
        assert_eq!(Theme::in_text("not toml ["), Theme::System);
    }

    #[test]
    fn orientation() {
        let one = "[[profiles]]\nname = \"a\"\n";
        let cfg = Config::parse(&format!("orientation = \"vertical\"\n{one}")).unwrap();
        assert_eq!(cfg.orientation, Orientation::Vertical);
        assert!(Config::parse(&format!("orientation = \"sideways\"\n{one}")).is_err());
    }

    #[test]
    fn microphone_and_devices() {
        let cfg = Config::parse(
            r#"
            [[profiles]]
            name = "a"
            [[profiles.keys]]
            key = 0
            action = { mic = "mute" }
            show = "mic"
            [[profiles.keys]]
            key = 1
            action = { output = "next" }
            [profiles.dial]
            turn = { mic = 2 }
            "#,
        )
        .unwrap();
        let p = &cfg.profiles[0];
        let k0 = p.key(0).unwrap();
        assert_eq!(k0.show, Some(Live::Mic));
        assert_eq!(k0.action, Some(Action::Mic(Mic::Do(MicDo::Mute))));
        assert_eq!(
            p.key(1).unwrap().action,
            Some(Action::Output("next".into()))
        );
        assert_eq!(
            p.dial.turn.as_ref().unwrap().action(false),
            Action::Mic(Mic::Step(-2))
        );
        let blank = "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=0\naction={ input = ' ' }";
        assert!(Config::parse(blank).is_err());
    }

    #[test]
    fn screensavers_read_and_check() {
        let with = |s: &str| Config::parse(&format!("{s}\n[[profiles]]\nname='a'"));
        let s = with("[screensaver]").unwrap().screensaver.unwrap();
        assert_eq!((s.after, s.show, s.brightness), (10, SaverShow::Dim, None));
        let s = with("[screensaver]\nafter = 3\nshow = 'clock'\nbrightness = 40")
            .unwrap()
            .screensaver
            .unwrap();
        assert_eq!(
            (s.after, s.show, s.brightness),
            (3, SaverShow::Clock, Some(40))
        );
        assert_eq!(s.after(), std::time::Duration::from_secs(180));
        assert!(with("[screensaver]\nshow = 'picture'").is_err(), "no image");
        assert!(with("[screensaver]\nshow = 'picture'\nimage = 'x.gif'").is_ok());
        assert!(with("[screensaver]\nafter = 0").is_err());
        assert!(with("[screensaver]\nbrightness = 101").is_err());
        assert!(with("[screensaver]\nshow = 'sparkles'").is_err());
    }

    #[test]
    fn claude_code_keys() {
        let of = |keys: &str| {
            Config::parse(&format!(
                "[claude]\nenabled = true\nanswer = true\n[[profiles]]\nname = \"a\"\n{keys}"
            ))
        };
        let cfg = of(
            "[[profiles.keys]]\nkey = 0\nshow = \"claude\"\nsession = 2\n\
             action = { claude = \"open\" }\n\
             [[profiles.keys]]\nkey = 1\nsession = \"MisterHUB\"\nconfirm = true\n\
             action = { claude = \"allow\" }",
        )
        .unwrap();
        assert_eq!(cfg.api_port(), Some(Api::DEFAULT_PORT));
        assert!(cfg.answers_claude());
        let p = &cfg.profiles[0];
        assert_eq!(p.key(0).unwrap().session, Some(Which::Number(2)));
        // It asks by itself, so once is enough.
        assert_eq!(p.key(1).unwrap().ask, None);
        assert!(!of("").unwrap().answers_claude());
        assert_eq!(
            Config::parse("[[profiles]]\nname = \"a\"")
                .unwrap()
                .api_port(),
            None
        );
        // Allowing is for a key's own press: nowhere it could happen unseen.
        for bad in [
            "[[profiles.keys]]\nkey = 0\nhold = { claude = \"allow\" }",
            "[[profiles.keys]]\nkey = 0\naction = { macro = [{ claude = \"allow\" }] }",
            "[[profiles.keys]]\nkey = 0\naction = { by_app = { \"*\" = { claude = \"allow\" } } }",
            "[[profiles.keys]]\nkey = 0\naction = { claude = \"allow\" }\ntoggle = {}",
            "[profiles.dial]\npress = { claude = \"allow\" }",
            "[[profiles.keys]]\nkey = 0\nsession = 0",
            "[[profiles.keys]]\nkey = 0\nsession = \" \"",
        ] {
            assert!(of(bad).is_err(), "{bad}");
        }
        assert!(of("[profiles.dial]\npress = { claude = \"deny\" }").is_ok());
        let allow = Action::Claude(ClaudeDo::Allow);
        assert!(cfg.check(&allow).is_err());
    }

    #[test]
    fn key_looks_lay_over_each_other() {
        let cfg = Config::parse(
            r##"
            [[profiles]]
            name = "a"
            [[profiles.keys]]
            key = 2
            label = "Mic"
            icon = "mic"
            label_position = "top"
            label_size = 14
            image_fit = "fit"
            action = { keys = "ctrl+shift+m" }
            [profiles.keys.toggle]
            color = "#333333"
            [[profiles.keys.looks]]
            when = "mic_muted"
            icon = "tabler-filled:microphone-off"
            color = "#C62828"
            [[profiles.keys.looks]]
            when = "mic_in_use"
            label = "Live"
            "##,
        )
        .unwrap();
        let k = cfg.profiles[0].key(2).unwrap();
        assert_eq!(k.label_position, Some(LabelPosition::Top));
        assert_eq!(k.image_fit, ImageFit::Fit);
        let plain = k.look_now(false, None);
        assert_eq!(plain.label, Some("Mic"));
        assert_eq!(plain.icon.map(ToString::to_string).as_deref(), Some("mic"));
        // Toggled and muted: the look's colour wins over the second state's; the label stays.
        let muted = k.look_now(true, k.look_holding(|w| *w == When::MicMuted));
        assert_eq!(muted.color, Some(Color([0xC6, 0x28, 0x28])));
        assert_eq!(muted.label, Some("Mic"));
        assert_eq!(
            muted.icon.map(ToString::to_string).as_deref(),
            Some("tabler-filled:microphone-off")
        );
        // The first look that holds wins.
        assert_eq!(k.look_holding(|_| true), Some(0));
        assert_eq!(k.look_holding(|w| *w == When::MicInUse), Some(1));
        assert_eq!(k.look_holding(|_| false), None);
        let bad = |extra: &str| {
            Config::parse(&format!(
                "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=0\n{extra}"
            ))
            .is_err()
        };
        assert!(bad("icon = 'no-such-icon'"));
        assert!(bad("label_size = 80"));
        assert!(bad("[[profiles.keys.looks]]\nwhen = 'always'\nlabel = 'x'"));
    }

    #[test]
    fn call_profiles_stay_and_send_keys_to_their_app() {
        let cfg = Config::parse(
            r#"
            [[profiles]]
            name = "Desk"

            [[profiles]]
            name = "Teams"
            apps = ["ms-teams", "teams"]
            stay_in_calls = true

            [[profiles.keys]]
            key = 0
            action = { app_keys = { app = "ms-teams", keys = "ctrl+shift+m" } }
            "#,
        )
        .unwrap();
        // Windows knows a Store app by its package.
        #[cfg(windows)]
        assert_eq!(
            cfg.profile_for_call(&["msteams_8wekyb3d8bbwe".into()]),
            Some(1)
        );
        assert_eq!(cfg.profile_for_call(&["zoom".into()]), None);
        let Some(Action::AppKeys(k)) = &cfg.profiles[1].key(0).unwrap().action else {
            panic!("not app_keys");
        };
        assert_eq!(
            (k.app.as_str(), k.keys.as_str()),
            ("ms-teams", "ctrl+shift+m")
        );
        let bad = Config::parse(
            "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=0\naction={ app_keys = { app = 'zoom', keys = 'alt+nope' } }",
        );
        assert!(bad.is_err());
    }

    #[test]
    fn toggles_and_game_keys() {
        let cfg = Config::parse(
            r##"
            [[profiles]]
            name = "a"
            [[profiles.keys]]
            key = 3
            label = "Live"
            action = { keys = "ctrl+f9" }
            [profiles.keys.toggle]
            label = "Off air"
            color = "#C62828"
            action = { keys = "ctrl+f10" }
            [[profiles.keys]]
            key = 4
            action = { game_keys = "shift+f5" }
            hold = { seek = 10 }
            "##,
        )
        .unwrap();
        let p = &cfg.profiles[0];
        let t = p.key(3).unwrap().toggle.as_ref().unwrap();
        assert_eq!(t.label.as_deref(), Some("Off air"));
        assert_eq!(t.flip, Some(Action::Toggle(3)));
        assert_eq!(p.key(4).unwrap().hold, Some(Action::Seek(10)));
        let bad =
            "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=0\naction={ game_keys = 'ctrl+nope' }";
        assert!(Config::parse(bad).is_err());
        // A toggle can't be written as an action of its own.
        assert!(
            Config::parse(
                "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=0\naction={ toggle = 0 }"
            )
            .is_err()
        );
    }

    #[test]
    fn streamlabs_twitch_and_discord() {
        let cfg = |action: &str| {
            Config::parse(&format!(
                "[streamlabs]\n[twitch]\nclient_id = \"abc\"\n[discord]\n[[profiles]]\nname = \"a\"\nkeys = [{{ key = 0, action = {{ {action} }}, looks = [{{ when = \"discord_muted\", color = \"#C62828\" }}] }}]"
            ))
        };
        let action = |a: &str| cfg(a).unwrap().profiles[0].keys[0].action.clone().unwrap();
        assert_eq!(
            action("streamlabs = { scene = 'Desk', source = 'Webcam' }"),
            Action::Streamlabs(SlDo::Source(ObsSource {
                source: "Webcam".into(),
                scene: Some("Desk".into()),
                show: None,
            }))
        );
        assert_eq!(
            action("streamlabs = { scene = 'Desk' }"),
            Action::Streamlabs(SlDo::Scene {
                scene: "Desk".into()
            })
        );
        assert_eq!(
            action("twitch = 'followers_only'"),
            Action::Twitch(TwitchDo::Verb(TwitchVerb::FollowersOnly))
        );
        assert_eq!(
            action("twitch = { ad = 90 }"),
            Action::Twitch(TwitchDo::Ad { ad: 90 })
        );
        assert_eq!(
            action("discord = { join = '42', name = 'Lounge' }"),
            Action::Discord(DiscordDo::Join(DiscordJoin {
                join: "42".into(),
                name: Some("Lounge".into()),
            }))
        );
        for bad in [
            "streamlabs = 'virtualcam'",
            "streamlabs = { mute = ' ' }",
            "twitch = { ad = 45 }",
            "twitch = { say = '' }",
            "discord = { join = 'Lounge' }",
            "discord = { join = '' }",
        ] {
            assert!(cfg(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn obs_sources_filters_and_transitions() {
        let key = |action: &str| {
            Config::parse(&format!(
                "[[profiles]]\nname = \"a\"\nkeys = [{{ key = 0, dot = false, action = {{ obs = {action} }} }}]"
            ))
        };
        for good in [
            r#""replay_buffer""#,
            r#""studio_mode""#,
            r#""transition""#,
            r#"{ source = "Webcam" }"#,
            r#"{ source = "Webcam", scene = "Desk", show = true }"#,
            r#"{ filter = "Blur", source = "Webcam", on = false }"#,
            r#"{ preview = "Desk" }"#,
            r#"{ transition = "Fade", duration = 300 }"#,
        ] {
            assert!(key(good).is_ok(), "{good}: {:?}", key(good).err());
        }
        for bad in [
            r#"{ source = " " }"#,
            r#"{ source = "Webcam", scene = "" }"#,
            r#"{ source = "Webcam", shwo = true }"#,
            r#"{ filter = "Blur" }"#,
            r#"{ transition = "Fade", duration = 10 }"#,
        ] {
            assert!(key(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn obs_home_assistant_and_midi() {
        let cfg = Config::parse(
            r##"
            [obs]
            [home_assistant]
            url = "http://ha.local:8123"
            [[profiles]]
            name = "a"
            keys = [
              { key = 0, action = { obs = "record" } },
              { key = 1, action = { obs = { scene = "Gaming" } } },
              { key = 2, action = { home_assistant = { service = "light.turn_on", entity = "light.desk", data = { brightness_pct = 40, rgb_color = [255, 0, 0] } } } },
              { key = 3, action = { midi = { cc = 7, value = 100, channel = 2, device = "loop" } } },
              { key = 4, action = { midi = { note = 60 } }, looks = [{ when = "obs_recording", color = "#C62828" }] },
            ]
            "##,
        )
        .unwrap();
        assert_eq!(
            cfg.obs.as_ref().unwrap().address,
            crate::obs::DEFAULT_ADDRESS
        );
        let p = &cfg.profiles[0];
        assert_eq!(
            p.key(0).unwrap().action,
            Some(Action::Obs(ObsDo::Verb(ObsVerb::Record)))
        );
        assert_eq!(
            p.key(1).unwrap().action,
            Some(Action::Obs(ObsDo::Scene {
                scene: "Gaming".into()
            }))
        );
        let Some(Action::HomeAssistant(c)) = &p.key(2).unwrap().action else {
            panic!()
        };
        assert_eq!(c.data["rgb_color"], HaValue::Ints(vec![255, 0, 0]));
        let Some(Action::Midi(m)) = &p.key(4).unwrap().action else {
            panic!()
        };
        assert_eq!((m.note, m.channel, m.velocity), (Some(60), 1, 100));
        for bad in [
            "obs = 'dance'",
            "obs = { scene = ' ' }",
            "home_assistant = { service = 'toggle' }",
            "home_assistant = { service = 'light.toggle', entity = 'desk' }",
            "midi = { note = 60, cc = 1, value = 2 }",
            "midi = { cc = 1 }",
            "midi = { note = 128 }",
            "midi = { note = 60, channel = 17 }",
            "midi = {}",
        ] {
            let text =
                format!("[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=0\naction={{ {bad} }}");
            assert!(Config::parse(&text).is_err(), "{bad}");
        }
    }

    #[test]
    fn timer_weather_and_zones() {
        let cfg = Config::parse(
            r#"
            [weather]
            place = "Berlin"
            units = "fahrenheit"
            [[profiles]]
            name = "a"
            [[profiles.keys]]
            key = 0
            show = "clock"
            zone = "Tokyo Standard Time"
            label = "Tokyo"
            [[profiles.keys]]
            key = 1
            show = "timer"
            action = { timer = 25 }
            hold = { timer = "stop" }
            [profiles.dial]
            screen = "weather"
            "#,
        )
        .unwrap();
        let p = &cfg.profiles[0];
        assert_eq!(
            p.key(0).unwrap().zone.as_deref(),
            Some("Tokyo Standard Time")
        );
        assert_eq!(
            p.key(1).unwrap().action,
            Some(Action::Timer(Timer::Minutes(25)))
        );
        assert_eq!(
            p.key(1).unwrap().hold,
            Some(Action::Timer(Timer::Do(TimerDo::Stop)))
        );
        assert_eq!(p.dial.screen, Some(Screen::Live(Live::Weather)));
        assert_eq!(cfg.weather.as_ref().unwrap().units, Units::Fahrenheit);
        let long = "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=0\naction={ timer = 0 }";
        assert!(Config::parse(long).is_err());
    }

    #[test]
    fn status_lights() {
        let cfg = Config::parse(
            r##"
            [[status_lights]]
            when = "mic_muted"
            lights = "knobs"
            color = "#FF0000"
            effect = "breathing"
            [[status_lights]]
            when = "always"
            lights = "base"
            brightness = "volume"
            [[profiles]]
            name = "a"
            "##,
        )
        .unwrap();
        let s = &cfg.status_lights;
        assert_eq!(s[0].when, When::MicMuted);
        assert!(s[0].lights.covers(LedModule::Knobs) && !s[0].lights.covers(LedModule::Base));
        assert_eq!(s[1].brightness, Some(Level::Follow(Follow::Volume)));
        assert!(Lights::All.covers(LedModule::Sliders));
        let empty = "[[status_lights]]\nwhen='muted'\n[[profiles]]\nname='a'";
        assert!(Config::parse(empty).is_err());
        let bright = "[[status_lights]]\nwhen='muted'\nbrightness=150\n[[profiles]]\nname='a'";
        assert!(Config::parse(bright).is_err());
    }

    #[test]
    fn brightness() {
        let cfg = Config::parse(
            r#"
            [[profiles]]
            name = "a"
            [[profiles.keys]]
            key = 0
            action = { brightness = { monitor = 2, step = 10 } }
            [[profiles.keys]]
            key = 1
            action = { hub_brightness = -20 }
            [profiles.dial]
            turn = { brightness = 5 }
            "#,
        )
        .unwrap();
        let p = &cfg.profiles[0];
        assert_eq!(
            p.key(0).unwrap().action,
            Some(Action::Brightness(Brightness::One {
                monitor: 2,
                step: 10
            }))
        );
        assert_eq!(p.key(1).unwrap().action, Some(Action::HubBrightness(-20)));
        assert_eq!(
            p.dial.turn.as_ref().unwrap().action(false),
            Action::Brightness(Brightness::All(-5))
        );
        let zero = "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=0\naction={ brightness = { monitor = 0, step = 5 } }";
        assert!(Config::parse(zero).is_err());
    }

    #[test]
    fn live_views_and_app_volume() {
        let cfg = Config::parse(
            r#"
            [[profiles]]
            name = "a"
            [[profiles.keys]]
            key = 0
            show = "CPU"
            [[profiles.keys]]
            key = 1
            show = "now_playing"
            action = { app_volume = 5 }
            [profiles.dial]
            screen = "clock"
            turn = { app_volume = { app = "Spotify.exe", step = 2 } }
            "#,
        )
        .unwrap();
        let p = &cfg.profiles[0];
        assert_eq!(p.key(0).unwrap().show, Some(Live::Cpu));
        assert_eq!(p.key(1).unwrap().show, Some(Live::NowPlaying));
        assert_eq!(p.dial.screen, Some(Screen::Live(Live::Clock)));
        assert_eq!(
            p.dial.turn.as_ref().unwrap().action(false),
            Action::AppVolume(AppVolume::App {
                app: Apps::One("Spotify.exe".into()),
                step: -2
            })
        );
        assert_eq!(
            Turn::Same(Action::AppVolume(AppVolume::Front(3))).action(false),
            Action::AppVolume(AppVolume::Front(-3))
        );
        // A press that mutes the app the turn sets: the one in front, or a named one.
        let muting = Config::parse(
            r#"
            [[profiles]]
            name = "a"
            [profiles.dial]
            turn = { app_volume = 2 }
            press = { app_volume = "mute" }
            [profiles.knobs.left]
            turn = { app_volume = { app = "spotify", step = 2 } }
            press = { app_volume = { app = "spotify", step = "mute" } }
            "#,
        )
        .unwrap();
        let m = &muting.profiles[0];
        assert_eq!(
            m.dial.press,
            Some(Action::AppVolume(AppVolume::FrontDo(MicDo::Mute)))
        );
        assert_eq!(
            m.knobs[&KnobPos::Left].press,
            Some(Action::AppVolume(AppVolume::AppDo {
                app: Apps::One("spotify".into()),
                step: MicDo::Mute
            }))
        );
        let bad_app = "[[profiles]]\nname='a'\n[profiles.dial]\npress={ app_volume = { app = 'C:/x/spotify.exe', step = 'mute' } }";
        assert!(Config::parse(bad_app).is_err());
        let bad = "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=0\nshow='rainfall'";
        let e = format!("{:#}", Config::parse(bad).unwrap_err());
        assert!(e.contains("now_playing"), "{e}");
        let path = "[[profiles]]\nname='a'\n[profiles.dial]\nscreen='pics/dial.png'";
        let cfg = Config::parse(path).unwrap();
        assert_eq!(
            cfg.profiles[0].dial.screen,
            Some(Screen::Image("pics/dial.png".into()))
        );
    }

    #[test]
    fn hold_double_and_macros() {
        let cfg = Config::parse(
            r#"
            [timing]
            hold_ms = 700
            [[profiles]]
            name = "a"
            [[profiles.keys]]
            key = 0
            action = { media = "play_pause" }
            hold = { media = "next" }
            double = { macro = [{ keys = "ctrl+c" }, { wait = 150 }, { text = "done" }] }
            [profiles.dial]
            hold = { profile = "a" }
            [profiles.knobs.left]
            double = { media = "mute" }
            "#,
        )
        .unwrap();
        let k = cfg.profiles[0].key(0).unwrap();
        assert_eq!(k.hold, Some(Action::Media(Media::Next)));
        assert_eq!(
            k.double,
            Some(Action::Macro(vec![
                Action::Keys("ctrl+c".into()),
                Action::Wait(150),
                Action::Text("done".into())
            ]))
        );
        // A step can hold keys down for the ones after it.
        let held = "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=1\n\
                    action={macro=[{hold_keys='ctrl'},{game_keys='w'},{let_go='all'}]}";
        assert_eq!(
            Config::parse(held).unwrap().profiles[0]
                .key(1)
                .unwrap()
                .action,
            Some(Action::Macro(vec![
                Action::HoldKeys("ctrl".into()),
                Action::GameKeys("w".into()),
                Action::LetGo(LetGo::All),
            ]))
        );
        assert_eq!(cfg.timing.hold().as_millis(), 700);
        assert_eq!(cfg.timing.double().as_millis(), 300);

        let p = "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=1\n";
        for (bad, why) in [
            ("action={wait=100}", "only works inside a macro"),
            ("action={let_go='all'}", "only works inside a macro"),
            ("action={macro=[{hold_keys='ctrl+nope'}]}", "nope"),
            ("action={macro=[]}", "no steps"),
            ("action={macro=[{macro=[{text='x'}]}]}", "another macro"),
            ("hold={macro=[{wait=20000}]}", "over 10000"),
            ("double={macro=[{keys='ctrl+nope'}]}", "nope"),
            ("hold={macro=[{profile='zz'}]}", "unknown profile"),
        ] {
            let e = format!("{:#}", Config::parse(&format!("{p}{bad}")).unwrap_err());
            assert!(e.contains(why), "{bad}: {e}");
        }
        let e = format!(
            "{:#}",
            Config::parse(&format!("[timing]\ndouble_ms=5\n{p}")).unwrap_err()
        );
        assert!(e.contains("double_ms"), "{e}");
    }

    #[test]
    fn profiles_follow_apps() {
        let cfg = Config::parse(
            r#"
            [[profiles]]
            name = "home"
            [[profiles]]
            name = "browser"
            apps = ["Chrome.exe", "msedge"]
            [[profiles]]
            name = "video"
            apps = ["chrome: YouTube"]
            "#,
        )
        .unwrap();
        let at = |exe, title| {
            cfg.profile_for_app(exe, title)
                .map(|i| cfg.profiles[i].name.as_str())
        };
        assert_eq!(at("chrome.exe", "Inbox - Mail"), Some("browser"));
        assert_eq!(
            at("CHROME.EXE", "Cats - YouTube - Google Chrome"),
            Some("video")
        );
        assert_eq!(at("msedge.exe", "YouTube"), Some("browser"));
        assert_eq!(at("notepad.exe", "YouTube notes"), None);
        assert_eq!(at("", "anything"), None);
        assert!(AppRule::parse(" : x").is_err());
        assert!(AppRule::parse(r"C:\apps\x.exe").is_err());
        assert_eq!(AppRule::parse("OBS64.exe").unwrap().to_string(), "obs64");
        let twice =
            "[[profiles]]\nname='a'\napps=['obs64']\n[[profiles]]\nname='b'\napps=['OBS64.EXE']";
        let e = format!("{:#}", Config::parse(twice).unwrap_err());
        assert!(e.contains("both profile"), "{e}");
    }

    #[test]
    fn turn_direction() {
        let t = Turn::Same(Action::Volume(2));
        assert_eq!(t.action(true), Action::Volume(2));
        assert_eq!(t.action(false), Action::Volume(-2));
        let t = Turn::Same(Action::Media(Media::Next));
        assert_eq!(t.action(false), Action::Media(Media::Next));
        let cfg = Config::parse(
            r#"
            [[profiles]]
            name = "a"
            [profiles.knobs.middle]
            turn = { clockwise = { keys = "ctrl+tab" }, anticlockwise = { keys = "ctrl+shift+tab" } }
            "#,
        )
        .unwrap();
        let knob = &cfg.profiles[0].knobs[&KnobPos::Middle];
        assert_eq!(
            knob.turn.as_ref().unwrap().action(false),
            Action::Keys("ctrl+shift+tab".into())
        );
    }

    #[test]
    fn faders_set_levels() {
        let cfg = Config::parse(
            r##"
            [[profiles]]
            name = "a"
            [profiles.faders.1]
            label = "All"
            sets = "volume"
            color = "#00FF00"
            [profiles.faders.2]
            sets = { app_volume = "spotify" }
            [profiles.faders.3]
            sets = { midi = { cc = 7, device = "loopMIDI" } }
            [profiles.faders.4]
            sets = { monitor = 2 }
            [profiles.faders.5]
            sets = { light = "light.desk" }
            "##,
        )
        .unwrap();
        let f = &cfg.profiles[0].faders;
        assert_eq!(f.len(), 5);
        let first = FaderNo::from_index(0).unwrap();
        assert_eq!(first.index(), 0);
        assert_eq!(f[&first].sets, Some(FaderSets::Volume));
        assert_eq!(f[&first].color.map(|c| c.0), Some([0, 255, 0]));
        assert_eq!(
            f[&FaderNo::from_index(1).unwrap()].sets,
            Some(FaderSets::AppVolume(Apps::One("spotify".into())))
        );
        assert_eq!(
            f[&FaderNo::from_index(2).unwrap()].sets,
            Some(FaderSets::Midi(FaderMidi {
                device: Some("loopMIDI".into()),
                channel: 1,
                cc: 7
            }))
        );
        assert_eq!(FaderNo::from_index(5), None);
        for (bad, why) in [
            ("[profiles.faders.6]\nsets = 'volume'", "1 to 5"),
            ("[profiles.faders.0]\nsets = 'volume'", "1 to 5"),
            (
                "[profiles.faders.1]\nsets = { monitor = 0 }",
                "counted from 1",
            ),
            (
                "[profiles.faders.1]\nsets = { midi = { cc = 200 } }",
                "0 to 127",
            ),
            (
                "[profiles.faders.1]\nsets = { light = 'desk' }",
                "domain.name",
            ),
            ("[profiles.faders.1]\nsets = 'loud'", "unknown variant"),
        ] {
            let err = Config::parse(&format!("[[profiles]]\nname='a'\n{bad}"))
                .map(|_| ())
                .unwrap_err();
            assert!(format!("{err:#}").contains(why), "{bad}: {err:#}");
        }
    }

    #[test]
    fn rejects_mistakes() {
        for (bad, why) in [
            (
                "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=15",
                "out of range",
            ),
            (
                "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=1\naction={profile='b'}",
                "unknown profile",
            ),
            (
                "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=1\naction={keys='ctrl+nope'}",
                "nope",
            ),
            (
                "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=1\ncolor='red'",
                "#RRGGBB",
            ),
            ("profile='x'\n[[profiles]]\nname='a'", "does not exist"),
        ] {
            let err = format!("{:#}", Config::parse(bad).unwrap_err());
            assert!(err.contains(why), "{bad:?} gave {err:?}");
        }
    }

    #[test]
    fn knob_positions_match_hardware() {
        assert_eq!(KnobPos::from_index(0), Some(KnobPos::Left));
        assert_eq!(KnobPos::from_index(2), Some(KnobPos::Middle));
        assert_eq!(KnobPos::from_index(1), Some(KnobPos::Right));
        for i in 0..3 {
            assert_eq!(KnobPos::from_index(i).unwrap().index(), i);
        }
    }

    #[test]
    fn lighting_layers() {
        let cfg = Config::parse(
            r##"
            [lighting]
            effect = "static"
            color = "#112233"
            brightness = 80
            [lighting.base]
            effect = "off"

            [[profiles]]
            name = "a"

            [[profiles]]
            name = "b"
            [profiles.lighting]
            color = "#445566"
            [profiles.lighting.knobs]
            effect = "breathing"
            "##,
        )
        .unwrap();
        let (a, b) = (&cfg.profiles[0], &cfg.profiles[1]);
        let l = cfg.light(a, LedModule::Knobs);
        assert_eq!(l.effect, Some(LedEffect::Static));
        assert_eq!(l.color, Some(Color([0x11, 0x22, 0x33])));
        assert_eq!(l.brightness, Some(80));
        assert_eq!(cfg.light(a, LedModule::Base).effect, Some(LedEffect::Off));
        let l = cfg.light(b, LedModule::Knobs);
        assert_eq!(l.effect, Some(LedEffect::Breathing));
        assert_eq!(l.color, Some(Color([0x44, 0x55, 0x66])));
        assert_eq!(l.brightness, Some(80));
        assert_eq!(
            cfg.light(b, LedModule::Sliders).effect,
            Some(LedEffect::Static)
        );
        assert_eq!(LedEffect::Rainbow.mode(), 9);

        let bare = Config::parse("[[profiles]]\nname='a'").unwrap();
        assert!(bare.light(&bare.profiles[0], LedModule::Knobs).is_empty());
        let err = Config::parse("[lighting]\nbrightness=101\n[[profiles]]\nname='a'").unwrap_err();
        assert!(format!("{err:#}").contains("over 100"));
    }

    #[test]
    fn a_colour_on_its_own_is_steady_whatever_every_profile_says() {
        let cfg = Config::parse(
            r##"
            [lighting]
            effect = "rainbow"
            brightness = 60
            [[profiles]]
            name = "purple"
            [profiles.lighting]
            color = "#8E24AA"
            [[profiles]]
            name = "plain"
            "##,
        )
        .unwrap();
        let l = cfg.light(&cfg.profiles[0], LedModule::Base);
        assert_eq!(l.effect, Some(LedEffect::Static));
        assert_eq!(l.brightness, Some(60));
        let l = cfg.light(&cfg.profiles[1], LedModule::Base);
        assert_eq!(l.effect, Some(LedEffect::Rainbow));
    }

    #[test]
    fn what_goes_by_itself_is_checked() {
        let parse = |a: &str| {
            Config::parse(&format!("[[automatic]]\n{a}\n[[profiles]]\nname = \"A\"")).map(|_| ())
        };
        parse("when = \"locked\"\nstarts = { lights = \"off\" }\nends = { lights = \"on\" }")
            .unwrap();
        parse("when = { time = \"22:00-07:00\" }\nstarts = { profile = \"A\" }").unwrap();
        for (bad, says) in [
            ("when = \"always\"", "never starts"),
            ("when = \"muted\"\nstarts = { profile = \"B\" }", "B"),
            (
                "when = \"muted\"\nstarts = { hold_keys = \"f13\" }",
                "let go",
            ),
            // Nobody has seen what was asked.
            (
                "when = \"claude_needs_you\"\nstarts = { claude = \"allow\" }",
                "own press",
            ),
            (
                "when = \"claude_needs_you\"\nstarts = { macro = [{ claude = \"allow\" }] }",
                "own press",
            ),
            (
                "when = \"claude_needs_you\"\nstarts = { by_app = { x = { claude = \"deny\" } } }",
                "by a person",
            ),
        ] {
            let e = format!("{:#}", parse(bad).unwrap_err());
            assert!(e.contains(says) && e.contains("automatic action 1"), "{e}");
        }
    }

    #[test]
    fn a_key_that_asks_first_never_repeats() {
        let repeats = |k: &str| {
            let text = format!("[[profiles]]\nname = \"A\"\n[[profiles.keys]]\nkey = 0\n{k}");
            Config::parse(&text).map(|c| c.profiles[0].key(0).unwrap().repeats().is_some())
        };
        let plain = "repeat = 100\naction = { volume = 2 }";
        assert!(repeats(plain).unwrap());
        for other in ["confirm = true", "hold = { volume = 1 }", "toggle = {}"] {
            assert!(!repeats(&format!("{plain}\n{other}")).unwrap(), "{other}");
        }
        assert!(!repeats("repeat = 100\naction = { claude = \"allow\" }").unwrap());
        assert!(repeats("repeat = 5\naction = { volume = 2 }").is_err());
    }

    #[test]
    fn a_key_shows_something_of_home_assistants() {
        let key = |k: &str| {
            Config::parse(&format!(
                "[[profiles]]\nname = \"A\"\n[[profiles.keys]]\nkey = 0\n{k}"
            ))
        };
        let c = key("show = \"home\"\nentity = \"sensor.hall\"\n\
             looks = [{ when = { home = { entity = \"light.desk\" } }, color = \"#FFAA00\" }, \
             { when = { home = { entity = \"climate.a\", is = \"heat\" } }, label = \"x\" }]")
        .unwrap();
        let k = c.profiles[0].key(0).unwrap();
        assert_eq!(
            (k.show, k.entity.as_deref()),
            (Some(Live::Home), Some("sensor.hall"))
        );
        assert!(matches!(&k.looks[1].when, When::Home(h) if h.is.as_deref() == Some("heat")));
        // The entity goes into an address.
        for bad in [
            "entity = \"../config\"",
            "looks = [{ when = { home = { entity = \"light.a?b\" } } }]",
        ] {
            assert!(format!("{:#}", key(bad).unwrap_err()).contains("Home Assistant entity"));
        }
    }

    #[test]
    fn going_back_a_profile_is_an_action() {
        let with = |a: &str| {
            Config::parse(&format!(
                "[[profiles]]\nname = \"a\"\nkeys = [{{ key = 0, action = {a} }}]\n"
            ))
        };
        let cfg = with("{ last_profile = true }").unwrap();
        let k = cfg.profiles[0].key(0).unwrap();
        assert_eq!(k.action, Some(Action::LastProfile(true)));
        assert!(cfg.rest_while_locked, "unless turned off");
        assert!(with("{ last_profile = false }").is_err());
    }

    #[test]
    fn the_tilt_warning_is_on_unless_turned_off() {
        let on = Config::parse("[[profiles]]\nname = \"a\"\n").unwrap();
        assert!(on.tilt_warning);
        let off = Config::parse("tilt_warning = false\n[[profiles]]\nname = \"a\"\n").unwrap();
        assert!(!off.tilt_warning);
    }

    #[test]
    fn the_update_check_is_on_unless_turned_off() {
        let on = Config::parse("[[profiles]]\nname = \"a\"\n").unwrap();
        assert!(on.update_check);
        let off = Config::parse("update_check = false\n[[profiles]]\nname = \"a\"\n").unwrap();
        assert!(!off.update_check);
    }

    #[test]
    fn the_lists_own_additions_read() {
        let cfg = Config::parse(
            r#"
            [library]
            hidden = ["app:Calculator", "Media/Stop"]

            [[library.actions]]
            name = "My play"
            label = "Play"
            action = { media = "play_pause" }

            [[library.programs]]
            name = "Thing"
            path = 'C:\Tools\thing.exe'

            [[profiles]]
            name = "a"
            "#,
        )
        .unwrap();
        assert_eq!(cfg.library.hidden.len(), 2);
        assert_eq!(cfg.library.actions[0].name, "My play");
        assert!(cfg.library.actions[0].what.contains_key("action"));
        assert_eq!(cfg.library.programs[0].name, "Thing");
        assert!(Config::parse("[library]\nwhat = 1\n[[profiles]]\nname = \"a\"\n").is_err());
    }

    #[test]
    fn the_lights_switch() {
        assert_eq!(LightSwitch::Dim.scale(100), 25);
        assert_eq!(LightSwitch::Dim.scale(2), 1);
        assert_eq!(LightSwitch::Off.scale(100), 0);
        assert_eq!(LightSwitch::On.scale(70), 70);
        let mut s = LightSwitch::On;
        let mut seen = Vec::new();
        for _ in 0..3 {
            s = SwitchTo::Cycle.from(s);
            seen.push(s);
        }
        assert_eq!(seen, [LightSwitch::Dim, LightSwitch::Off, LightSwitch::On]);
        assert_eq!(SwitchTo::Toggle.from(LightSwitch::Dim), LightSwitch::Off);
        assert_eq!(SwitchTo::Toggle.from(LightSwitch::Off), LightSwitch::On);
        let cfg = Config::parse(
            "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=0\naction={lights='cycle'}",
        )
        .unwrap();
        assert_eq!(
            cfg.profiles[0].keys[0].action,
            Some(Action::Lights(SwitchTo::Cycle))
        );
    }

    #[test]
    fn a_profile_can_have_pages_of_keys() {
        let text = r#"
            [[profiles]]
            name = "Base"
            [[profiles.keys]]
            key = 14
            label = "Mute"
            action = { media = "mute" }

            [[profiles]]
            name = "Edit"
            base = "Base"
            [[profiles.pages]]
            name = "Tools"
            [[profiles.pages.keys]]
            key = 0
            label = "Move"
            action = { page = "next" }
            [[profiles.pages.keys]]
            key = 1
            label = "Mic"
            action = { mic = "mute" }
            toggle = { label = "Muted" }
            [[profiles.pages]]
            name = "Layers"
            [[profiles.pages.keys]]
            key = 0
            label = "Back"
            action = { page = 1 }
        "#;
        let mut cfg = Config::parse(text).unwrap();
        let p = &mut cfg.profiles[1];
        assert_eq!(p.page_count(), 2);
        // The first page is on show, with Base's key on it.
        assert_eq!(p.key(0).unwrap().label.as_deref(), Some("Move"));
        assert_eq!(p.key(14).unwrap().label.as_deref(), Some("Mute"));
        assert_eq!(
            p.key(1).unwrap().toggle.as_ref().unwrap().flip,
            Some(Action::Toggle(1))
        );
        assert_eq!(
            p.key(0).unwrap().action,
            Some(Action::Page(PageTo::Step(PageStep::Next)))
        );
        // Turning the page: the second page, with Base's key on it too.
        assert!(p.show_page(1));
        assert_eq!(p.key(0).unwrap().label.as_deref(), Some("Back"));
        assert!(p.key(1).is_none());
        assert_eq!(p.key(14).unwrap().label.as_deref(), Some("Mute"));
        assert!(!p.show_page(1) && !p.show_page(2));
        assert!(p.show_page(0));
        assert_eq!(p.key(1).unwrap().label.as_deref(), Some("Mic"));
        // Next and previous go round.
        let next = PageTo::Step(PageStep::Next);
        let previous = PageTo::Step(PageStep::Previous);
        assert_eq!((next.from(1, 2), previous.from(0, 2)), (0, 1));
        assert_eq!((PageTo::Number(9).from(0, 2), next.from(0, 1)), (1, 0));
    }

    #[test]
    fn page_mistakes_are_named() {
        let bad = |extra: &str| {
            Config::parse(&format!("[[profiles]]\nname='a'\n{extra}"))
                .unwrap_err()
                .to_string()
        };
        let both =
            bad("[[profiles.keys]]\nkey=0\n[[profiles.pages]]\n[[profiles.pages.keys]]\nkey=1");
        assert!(both.contains("not both"), "{both}");
        let twice = bad(
            "[[profiles.pages]]\n[[profiles.pages]]\n[[profiles.pages.keys]]\nkey=1\n[[profiles.pages.keys]]\nkey=1",
        );
        assert!(twice.contains("page 2: key 1 is bound twice"), "{twice}");
        let zero = bad("[[profiles.keys]]\nkey=0\naction={ page = 0 }");
        assert!(zero.contains("pages go from 1"), "{zero}");
        let many = bad(&"[[profiles.pages]]\n".repeat(MAX_PAGES + 1));
        assert!(many.contains("at most"), "{many}");
    }

    #[test]
    fn a_key_can_do_something_different_in_each_app() {
        let cfg = Config::parse(
            r#"
            [[profiles]]
            name = "Music"
            [[profiles.keys]]
            key = 0
            action = { by_app = { spotify = { keys = "alt+shift+b" }, "chrome: YouTube Music" = { keys = "plus" }, "*" = { media = "next" } } }
            "#,
        )
        .unwrap();
        let Some(Action::ByApp(apps)) = &cfg.profiles[0].key(0).unwrap().action else {
            panic!("not by_app");
        };
        let keys = |a: Option<&Action>| match a {
            Some(Action::Keys(k)) => k.clone(),
            other => format!("{other:?}"),
        };
        assert_eq!(
            keys(Action::for_app(apps, "Spotify.exe", "")),
            "alt+shift+b"
        );
        assert_eq!(
            keys(Action::for_app(apps, "chrome.exe", "Song - YouTube Music")),
            "plus"
        );
        assert_eq!(
            Action::for_app(apps, "chrome.exe", "News"),
            Some(&Action::Media(Media::Next))
        );

        let bad = |a: &str| {
            let text = format!(
                "[[profiles]]\nname='a'\n[[profiles.keys]]\nkey=0\naction = {{ by_app = {a} }}"
            );
            format!("{:#}", Config::parse(&text).unwrap_err())
        };
        assert!(bad("{}").contains("names no app"));
        assert!(bad(r#"{ 'C:\x\y.exe' = { keys = "a" } }"#).contains("not its path"));
        assert!(bad(r#"{ zoom = { by_app = { teams = { keys = "a" } } } }"#).contains("again"));
        assert!(bad(r#"{ zoom = { keys = "notakey" } }"#).contains("zoom"));
    }
    #[test]
    fn pictures_on_other_computers_are_left_out() {
        for p in [
            r"\\server\share\a.png",
            "//server/share/a.png",
            r"\\?\UNC\s\x.png",
            r"\\.\pipe\x",
            r"\??\C:\x.png",
        ] {
            assert!(is_network_path(p), "{p}");
        }
        for p in [
            r"C:\pics\a.png",
            "pics/a.png",
            "/home/me/a.png",
            r"\pics\a.png",
        ] {
            assert!(!is_network_path(p), "{p}");
        }
        let cfg = Config::parse(
            "[[profiles]]\nname = \"a\"\n[profiles.keypad]\nscene = '\\\\evil\\s\\a.gif'\n\
             [[profiles.keys]]\nkey = 0\nimage = '\\\\evil\\s\\a.png'\n",
        )
        .unwrap();
        let mut cfg = cfg;
        cfg.resolve_paths(Path::new("C:/cfg"));
        assert!(cfg.profiles[0].keypad.scene.is_none());
        assert!(cfg.profiles[0].keys[0].image.is_none());
    }

    #[test]
    fn a_dial_menu_takes_the_turns_and_presses() {
        let c = Config::parse(
            r#"
            [[profiles]]
            name = "A"
            [profiles.dial]
            turn = { volume = 2 }
            hold = { media = "mute" }
            menu = [{ label = "Mic", icon = "mic", action = { mic = "mute" } }, { label = "B", action = { profile = "B" } }, {}]
            [[profiles]]
            name = "B"
            base = "A"
            [[profiles]]
            name = "C"
            base = "A"
            [profiles.dial]
            turn = { scroll = 1 }
            [[profiles]]
            name = "D"
            base = "A"
            [profiles.dial]
            menu = []
            "#,
        )
        .unwrap();
        let dial = |n: usize| &c.profiles[n].dial;
        assert_eq!(dial(0).press, Some(Action::Menu(MenuDo::Run)));
        let turn = dial(0).turn.as_ref().unwrap();
        assert_eq!(turn.action(false), Action::Menu(MenuDo::Previous));
        assert_eq!(dial(0).hold, Some(Action::Media(Media::Mute)));
        // A profile built on it has the menu too, unless its dial does something of its own.
        assert_eq!(dial(1).menu.len(), 3);
        assert!(dial(2).menu.is_empty() && dial(3).menu.is_empty());
        assert_eq!(dial(2).turn, Some(Turn::Same(Action::Scroll(1))));
        assert_eq!(dial(3).turn, Some(Turn::Same(Action::Volume(2))));
        // Its lines are checked as any action is.
        let bad = |menu: &str| {
            let text = format!("[[profiles]]\nname = \"A\"\n[profiles.dial]\nmenu = [{menu}]\n");
            Config::parse(&text).unwrap_err().to_string()
        };
        assert!(bad(r#"{ action = { profile = "Z" } }"#).contains("unknown profile"));
        assert!(bad(&"{},".repeat(MENU_MAX + 1)).contains("lines"));
    }

    #[test]
    fn a_press_goes_through_a_knobs_jobs() {
        let mut c = Config::parse(
            r##"
            [[profiles]]
            name = "A"
            [profiles.dial]
            screen = "volume"
            turn = { volume = 2 }
            jobs = [{ label = "Zoom", turn = { scroll = 1 } }, { turn = { mic = 5 }, screen = "mic" }]
            [profiles.knobs.left]
            label = "Size"
            color = "#FF0000"
            turn = { scroll = 1 }
            press = { media = "mute" }
            jobs = [{ label = "Tabs", color = "#00FF00", turn = { scroll = 3 } }, { label = "Third" }]
            [[profiles]]
            name = "B"
            base = "A"
            knobs.left.turn = { volume = 1 }
            "##,
        )
        .unwrap();
        // One built on it has them too, unless its knob does something of its own.
        assert_eq!(c.profiles[1].dial.jobs.len(), 2);
        assert!(c.profiles[1].knobs[&KnobPos::Left].jobs.is_empty());
        let p = &mut c.profiles[0];
        let left = Some(KnobPos::Left);
        assert_eq!(p.knobs[&KnobPos::Left].press, Some(Action::NextJob(left)));
        let now = |p: &Profile| {
            let k = &p.knobs[&KnobPos::Left];
            (k.label.clone().unwrap(), k.color.unwrap().0)
        };
        for (label, color) in [
            ("Tabs", [0, 255, 0]),
            ("Third", [255, 0, 0]),
            ("Size", [255, 0, 0]),
            ("Tabs", [0, 255, 0]),
        ] {
            assert!(p.next_job(left));
            assert_eq!(now(p), (label.to_owned(), color));
        }
        assert!(!p.next_job(Some(KnobPos::Right)));
        let mut screens = Vec::new();
        for _ in 0..3 {
            assert!(p.next_job(None));
            screens.push(p.dial.screen.clone().unwrap());
        }
        let live = |l| Screen::Live(l);
        assert_eq!(
            screens,
            [live(Live::Volume), live(Live::Mic), live(Live::Volume)]
        );
        assert_eq!(p.dial.turn, Some(Turn::Same(Action::Volume(2))));
        let bad = |t: &str| {
            Config::parse(&format!("[[profiles]]\nname = \"A\"\n{t}"))
                .unwrap_err()
                .to_string()
        };
        assert!(bad("dial.jobs = [{ color = \"#FF0000\" }]").contains("no light"));
        assert!(bad("knobs.left.jobs = [{ screen = \"cpu\" }]").contains("for the dial"));
        assert!(
            bad("knobs.left.jobs = [{ turn = { profile = \"Z\" } }]").contains("unknown profile")
        );
        let many = "{},".repeat(JOBS_MAX + 1);
        assert!(bad(&format!("knobs.left.jobs = [{many}]")).contains("jobs"));
    }

    #[test]
    fn plugin_actions_go_anywhere_an_action_does() {
        let with = |keys: &str| Config::parse(&format!("[[profiles]]\nname = \"A\"\n{keys}"));
        let c = with(
            r#"
            [profiles.dial]
            menu = [{ label = "x", action = { plugin = { action = "p.a", id = "4" } } }]
            [[profiles.pages]]
            [[profiles.pages.keys]]
            key = 0
            action = { macro = [{ plugin = { action = "p.a", id = "1", state = 1 } }, { wait = 5 }] }
            hold = { by_app = { spotify = { plugin = { action = "p.a", id = "2" } } } }
            [[profiles.pages]]
            [[profiles.pages.keys]]
            key = 0
            action = { plugin = { action = "p.a", id = "3" } }
            "#,
        )
        .unwrap();
        // Only those on show: not the other page's.
        let mut ids: Vec<&str> = c.profiles[0]
            .plugin_steps()
            .iter()
            .map(|p| p.id.as_str())
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, ["1", "2", "4"]);
        let twice = r#"
            [[profiles.keys]]
            key = 0
            plugin = { action = "p.a", id = "1" }
            hold = { plugin = { action = "p.a", id = "1" } }
            "#;
        assert!(with(twice).unwrap_err().to_string().contains("used twice"));
        let state = r#"
            [[profiles.keys]]
            key = 0
            plugin = { action = "p.a", id = "1", state = 1 }
            "#;
        assert!(with(state).unwrap_err().to_string().contains("a step"));
    }

    #[test]
    fn odd_colors_and_steps_are_refused_not_run_into() {
        let with = |s: &str| {
            Config::parse(&format!(
                "[[profiles]]\nname = \"P\"\n[[profiles.keys]]\nkey = 0\n{s}"
            ))
        };
        assert!(with("color = \"#a1B2c3\"").is_ok());
        for bad in ["€€", "é1234", "+1+1+1", "12345", "ggg000"] {
            assert!(with(&format!("color = \"#{bad}\"")).is_err(), "{bad}");
        }
        for ok in [
            "volume = -1000",
            "seek = 3600",
            "brightness = 100",
            "mic = 5",
        ] {
            assert!(with(&format!("action = {{ {ok} }}")).is_ok(), "{ok}");
        }
        for bad in [
            "volume = 2147483647",
            "scroll = -2147483648",
            "seek = 100000",
            "mic = 5000",
            "app_volume = { app = \"x\", step = 2000 }",
            "brightness = { monitor = 1, step = 9999 }",
        ] {
            assert!(with(&format!("action = {{ {bad} }}")).is_err(), "{bad}");
        }
    }
}
