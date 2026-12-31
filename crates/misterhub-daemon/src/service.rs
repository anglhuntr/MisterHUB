//! The device loop: owns the modules, draws the active profile, turns input into actions.
//!
//! Runs on its own thread. The tray (or Ctrl+C) talks to it through [`Command`]s and a stop
//! flag; it reports back through [`Status`] updates.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use image::imageops::FilterType;
use image::{DynamicImage, RgbImage};
use misterhub_device::{Module, imaging};
use misterhub_proto::input::{Dir, Event};

use crate::settings::live::Watchers;
use misterhub_proto::{Family, Model};

use crate::actions::{Effect, Runner};
use crate::api::{self, Answer, Call, How};
use crate::claude::{ClaudeDo, Sessions, State, Which};
use crate::config::{
    Action, AppVolume, Color, Config, FaderNo, FaderSets, Follow, Gauge, ImageFit, KeyDisplay,
    KeyStyle, KnobPos, LabelPosition, LedEffect, LedModule, Level, Light, LightSwitch,
    LightingOver, Live, LookNow, MenuDo, MenuItem, Notices, Orientation, Profile, RunSpec,
    SaverShow, Screen, Screensaver, Turn, WheelSide, When,
};
use crate::foreground;
use crate::gestures::{Binding, Control as Pressable, Gestures};
use crate::icons::IconName;
use crate::keystyle::{Art, Skin};
use crate::live::Sampler;
use crate::log;
use crate::notice::Notice;
use crate::on_screen::port::Port;
use crate::on_screen::sheet::{Ask, UNMOVED};
use crate::on_screen::{Hub, Need};
use crate::plugins::deck::{Deck, Place};
use crate::render::{Dot, Face, IconArt, Picture, Renderer, View, load_picture};
use misterhub_proto::packet::m0::ALL_LEDS;
use serde_json::{Value as Json, json};

pub const DEFAULT_KEY_BG: Color = Color([0, 0, 0]);
pub const DEFAULT_FG: Color = Color([255, 255, 255]);
const JPEG_QUALITY: u8 = 90;

/// Requests from the tray and the local API.
#[derive(Debug)]
pub enum Command {
    SwitchProfile(String),
    /// Switch to a profile (as [`Command::SwitchProfile`]) and turn to its page (from 0).
    ShowPage(String, usize),
    Reload,
    /// Turn profiles that follow the app in front on or off.
    FollowApps(bool),
    /// From the local API, which waits for the answer.
    Api(Call, std::sync::mpsc::Sender<Answer>),
    /// The computer is going to sleep, shutting down or signing out (the reason): put the
    /// hub's screens and lights out, then answer.
    Sleep(&'static str, std::sync::mpsc::Sender<()>),
    /// The computer woke up: light the hub again.
    Wake,
    /// Keep the hub on the profile it's on, or let it follow apps again.
    Pin(bool),
    /// The lights switch, from the tray or Settings.
    Lights(LightSwitch),
    /// The on-screen window is opening: listen for it, and leave it a key with this number.
    OnScreen(String),
}

/// Why the hub goes dark when the computer sleeps: see [`Service::set_up_again`].
pub const GOING_TO_SLEEP: &str = "the computer is going to sleep";

/// How long it takes to know how things are, once started: whether a call is on, say.
const SETTLING: Duration = Duration::from_secs(5);
/// How long the state of something that isn't answering any more counts as unknown, before it's
/// taken to have ended: OBS closing ends the stream, a hiccup in the connection doesn't.
const UNSURE: Duration = Duration::from_secs(12);
/// What a press comes to while the PC is locked.
const LOCKED: &str = "the PC is locked: the hub works again once it's unlocked";

/// How long after waking the modules are set up once more.
const SETTLED: Duration = Duration::from_secs(2);

/// What the tray shows.
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub profiles: Vec<String>,
    pub active: String,
    pub modules: usize,
    /// The program whose profile is active because it is in front.
    pub app: Option<String>,
    /// The last config reload failed with this message (the previous config stays in use).
    pub error: Option<String>,
    /// Something the user should know about the hub, such as [`TILT_WARNING`].
    pub warning: Option<&'static str>,
    pub lights: LightSwitch,
    /// The hub stays on its profile, whatever app is in front.
    pub pinned: bool,
    /// Profiles follow the app in front.
    pub follow: bool,
}

/// Scans (one a second) before a module whose serial won't read is opened anyway.
const UNNAMED_SCANS: u8 = 5;

/// A module that wouldn't take its setup, by where it's plugged in: tried again after a wait
/// that doubles each time, up to a minute, so a stuck one doesn't fill the log.
#[derive(Clone, Copy)]
struct Failing {
    times: u32,
    next: Instant,
}

impl Failing {
    fn after(prev: Option<Failing>) -> Failing {
        let times = prev.map_or(1, |f| f.times.saturating_add(1));
        let wait = Duration::from_secs((1u64 << times.min(7).saturating_sub(1)).min(60));
        Failing {
            times,
            next: Instant::now() + wait,
        }
    }

    /// Whether to write this failure to the log: the first three, then one a few minutes.
    fn worth_logging(&self) -> bool {
        self.times <= 3 || self.times.is_multiple_of(10)
    }

    /// Whether a module that took its setup after this has worked since for a while. One that
    /// fails again before that still counts as failing, so it isn't set up over and over.
    fn is_over(&self, now: Instant) -> bool {
        now >= self.next + STEADY
    }
}

/// How long a module that failed has to work before it counts as well again.
const STEADY: Duration = Duration::from_secs(60);

/// The most reports read from one module at a time while the hub is dark: more than a system
/// keeps waiting.
const IGNORED_AT_ONCE: usize = 128;
/// The most slider reports read from a module in one go.
const SLID_AT_ONCE: usize = 32;
/// The most that's kept to do once the hub is lit again.
const ONCE_LIT_MAX: usize = 50;

/// What MisterHUB says while the base keeps the computer awake ([`TiltWatch`]).
pub const TILT_WARNING: &str = "The hub's base keeps the PC awake. Standing at an angle, it sends \
    a tilt report twice a second, and Windows counts each one as you using the PC, so the \
    monitors won't turn off and it won't sleep. Lying flat, it stops. Nothing else can stop it, \
    not even closing MisterHUB.";

/// The base reports its tilt by itself whenever it thinks it's moving. Sitting at some angles
/// it thinks so all the time and reports twice a second for good (seen 2026-12-16, with or
/// without MisterHUB running). Windows counts each report as someone using the computer, so the
/// monitors never turn off and it never goes to sleep. Nothing can stop the reports or make
/// Windows ignore them, so this notices, for MisterHUB to say so.
#[derive(Default)]
struct TiltWatch {
    seen: std::collections::VecDeque<Instant>,
    warned: bool,
}

impl TiltWatch {
    /// This many reports within [`Self::SPAN`] is more than moving the hub ever makes.
    const MANY: usize = 30;
    const SPAN: Duration = Duration::from_secs(60);

    fn note(&mut self, now: Instant) {
        self.seen.push_back(now);
        self.tick(now);
        if !self.warned && self.seen.len() >= Self::MANY {
            self.warned = true;
            log!(
                "the base sent {} tilt reports in a minute: {TILT_WARNING}",
                self.seen.len()
            );
        }
    }

    /// Forget old reports; once a whole [`Self::SPAN`] went by without any, the warning ends.
    fn tick(&mut self, now: Instant) {
        while self
            .seen
            .front()
            .is_some_and(|t| now.duration_since(*t) > Self::SPAN)
        {
            self.seen.pop_front();
        }
        if self.warned && self.seen.is_empty() {
            self.warned = false;
            log!("the base has stopped reporting tilt: the computer can sleep again");
        }
    }

    fn warning(&self) -> Option<&'static str> {
        self.warned.then_some(TILT_WARNING)
    }
}

/// How the service is controlled from outside its thread.
pub struct Control {
    pub stop: Arc<AtomicBool>,
    pub commands: Receiver<Command>,
    pub status: Sender<Status>,
    pub exit_after: Option<Duration>,
    /// Handed to the local API, which talks to the service the way the tray does.
    pub api_commands: Sender<Command>,
    /// Settings windows to pass presses on to.
    pub watchers: Watchers,
}

/// Text the API put on a key.
struct KeyMessage {
    text: String,
    color: Color,
    until: Option<Instant>,
}

/// The message colour when the caller picks none.
const MESSAGE_COLOR: Color = Color([0x1E, 0x88, 0xE5]);

/// One opened module and what the service remembers about it.
struct Attached {
    module: Port,
    /// Keypad: key state from the previous report, to fire on press only.
    held: [bool; 15],
    /// Keypad: what each live key shows now ([`View::signature`]), to redraw only on change.
    shown: [Option<String>; 15],
    /// Dial: the same for a live screen.
    shown_dial: Option<String>,
    /// LED module: how its LEDs were before the service first changed them.
    leds_before: Option<LedState>,
    /// LED module: the status light on show, if one is (otherwise the profile's lighting).
    status: Option<StatusLook>,
    /// LED module: why its status light wouldn't change, as last logged.
    status_error: Option<String>,
    /// Keypad and dial: animated pictures playing on it.
    anims: Vec<Anim>,
    /// Keypad: a screensaver picture playing across all its keys.
    keys_anim: Option<KeysAnim>,
    /// What was last sent, so the same thing isn't sent again: sending a module what it already
    /// shows makes it flash, and redrawing everything made page flips slow.
    drawn: Drawn,
    /// Keypad and dial: asked about its firmware and screen (once, in host mode).
    asked_info: bool,
    /// Fader module: where its sliders stand.
    faders: Option<[Slider; 5]>,
}

/// Fader levels waiting to be sent, so a slider moved fast doesn't flood what it sets.
#[derive(Default)]
struct FaderQueue {
    waiting: [Option<u8>; FaderNo::COUNT as usize],
    sent: [Option<Instant>; FaderNo::COUNT as usize],
}

impl FaderQueue {
    fn moved(&mut self, no: FaderNo, level: u8) {
        self.waiting[usize::from(no.index())] = Some(level);
    }

    fn drop(&mut self, no: FaderNo) {
        self.waiting[usize::from(no.index())] = None;
    }

    /// The level waiting for `no`, once `gap` has gone by since the last one sent.
    fn take(&mut self, no: FaderNo, gap: Duration, now: Instant) -> Option<u8> {
        let i = usize::from(no.index());
        let level = self.waiting[i]?;
        if self.sent[i].is_some_and(|t| now.saturating_duration_since(t) < gap) {
            return None;
        }
        self.waiting[i] = None;
        self.sent[i] = Some(now);
        Some(level)
    }
}

/// What a module was last sent. `None` where it isn't known (after something drew there that
/// isn't kept track of): the next draw sends.
#[derive(Default)]
struct Drawn {
    /// Keypad: each key's picture, as a hash of its JPEG.
    keys: [Option<u64>; 15],
    /// Keypad: the whole-screen picture; dial: its screen.
    screen: Option<u64>,
    /// Keypad and dial: MisterHUB has the screen (host mode), and the backlight level.
    host: bool,
    backlight: Option<u8>,
    /// LED module: the lighting last set (setting it again restarts the effect).
    leds: Option<(Light, Vec<(u8, Color)>)>,
}

/// The one colour `img` is all over, if it is: such a picture goes to the hub as a colour
/// command rather than a JPEG.
fn solid(img: &DynamicImage) -> Option<[u8; 3]> {
    let rgb = img.to_rgb8();
    let mut px = rgb.pixels();
    let first = px.next()?.0;
    px.all(|p| p.0 == first).then_some(first)
}

fn hash_of(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// An animated picture playing across the keys: each frame cut into the fifteen keys' JPEGs.
struct KeysAnim {
    /// Per frame, each key's picture; empty for a key the picture doesn't cover.
    frames: Vec<(Vec<Vec<u8>>, Duration)>,
    frame: usize,
    due: Instant,
    /// Whether how long a frame took to send has been logged (once).
    timed: bool,
    /// For a key scene (not the screensaver): its parts, which each key's face is drawn over.
    scene: Option<Arc<SceneTiles>>,
    /// How it kept up over its first [`PACE_CHECK`], logged once then.
    pace: Pace,
}

/// How an animation across the keys kept up: since when, frames shown, the latest a frame went
/// out, and the slowest a frame took to send.
#[derive(Default)]
struct Pace {
    since: Option<Instant>,
    frames: u32,
    late: Duration,
    send: Duration,
    told: bool,
}

const PACE_CHECK: Duration = Duration::from_secs(10);

/// A key scene's frames, each cut into the 15 keys' parts, as the hub sits.
struct SceneTiles {
    path: PathBuf,
    grid: (u32, u32),
    frames: Vec<(Vec<DynamicImage>, Duration)>,
}

/// The shortest a key scene's frame shows: as on the dial.
const SCENE_FRAME: Duration = crate::render::MIN_FRAME;

/// The longest a module is waited on for input, each time round.
const POLL_MS: u32 = 5;
/// How long after its port was taken the local API is tried again.
const API_AGAIN: Duration = Duration::from_secs(15);

/// A still key scene: no frame to move on to.
const STILL: Duration = Duration::from_secs(3600);

/// Across the keys, a picture plays at most this many frames, each shown at least
/// [`KEYS_FRAME`], so the hub keeps up.
const KEYS_FRAMES: usize = 60;
const KEYS_FRAME: Duration = Duration::from_millis(100);

/// An animated picture playing on a key or the dial: its frames, ready to send, and how long
/// each shows.
struct Anim {
    at: AnimAt,
    frames: Vec<(Vec<u8>, Duration)>,
    frame: usize,
    due: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnimAt {
    Key(u8),
    Dial,
}

/// How a status light makes an LED module look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StatusLook {
    effect: LedEffect,
    color: Option<Color>,
    brightness: u8,
}

/// What to put an LED module back to: per zone, its brightness when the service found it and
/// the effect it powers up in. (Colours can't be read back; the power-up effect is a
/// colour-cycling one out of the box.)
struct LedState {
    brightness: Vec<u8>,
    modes: Vec<u8>,
}

impl Attached {
    fn new(module: Port) -> Self {
        Self {
            module,
            held: [false; 15],
            shown: Default::default(),
            shown_dial: None,
            leds_before: None,
            status: None,
            status_error: None,
            anims: Vec::new(),
            keys_anim: None,
            drawn: Drawn::default(),
            asked_info: false,
            faders: None,
        }
    }

    /// The size of a key's picture on it.
    fn key_size(&self) -> (u32, u32) {
        let (w, h) = imaging::KEY;
        (w * self.module.scale(), h * self.module.scale())
    }

    /// The size of the dial's screen on it.
    fn dial_size(&self) -> (u32, u32) {
        let (w, h) = imaging::DIAL_SCREEN;
        (w * self.module.scale(), h * self.module.scale())
    }

    /// Take the screen over from the module's own display, once.
    fn take_screen(&mut self) -> anyhow::Result<()> {
        if !self.drawn.host {
            self.module.set_host_mode(true)?;
            if !self.asked_info {
                self.asked_info = true;
                if let Some(m) = self.module.module() {
                    crate::module_info::note(m);
                }
            }
            self.drawn.host = true;
        }
        Ok(())
    }

    fn set_backlight(&mut self, level: u8) -> anyhow::Result<()> {
        if self.drawn.backlight != Some(level) {
            self.drawn.backlight = None;
            self.module.set_backlight(level)?;
            self.drawn.backlight = Some(level);
        }
        Ok(())
    }

    /// Show `jpeg` on `key`, unless it's there already.
    fn key_jpeg(&mut self, key: u8, jpeg: &[u8]) -> anyhow::Result<()> {
        let h = hash_of(jpeg);
        let slot = &mut self.drawn.keys[key as usize];
        if *slot == Some(h) {
            return Ok(());
        }
        *slot = None;
        self.module.show_key_jpeg(key, jpeg)?;
        self.drawn.keys[key as usize] = Some(h);
        Ok(())
    }

    /// Fill `key` with one colour by command, unless it's that already: faster than a picture.
    /// False when the module can't, so the caller sends a picture instead.
    fn key_color(&mut self, key: u8, rgb: [u8; 3]) -> bool {
        let h = hash_of(&[b'c', rgb[0], rgb[1], rgb[2]]);
        let slot = &mut self.drawn.keys[key as usize];
        if *slot == Some(h) {
            return true;
        }
        *slot = None;
        if self.module.set_key_color(key, rgb).is_err() {
            return false;
        }
        self.drawn.keys[key as usize] = Some(h);
        true
    }

    /// Fill the whole screen with one colour by command, unless it's that already. On the
    /// keypad it covers the keys, so they are drawn afresh after. False when the module can't.
    fn screen_color(&mut self, rgb: [u8; 3]) -> bool {
        let h = hash_of(&[b'c', rgb[0], rgb[1], rgb[2]]);
        if self.drawn.screen == Some(h) {
            return true;
        }
        self.drawn.screen = None;
        self.drawn.keys = Default::default();
        if self.module.set_screen_color(rgb).is_err() {
            return false;
        }
        self.drawn.screen = Some(h);
        true
    }

    /// Show `jpeg` on the whole screen, unless it's there already. On the keypad it covers the
    /// keys, so they are drawn afresh after.
    fn screen_jpeg(&mut self, jpeg: &[u8]) -> anyhow::Result<()> {
        let h = hash_of(jpeg);
        if self.drawn.screen == Some(h) {
            return Ok(());
        }
        self.drawn.screen = None;
        self.drawn.keys = Default::default();
        self.module.show_screen_jpeg(jpeg)?;
        self.drawn.screen = Some(h);
        Ok(())
    }

    /// Something drew on the screens without keeping track: send everything next time.
    fn forget_drawn(&mut self) {
        self.drawn.keys = Default::default();
        self.drawn.screen = None;
    }

    /// Note how the LEDs are before the service first changes them, to put them back later.
    fn remember_leds(&mut self) {
        if self.leds_before.is_some() {
            return;
        }
        let m = &self.module;
        match m
            .led_brightness()
            .and_then(|b| Ok((b, m.stored_led_modes()?)))
        {
            Ok((brightness, modes)) => self.leds_before = Some(LedState { brightness, modes }),
            Err(e) => log!(
                "reading the lights on {}: {e} (they won't be restored)",
                self.label()
            ),
        }
    }

    /// Screens dark and LEDs off, while the computer sleeps or is off.
    fn go_dark(&mut self) -> anyhow::Result<()> {
        match self.module.model {
            Model::Keypad15 | Model::DialEncoder => self.set_backlight(0)?,
            Model::Base | Model::Knob3 | Model::Slider5 => {
                self.remember_leds();
                self.drawn.leds = None;
                let all = if self.module.model == Model::Base {
                    0
                } else {
                    ALL_LEDS
                };
                self.module.set_led_mode(all, 0)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Put the LEDs back the way they were before the service changed them, if it did.
    fn restore_leds(&mut self) -> anyhow::Result<()> {
        self.drawn.leds = None;
        let Some(s) = self.leds_before.take() else {
            return Ok(());
        };
        for (zone, (&mode, &level)) in s.modes.iter().zip(&s.brightness).enumerate() {
            self.module.set_led_mode(zone as u8, mode)?;
            self.module.set_led_brightness(zone as u8, level)?;
        }
        Ok(())
    }

    fn label(&self) -> String {
        format!(
            "{} [{}]",
            self.module.model.name(),
            self.module.serial.as_deref().unwrap_or("-")
        )
    }
}

/// Where a macro was started, to know it by when it's to stop.
#[derive(Debug, Clone, PartialEq)]
struct Origin {
    /// The profile and page: a key is another one elsewhere.
    place: (String, usize),
    by: Started,
}

/// What starts a macro on the hub.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Started {
    /// A press, and the line of the dial's menu that it ran.
    Press(Pressable, Option<usize>),
    /// A turn, and whether it was clockwise, or down.
    Turn(Turned, bool),
}

/// What turns on the hub.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Turned {
    Dial,
    Knob(KnobPos),
    Wheel(WheelSide),
}

impl Started {
    /// Whether `c` is what was pressed, or turned.
    fn is(self, c: Pressable) -> bool {
        match self {
            Self::Press(p, _) => p == c,
            Self::Turn(Turned::Dial, _) => c == Pressable::Dial,
            Self::Turn(Turned::Knob(pos), _) => c == Pressable::Knob(pos),
            Self::Turn(Turned::Wheel(_), _) => false,
        }
    }

    /// The module it's on.
    fn on(self) -> Option<Model> {
        match self {
            Self::Press(Pressable::Key(_), _) => Some(Model::Keypad15),
            Self::Press(Pressable::Dial, _) | Self::Turn(Turned::Dial, _) => {
                Some(Model::DialEncoder)
            }
            Self::Press(Pressable::Knob(_), _) | Self::Turn(Turned::Knob(_), _) => {
                Some(Model::Knob3)
            }
            Self::Turn(Turned::Wheel(_), _) => Some(Model::Roller),
            Self::Press(Pressable::Sound | Pressable::Macro, _) => None,
        }
    }
}

/// A macro's step still to run.
struct Step {
    /// The control whose macro it is, while that's on show: what goes wrong is said there.
    by: Option<Pressable>,
    /// Where it was started, if that was on the hub: pressed again, it stops the macro.
    of: Option<Origin>,
    /// See [`Service::unpressed`].
    unpressed: bool,
    /// What to do. `None` ends the macro: the keys it holds down go up.
    action: Option<Action>,
}

pub struct Service {
    cfg: Config,
    config_path: PathBuf,
    config_mtime: Option<SystemTime>,
    config_error: Option<String>,
    renderer: Renderer,
    /// The last key scene loaded, cut up: kept for page turns.
    scene: std::sync::Mutex<Option<Arc<SceneTiles>>>,
    runner: Runner,
    active: usize,
    /// The profile picked by hand (or the start profile): where the deck goes back to when no
    /// app with a profile of its own is in front.
    home: usize,
    /// Profiles follow the app in front.
    follow: bool,
    /// The hub stays on its profile meanwhile, whatever app comes to the front.
    pinned: bool,
    /// [`Self::why`], as Settings was last told.
    told_why: Json,
    /// Program and title of the window last seen in front.
    last_window: Option<(String, String)>,
    /// After a profile is picked by hand, leave it be until another program comes to the front.
    held_for: Option<String>,
    /// What was asked for from the tray or Settings while the hub was dark.
    once_lit: Vec<Command>,
    /// The program whose profile took over.
    app: Option<String>,
    /// A profile that stays on during calls, while one of its apps is in a call.
    in_call: Option<usize>,
    gestures: Gestures,
    fader_queue: FaderQueue,
    /// The controls whose press a plugin was told of, and not yet that they were let go.
    told_down: std::collections::HashSet<Place>,
    /// Macro steps still to run, and when the current wait ends.
    steps: VecDeque<Step>,
    steps_wait: Option<Instant>,
    /// Whether the action being run is a macro's step.
    stepping: bool,
    /// What on the hub the action being run was started by.
    started: Option<Started>,
    /// A module went away, and what was started on it can't be stopped there any more.
    module_gone: bool,
    /// The control whose action is being run, and whether it's held down as that happens.
    acting: Option<Pressable>,
    /// Whether what's being done is an automatic action, or a step of one.
    by_itself: bool,
    held_down: bool,
    /// Who was last asked for something from which control: trouble with it can come later.
    asked: HashMap<&'static str, (Pressable, Instant)>,
    /// The trouble last told of, so the same isn't told over and over while a knob turns.
    trouble: Option<(String, Instant)>,
    /// Keys with a mark for something that didn't work, until when.
    marks: [Option<Instant>; 15],
    /// Keys that ask to be pressed once more, until when.
    asking: [Option<Instant>; 15],
    /// Keys showing what Claude asks, waiting for the press that allows it.
    allowing: [Option<Allowing>; 15],
    /// Claude Code's sessions, as its hooks told of them.
    claude: Sessions,
    live: Sampler,
    /// The program last seen in front, for live app volume.
    front: Option<String>,
    /// Messages on keys, over what the profile shows there.
    messages: [Option<KeyMessage>; 15],
    /// The local API while it runs, and the port it last failed to open (not retried until the
    /// config changes).
    api: Option<api::Server>,
    /// The port the API couldn't have, and when to try again.
    api_failed: Option<(u16, Instant)>,
    /// Stream Deck plugins and their actions on the controls.
    deck: Deck,
    /// Settings windows that show presses as they happen.
    watchers: Option<Watchers>,
    /// The computer is asleep or going away, or the monitors are off: the hub stays dark and
    /// nothing is drawn.
    asleep: bool,
    /// The PC is locked, and the hub is to do nothing meanwhile.
    locked: bool,
    /// How things stand for each of the config's `automatic`.
    automatic: Vec<Follows>,
    /// From when on those act.
    automatic_from: Instant,
    /// The profile that was on before the one that is, by name (see [`Action::LastProfile`]).
    before: Option<String>,
    /// The computer slept while the hub was dark, and when to set the modules up once more
    /// after it woke.
    slept: bool,
    set_up_at: Option<Instant>,
    /// Whether the base keeps the computer awake.
    tilt: TiltWatch,
    /// Modules whose serial won't read, by where they're plugged in: how many scans in a row.
    unnamed: HashMap<std::ffi::CString, u8>,
    /// Modules whose setup failed, by where they're plugged in.
    failing: HashMap<std::ffi::CString, Failing>,
    /// The keypad's and dial's brightness as set from the hub, over what profiles say.
    screen_level: Option<u8>,
    /// Toggle keys in their second state: profile name and key.
    toggled: std::collections::HashSet<(String, u8)>,
    /// For each key of the active profile, which of its `looks` holds now.
    looks: [Option<usize>; 15],
    /// The keys of the active profile whose app is open, and when that was last looked at.
    open: [bool; 15],
    open_checked: Instant,
    /// The dots on the active profile's keys.
    dots: [Option<Dot>; 15],
    /// The `timer` action's countdown.
    countdown: Countdown,
    /// What the `stopwatch` action counts.
    stopwatch: Stopwatch,
    /// The keys whose sound is playing.
    sounding: [bool; 15],
    /// The push-to-talk keys held down for what's playing.
    talking: Vec<String>,
    /// Whether they went down.
    talks: bool,
    /// The app last seen in front, and its window's title, for looks that go by it.
    window: (String, String),
    /// When the hub was last touched, for the screensaver.
    touched: Instant,
    /// The screensaver is on: the clock it last drew.
    saver: Option<String>,
    /// The lights switch over every profile's lighting.
    lights: LightSwitch,
    /// Lighting set from a key, until the profile changes.
    lighting: LightingOver,
    /// The line of the dial's menu on show, and when it was last pressed (it lights up a
    /// moment).
    menu_at: usize,
    menu_pressed: Option<Instant>,
    /// The menu changed and is still to be drawn: once, however far the dial was turned.
    menu_changed: bool,
    /// When a plugin switched the profile: the one that was on before, and the one it chose.
    by_plugin: Option<(String, String)>,
    mods: Vec<Attached>,
    /// The hub on screens: this computer's and phones'.
    on_screen: Hub,
    /// The volume and the mic level, for a page's sliders that set them.
    page_levels: [Option<u8>; 2],
    /// The status light that applies now to each kind of LED module, as `LedModule` counts them.
    status_looks: [Option<StatusLook>; 3],
}

/// What Claude asks, as a key shows it.
#[derive(Debug, Clone, PartialEq)]
struct Allowing {
    /// The question, by its number: a press allows this one, whatever is asked since.
    id: u64,
    what: String,
    since: Instant,
}

/// How long it's shown: long enough to read it.
const ALLOWING: Duration = Duration::from_secs(15);
/// A second press sooner than this is a slip: nobody has read it yet.
const UNREAD: Duration = Duration::from_millis(700);

/// How long a key that asks to be pressed again waits for it.
const ASKED: Duration = Duration::from_secs(4);
/// How long the mark for something that didn't work stays on its key.
const MARKED: Duration = Duration::from_secs(5);
/// Trouble that comes later than this after a press isn't put on its key.
const BLAMED: Duration = Duration::from_secs(20);
/// The same trouble with something that's turned or slid is told of again after this long.
const SAID_AGAIN: Duration = Duration::from_secs(10);
/// The colour of a key that asks to be pressed again.
const ASKING_COLOR: Color = Color([0xC6, 0x28, 0x28]);

/// How long a menu line stays lit after a press.
const MENU_LIT: Duration = Duration::from_millis(250);

/// The renderer for `cfg`, with the icon fonts.
fn renderer_for(cfg: &Config) -> anyhow::Result<Renderer> {
    Ok(Renderer::new(cfg.font.as_deref())?.with_icons(crate::icons::Icons::load()))
}

pub fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Whether something can be told: `NotNow` when that should pass, or it's over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Known {
    Yes,
    NotNow,
    No,
}

/// How things stand for one of the config's `automatic`.
#[derive(Debug, Default, Clone, Copy)]
struct Follows {
    /// Whether its condition held when last looked.
    held: Option<bool>,
    /// Until when it rests.
    rests: Option<Instant>,
    /// Since when that can't be told.
    unsure: Option<Instant>,
}

/// Where profile `i` of `old` is in `new`: by its name or, when it was renamed, by its place.
fn same_profile(old: &Config, new: &Config, i: usize) -> Option<usize> {
    let named = new.index_of(&old.profiles[i].name);
    named.or_else(|| {
        // Renamed: as many as there were, and what's in its place now wasn't there before.
        let there = new.profiles.get(i)?;
        let renamed =
            new.profiles.len() == old.profiles.len() && old.index_of(&there.name).is_none();
        renamed.then_some(i)
    })
}

/// Turn each profile of `new` to the page it's on in `old`, or to its last if it has fewer now,
/// and its knobs to the job they're on.
fn keep_pages(old: &Config, new: &mut Config) {
    for (i, was) in old.profiles.iter().enumerate() {
        if let Some(j) = same_profile(old, new, i) {
            let p = &mut new.profiles[j];
            p.show_page(was.page.min(p.page_count() - 1));
            p.keep_jobs(was);
        }
    }
}

/// What the service starts from.
pub struct Start {
    pub cfg: Config,
    pub config_path: PathBuf,
    /// When the config file was changed last, as of when it was read.
    pub changed: Option<SystemTime>,
    /// Why `cfg` isn't what's in the file, when it couldn't be used.
    pub problem: Option<String>,
}

impl Service {
    pub fn new(start: Start) -> anyhow::Result<Self> {
        let Start {
            cfg,
            config_path,
            changed,
            problem,
        } = start;
        crate::i18n::set(cfg.language.as_deref());
        crate::update::set_enabled(cfg.update_check);
        let renderer = renderer_for(&cfg)?;
        let active = cfg.start_profile();
        let deck = Deck::new(&config_path);
        let mut runner = Runner::new(config_path.parent().unwrap_or(Path::new(".")))?;
        runner.connect(&cfg);
        crate::notice::set_up(&cfg);
        Ok(Self {
            deck,
            runner,
            config_mtime: changed,
            config_path,
            config_error: problem,
            cfg,
            renderer,
            scene: Default::default(),
            active,
            home: active,
            follow: true,
            pinned: false,
            told_why: Json::Null,
            last_window: None,
            held_for: None,
            once_lit: Vec::new(),
            in_call: None,
            app: None,
            gestures: Gestures::default(),
            fader_queue: FaderQueue::default(),
            told_down: Default::default(),
            steps: VecDeque::new(),
            steps_wait: None,
            stepping: false,
            started: None,
            module_gone: false,
            acting: None,
            by_itself: false,
            held_down: false,
            asked: HashMap::new(),
            trouble: None,
            marks: [None; 15],
            asking: [None; 15],
            allowing: Default::default(),
            claude: Sessions::default(),
            live: Sampler::start(),
            front: None,
            messages: Default::default(),
            api: None,
            api_failed: None,
            watchers: None,
            asleep: false,
            locked: false,
            automatic: Vec::new(),
            automatic_from: Instant::now() + SETTLING,
            before: None,
            slept: false,
            set_up_at: None,
            tilt: TiltWatch::default(),
            unnamed: HashMap::new(),
            failing: HashMap::new(),
            screen_level: None,
            toggled: Default::default(),
            looks: [None; 15],
            open: [false; 15],
            open_checked: Instant::now(),
            dots: [None; 15],
            countdown: Countdown::default(),
            stopwatch: Stopwatch::default(),
            sounding: [false; 15],
            talking: Vec::new(),
            talks: false,
            window: Default::default(),
            touched: Instant::now(),
            saver: None,
            lights: crate::state::lights(),
            lighting: LightingOver::default(),
            menu_at: 0,
            menu_pressed: None,
            menu_changed: false,
            by_plugin: None,
            mods: Vec::new(),
            on_screen: Hub::new(),
            page_levels: [None; 2],
            status_looks: [None; 3],
        })
    }

    fn profile(&self) -> &Profile {
        &self.cfg.profiles[self.active]
    }

    /// The tilt warning, unless the config turned it off.
    fn shown_warning(&self) -> Option<&'static str> {
        self.tilt.warning().filter(|_| self.cfg.tilt_warning)
    }

    /// The hub's modules plugged in, not counting a page's.
    fn module_count(&self) -> usize {
        self.mods.iter().filter(|a| !a.module.is_page()).count()
    }

    fn status(&self) -> Status {
        Status {
            profiles: self.cfg.profiles.iter().map(|p| p.name.clone()).collect(),
            active: self.profile().name.clone(),
            modules: self.module_count(),
            app: self.app.clone(),
            error: self.config_error.clone(),
            warning: self.shown_warning(),
            lights: self.lights,
            pinned: self.pinned,
            follow: self.follow,
        }
    }

    /// What the tray is told of when it changes.
    fn tray_shows(&self) -> impl PartialEq + use<> {
        (
            self.module_count(),
            self.active,
            self.app.clone(),
            self.shown_warning(),
            self.lights,
            (self.pinned, self.follow),
        )
    }

    /// Why the hub is on this profile, for the tray, Settings and scripts: a word for it, and
    /// the app it's for.
    fn why(&self) -> Json {
        let because = if self.pinned {
            "pinned"
        } else if !self.follow {
            "not_following"
        } else if self.in_call == Some(self.active) && self.held_for.is_none() {
            "call"
        } else if self.app.is_some() {
            "app"
        } else if self.held_for.is_some() {
            "picked"
        } else {
            "home"
        };
        let app = self.app.as_deref().filter(|_| because == "app");
        json!({ "because": because, "app": app.map(app_name) })
    }

    /// Keep the hub on the profile it's on, whatever app comes to the front, or stop that.
    fn set_pinned(&mut self, on: bool) {
        if on == self.pinned {
            return;
        }
        self.pinned = on;
        if on {
            log!("pinned to {}", self.profile().name);
        } else {
            log!("no longer pinned");
            // Whoever is in front now has its say again.
            self.last_window = None;
            self.held_for = None;
            if self.follow {
                self.follow_app();
            } else {
                self.app = None;
                self.show(self.home);
            }
        }
        self.refresh_live(false);
    }

    pub fn run(mut self, ctl: Control) -> anyhow::Result<()> {
        let mut api = misterhub_device::api()?;
        log!("profile: {}", self.profile().name);
        // Which apps are installed, for keys that show an app's own icon.
        crate::installed::refresh_in_background();
        self.watchers = Some(ctl.watchers.clone());
        self.want_live();
        self.deck.show(&self.cfg.profiles[self.active]);
        let mut told = self.tray_shows();
        let _ = ctl.status.send(self.status());

        let started = Instant::now();
        let mut last_scan: Option<Instant> = None;
        let mut last_volume_poll = Instant::now();
        let mut last_config_check = Instant::now();
        let mut last_window_check = Instant::now();
        let mut last_call_check = Instant::now();
        while !ctl.stop.load(Ordering::SeqCst)
            && ctl.exit_after.is_none_or(|d| started.elapsed() < d)
        {
            if self.asleep {
                // Only listen for waking up (or for being told to stop).
                while let Ok(cmd) = ctl.commands.try_recv() {
                    self.command(cmd, &ctl.status);
                }
                if self.asleep {
                    self.ignore_input();
                    // Plugins carry on: what they changed is drawn once the hub is lit.
                    self.deck.tick();
                    // So does what's done by itself, unless the computer sleeps too.
                    if !self.slept {
                        if last_volume_poll.elapsed() >= Duration::from_millis(400) {
                            last_volume_poll = Instant::now();
                            self.refresh_live(false);
                            self.tick_automatic();
                        }
                        self.run_steps();
                    }
                    self.runner.settle();
                }
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            self.set_locked(self.cfg.rest_while_locked && crate::power::locked());
            self.tilt.tick(Instant::now());
            if last_scan.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                last_scan = Some(Instant::now());
                self.attach_new(&mut api);
            }
            self.set_up_again();
            self.tick_on_screen();
            self.poll_input();
            self.flush_faders();
            self.runner.settle();
            self.tick_saver();
            self.tick_gestures();
            self.run_steps();
            self.expire_messages();
            self.hear_of_trouble();
            self.expire_marks();
            self.sync_api(&ctl.api_commands);
            let places = self.deck.tick();
            self.redraw_places(&places);
            for s in self.deck.take_switches() {
                self.plugin_switch(s);
            }
            self.tick_menu();
            self.tick_sounds();
            self.tick_anims();
            for cmd in std::mem::take(&mut self.once_lit) {
                self.command(cmd, &ctl.status);
            }
            while let Ok(cmd) = ctl.commands.try_recv() {
                self.command(cmd, &ctl.status);
            }
            if last_config_check.elapsed() >= Duration::from_secs(1) {
                last_config_check = Instant::now();
                if mtime(&self.config_path) != self.config_mtime {
                    log!("config file changed");
                    self.reload(&ctl.status);
                }
            }
            if last_call_check.elapsed() >= Duration::from_secs(1) {
                last_call_check = Instant::now();
                self.check_calls();
                self.tidy_claude();
            }
            if last_window_check.elapsed() >= Duration::from_millis(250) {
                last_window_check = Instant::now();
                self.follow_app();
            }
            if last_volume_poll.elapsed() >= Duration::from_millis(400) {
                last_volume_poll = Instant::now();
                self.refresh_live(false);
                self.tick_automatic();
                if self.on_screen.shared.viewers.load(Ordering::SeqCst) > 0 {
                    self.read_page_levels();
                }
            }
            // What changed while the hub was dark counts, too.
            let shows = self.tray_shows();
            if shows != told {
                told = shows;
                let _ = ctl.status.send(self.status());
                if let Some(w) = &self.watchers {
                    w.notice(self.shown_warning());
                }
            }
            let why = self.why();
            if why != self.told_why {
                if let Some(w) = &self.watchers {
                    w.why(&why);
                }
                self.told_why = why;
            }
            if self.mods.is_empty() {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        self.let_go();
        self.runner.let_go_all();

        self.api = None;
        self.on_screen.stop();
        // Settings windows close with MisterHUB.
        if let Some(w) = &self.watchers {
            w.quit();
        }
        if self.asleep {
            // Windows is going away: leave the hub dark rather than lit by its own firmware.
            log!("stopping; the hub stays dark");
            return Ok(());
        }
        log!("stopping: handing the screens and lights back");
        for a in &mut self.mods {
            if a.module.model.family() != Family::M0 {
                let _ = a.module.set_host_mode(false);
            } else if let Err(e) = a.restore_leds() {
                log!("restoring the lights on {}: {e:#}", a.label());
            }
        }
        Ok(())
    }

    fn command(&mut self, cmd: Command, status: &Sender<Status>) {
        match cmd {
            Command::Sleep(why, done) => {
                self.go_dark(why);
                let _ = done.send(());
            }
            Command::Wake => self.wake(),
            // What Claude does while the hub is dark is known once it's lit.
            Command::Api(call @ (Call::Claude(_) | Call::ClaudeAnswer(_)), reply) => {
                let _ = reply.send(self.answer(call));
            }
            Command::Api(_, reply) if self.asleep => {
                let _ = reply.send(Err(
                    "the hub is dark: the computer is asleep or locked, or \
                                        its screens are off"
                        .into(),
                ));
            }
            // While asleep, nothing else is done until waking.
            cmd if self.asleep => {
                if self.once_lit.len() < ONCE_LIT_MAX {
                    self.once_lit.push(cmd);
                }
            }
            Command::SwitchProfile(name) => {
                // Picked in Settings or the tray: someone's there, so the screens wake.
                self.touched = Instant::now();
                if self.saver.is_some() {
                    self.end_saver();
                }
                // Settings saves a new profile just before asking for it.
                if self.cfg.index_of(&name).is_none()
                    && mtime(&self.config_path) != self.config_mtime
                {
                    self.reload(status);
                }
                self.switch_profile(&name);
            }
            Command::ShowPage(name, n) => {
                self.command(Command::SwitchProfile(name.clone()), status);
                if self.profile().name == name {
                    self.show_page(n);
                }
            }
            Command::Reload => self.reload(status),
            Command::FollowApps(on) => self.set_follow(on),
            Command::Pin(on) => self.set_pinned(on),
            Command::Lights(s) => self.set_lights(s),
            Command::OnScreen(ask) => self.on_screen.open_window(&ask, &self.cfg.on_screen),
            Command::Api(call, reply) => {
                let answer = self.answer(call);
                let _ = reply.send(answer);
            }
        }
    }

    /// Put every module's screens and lights out until [`Self::wake`].
    fn go_dark(&mut self, why: &str) {
        log!("{why}: putting the hub's screens and lights out");
        self.asleep = true;
        self.slept |= why == GOING_TO_SLEEP;
        self.set_up_at = None;
        self.saver = None;
        crate::guard::tell("dark");
        self.start_keys_over();
        self.stop_macros(|_| true);
        self.fader_queue = FaderQueue::default();
        self.let_go_of_plugins();
        for a in &mut self.mods {
            // Lit again from the profile when the computer wakes.
            a.status = None;
            if let Err(e) = a.go_dark() {
                log!("putting out {}: {e:#}", a.label());
            }
        }
        self.tell_pages();
    }

    /// The PC was locked or unlocked, as far as the hub cares: see [`LOCKED`]. What's held down
    /// is let go of first.
    fn set_locked(&mut self, on: bool) {
        if on && !self.locked {
            self.let_go();
            self.let_go_of_plugins();
        }
        self.locked = on;
    }

    /// Tell plugins that the controls they were told are down were let go.
    fn let_go_of_plugins(&mut self) {
        for place in std::mem::take(&mut self.told_down) {
            self.deck.press(place, false);
        }
    }

    /// Read what the modules and pages send while the hub is dark, and do nothing with it: what
    /// was pressed on a dark hub mustn't all happen once it's lit. Only where things stand is
    /// kept (the keys that are down, the sliders' places), so the first press or move after
    /// counts, and letting go of a key held all along doesn't.
    fn ignore_input(&mut self) {
        let p = &self.cfg.profiles[self.active];
        for a in &mut self.mods {
            for _ in 0..IGNORED_AT_ONCE {
                // One that was unplugged is let go once the hub is lit.
                let Ok(Some((_, events))) = a.module.read_events(0) else {
                    break;
                };
                for e in events {
                    let _ = bindings(p, a, &e);
                }
            }
        }
    }

    fn wake(&mut self) {
        if !self.asleep {
            return;
        }
        // Whatever came since the last look, too.
        self.ignore_input();
        log!("lighting the hub again");
        self.asleep = false;
        if std::mem::take(&mut self.slept) {
            self.set_up_at = Some(Instant::now() + SETTLED);
        }
        self.touched = Instant::now();
        crate::guard::tell("lit");
        // Look at the window in front afresh.
        self.last_window = None;
        // The modules may have lost what they showed while the computer slept.
        for a in &mut self.mods {
            a.drawn = Drawn::default();
        }
        self.setup_all();
        self.tell_pages();
    }

    /// Waking up, Windows can start the modules afresh a moment after they were set up, which
    /// leaves the dial on the animation it starts with. So a little later they're sent
    /// everything once more.
    fn set_up_again(&mut self) {
        if self.set_up_at.is_none_or(|t| Instant::now() < t) {
            return;
        }
        self.set_up_at = None;
        log!("setting the hub up once more after waking");
        for a in self.mods.iter_mut().filter(|a| !a.module.is_page()) {
            a.drawn = Drawn::default();
        }
        self.setup_all();
    }

    /// Whatever is held down on the hub counts as let go: nothing more comes of it, and the keys
    /// it held down go up. A macro runs on to its end, and keeps what it holds until then.
    fn let_go(&mut self) {
        self.gestures.reset();
        self.runner.let_go_controls();
    }

    /// A module went away: what's held down on it is never heard of again, and a macro that was
    /// started on it is stopped, as nothing there can stop it any more.
    fn let_go_of_module(&mut self) {
        self.let_go();
        self.let_go_of_plugins();
        self.module_gone = true;
    }

    /// The keys do something else from now on: what was pressed, asked or marked on them is
    /// over, and no trouble from before is put on them.
    fn start_keys_over(&mut self) {
        self.let_go();
        self.let_go_of_plugins();
        self.asking = [None; 15];
        self.allowing = Default::default();
        self.marks = [None; 15];
        self.asked.clear();
        for s in &mut self.steps {
            s.by = None;
        }
    }

    /// Listen for pages as the config says, attach their keypad and dial while there are any,
    /// and keep them told.
    fn tick_on_screen(&mut self) {
        self.on_screen.sync(&self.cfg.on_screen);
        let here = self.mods.iter().any(|a| a.module.is_page());
        match self.on_screen.need(here) {
            Need::Nothing => {}
            Need::Attach => {
                // Someone's there: the screens wake.
                self.touched = Instant::now();
                if self.saver.is_some() {
                    self.end_saver();
                }
                self.settle_looks();
                self.read_page_levels();
                self.tell_pages();
                for port in self.on_screen.plug_in() {
                    let mut a = Attached::new(port);
                    if let Err(e) = self.setup(&mut a) {
                        log!("setting up {}: {e:#}", a.label());
                    }
                    self.mods.push(a);
                }
            }
            Need::Remove => {
                self.on_screen.shared.unplug();
                self.mods.retain(|a| !a.module.is_page());
                self.let_go_of_module();
            }
        }
        for ask in self.on_screen.asks() {
            self.touched = Instant::now();
            if self.saver.is_some() {
                self.end_saver();
            }
            match ask {
                Ask::Profile(name) => self.switch_profile(&name),
                Ask::Page(n) => self.show_page(n),
            }
        }
        if self.on_screen.due() {
            self.tell_pages();
        }
    }

    /// Read the levels the page's sliders show. On macOS and Linux that starts a program each
    /// time, so not as often as the pages are told.
    fn read_page_levels(&mut self) {
        let sets = |s: FaderSets| {
            let mut all = self.profile().faders.values();
            all.any(|f| f.sets.as_ref() == Some(&s))
        };
        let (volume, mic) = (sets(FaderSets::Volume), sets(FaderSets::Mic));
        let v = self.runner.volume();
        self.page_levels = [
            v.filter(|_| volume).and_then(|v| v.get().ok()),
            v.filter(|_| mic).and_then(|v| v.mic_get().ok()),
        ]
        .map(|l| l.map(|(l, _)| l));
    }

    /// Tell the pages what they show besides pictures.
    fn tell_pages(&self) {
        let shared = &self.on_screen.shared;
        shared.asleep.store(self.asleep, Ordering::SeqCst);
        shared.set_state(self.page_state().to_string());
    }

    /// The profile and its controls, as the page needs them: which there are, and their names
    /// for a screen reader and beside the knobs.
    fn page_state(&self) -> Json {
        let p = self.profile();
        let name = |label: &Option<String>, does: Option<&Action>| {
            label
                .as_deref()
                .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|l| !l.is_empty())
                .or_else(|| Some(crate::i18n::tr(does.and_then(action_word)?).into_owned()))
        };
        let turned = |t: &Option<Turn>| t.as_ref().map(|t| t.action(true));
        let keys: Vec<Json> = (0..15u8)
            .map(|k| match p.key(k) {
                None => Json::Null,
                Some(b) => {
                    let toggled = self.is_toggled(k);
                    let now = b.look_now(toggled, self.looks[usize::from(k)]);
                    let label = now.label.map(str::to_owned);
                    json!({ "name": name(&label, b.action.as_ref()) })
                }
            })
            .collect();
        let d = &p.dial;
        let presses = |press: &Option<Action>, hold: &Option<Action>, double: &Option<Action>| {
            press.is_some() || hold.is_some() || double.is_some()
        };
        let dial = json!({
            "name": name(&d.label, turned(&d.turn).as_ref()),
            "turn": d.turn.is_some() || !d.menu.is_empty() || d.plugin.is_some(),
            "press": presses(&d.press, &d.hold, &d.double)
                || !d.menu.is_empty()
                || d.plugin.is_some(),
            "screen": d.screen.is_some() || !d.menu.is_empty() || d.plugin.is_some(),
        });
        let knobs: serde_json::Map<String, Json> = [
            ("left", KnobPos::Left),
            ("middle", KnobPos::Middle),
            ("right", KnobPos::Right),
        ]
        .into_iter()
        .filter_map(|(at, pos)| {
            let k = p.knobs.get(&pos)?;
            let press = presses(&k.press, &k.hold, &k.double) || k.plugin.is_some();
            let turn = k.turn.is_some() || k.plugin.is_some();
            let name = name(&k.label, turned(&k.turn).as_ref().or(k.press.as_ref()));
            (press || turn).then(|| {
                let what = json!({ "name": name, "turn": turn, "press": press });
                (at.to_owned(), what)
            })
        })
        .collect();
        let wheels: serde_json::Map<String, Json> =
            [("left", WheelSide::Left), ("right", WheelSide::Right)]
                .into_iter()
                .filter_map(|(at, side)| {
                    let w = p.wheels.get(&side).filter(|w| w.turn.is_some())?;
                    let name = name(&w.label, turned(&w.turn).as_ref());
                    Some((at.to_owned(), json!({ "name": name })))
                })
                .collect();
        let faders: Vec<Json> = p
            .faders
            .iter()
            .filter_map(|(no, f)| {
                let sets = f.sets.as_ref()?;
                let (word, level) = self.fader_now(sets);
                let word = Some(crate::i18n::tr(word).into_owned());
                Some(json!({
                    "n": no.index() + 1,
                    "name": name(&f.label, None).or(word),
                    "level": level,
                }))
            })
            .collect();
        let dim = match (&self.saver, &self.cfg.screensaver) {
            (Some(_), Some(s)) => match s.show {
                SaverShow::Off => Some(0),
                SaverShow::Dim => Some(s.brightness.unwrap_or(10)),
                SaverShow::Clock | SaverShow::Picture => s.brightness,
            },
            _ => None,
        };
        let knob = |at| self.light_now(LedModule::Knobs, p.knobs.get(&at).and_then(|k| k.color));
        let lights = json!({
            "base": self.light_now(LedModule::Base, None),
            "knob:left": knob(KnobPos::Left),
            "knob:middle": knob(KnobPos::Middle),
            "knob:right": knob(KnobPos::Right),
            "faders": p.faders.iter().map(|(no, f)| {
                let light = self.light_now(LedModule::Sliders, f.color);
                ((no.index() + 1).to_string(), light)
            }).collect::<serde_json::Map<_, _>>(),
        });
        json!({
            "t": "state",
            "language": crate::i18n::current(),
            "profile": p.name,
            "profiles": self.cfg.profiles.iter().map(|p| &p.name).collect::<Vec<_>>(),
            "page": p.page,
            "pages": p.page_count(),
            "vertical": self.cfg.orientation == Orientation::Vertical,
            "asleep": self.asleep,
            "dim": dim,
            "keys": keys,
            "dial": dial,
            "knobs": knobs,
            "wheels": wheels,
            "faders": faders,
            "lights": lights,
        })
    }

    /// What a slider sets, in a word, and where that stands now, when that's known.
    fn fader_now(&self, sets: &FaderSets) -> (&'static str, Option<u8>) {
        match sets {
            FaderSets::Volume => ("Volume", self.page_levels[0]),
            FaderSets::Mic => ("Microphone", self.page_levels[1]),
            FaderSets::AppInFront | FaderSets::AppVolume(_) => ("App volume", None),
            FaderSets::Brightness
            | FaderSets::Monitor(_)
            | FaderSets::HubBrightness
            | FaderSets::Light(_) => ("Brightness", None),
            FaderSets::Midi(_) => ("MIDI", None),
            FaderSets::Obs(_) => ("OBS", None),
            FaderSets::Streamlabs(_) => ("Streamlabs Desktop", None),
        }
    }

    /// Re-read the config file. On error keep the current config and report the problem.
    fn reload(&mut self, status: &Sender<Status>) {
        self.config_mtime = mtime(&self.config_path);
        let loaded = Config::load(&self.config_path).and_then(|cfg| Ok((renderer_for(&cfg)?, cfg)));
        match loaded {
            Ok((renderer, mut cfg)) => {
                // The same profile and page stay on show. One that's gone gives way to the
                // profile the deck goes back to.
                let (active, page) = (self.active, self.profile().page);
                let home = same_profile(&self.cfg, &cfg, self.home);
                self.home = home.unwrap_or_else(|| cfg.start_profile());
                self.active = same_profile(&self.cfg, &cfg, active).unwrap_or(self.home);
                self.before = (self.before.as_ref())
                    .and_then(|n| same_profile(&self.cfg, &cfg, self.cfg.index_of(n)?))
                    .map(|i| cfg.profiles[i].name.clone());
                keep_pages(&self.cfg, &mut cfg);
                self.follow_macros(&cfg);
                // How things stood for each that's still there: a change to what one does
                // doesn't start it.
                let old = &self.cfg.automatic;
                self.automatic = (cfg.automatic.iter())
                    .map(|a| {
                        let at = old.iter().position(|o| o.when == a.when);
                        at.and_then(|i| self.automatic.get(i).copied())
                            .unwrap_or_default()
                    })
                    .collect();
                let now = cfg.profiles[self.active].page;
                if now != page
                    && let Some(w) = &self.watchers
                {
                    w.page(now);
                }
                // Look at the window in front again: the app rules may have changed.
                self.last_window = None;
                self.in_call = None;
                self.runner.connect(&cfg);
                crate::notice::set_up(&cfg);
                crate::i18n::set(cfg.language.as_deref());
                crate::update::set_enabled(cfg.update_check);
                self.cfg = cfg;
                self.fader_queue = FaderQueue::default();
                self.start_keys_over();
                self.renderer = renderer;
                self.config_error = None;
                self.api_failed = None;
                // Settings changed something: show it, rather than the screensaver.
                self.saver = None;
                self.touched = Instant::now();
                log!("config reloaded; profile: {}", self.profile().name);
                crate::installed::refresh_in_background();
                self.tell_pages();
                self.setup_all();
            }
            Err(e) => {
                let msg = format!("{e:#}");
                log!("config not reloaded: {msg}");
                self.config_error = Some(msg);
            }
        }
        let _ = status.send(self.status());
    }

    /// Open modules that appeared since the last scan and set them up for the active profile.
    fn attach_new(&mut self, api: &mut misterhub_device::HidApi) {
        let found = match misterhub_device::rescan(api) {
            Ok(f) => f,
            Err(e) => {
                log!("scanning for modules: {e}");
                return;
            }
        };
        let mut unnamed = HashMap::new();
        // Forget failures of modules that were unplugged.
        self.failing
            .retain(|path, _| found.iter().any(|f| &f.path == path));
        for mut f in found {
            if self
                .failing
                .get(&f.path)
                .is_some_and(|w| Instant::now() < w.next)
            {
                continue;
            }
            // A module still being set up has no serial yet, and one busy drawing sometimes
            // answers with its product name: wait for the next scan. One whose serial stays
            // garbled (seen until the hub was replugged) opens anyway after a few scans, known
            // by where it's plugged in, which can't open it twice.
            if !f.has_serial() {
                let n = self.unnamed.get(&f.path).map_or(1, |n| n.saturating_add(1));
                unnamed.insert(f.path.clone(), n);
                if n < UNNAMED_SCANS {
                    continue;
                }
                if n == UNNAMED_SCANS {
                    log!(
                        "the {} reads its serial as {:?}; opening it anyway",
                        f.model.name(),
                        f.serial.as_deref().unwrap_or("")
                    );
                }
                f.serial = None;
            }
            // Never open one twice, even if its serial reads differently this time.
            if self.mods.iter().any(|a| {
                a.module.path == f.path
                    || (a.module.model == f.model && a.module.serial == f.serial)
            }) {
                continue;
            }
            let Ok(module) = Module::open(api, &f) else {
                continue;
            };
            let mut a = Attached::new(module.into());
            log!("connected: {}", a.label());
            if a.module.model == Model::Keypad15 {
                self.settle_looks();
            }
            if let Err(e) = self.setup(&mut a) {
                // The module wouldn't take it: let go, and start afresh after a wait.
                if device_trouble(&e) {
                    self.failed(&a, &e);
                    continue;
                }
                log!("setting up {}: {e:#}", a.label());
            }
            if let Some(w) = self.failing.get(&a.module.path)
                && w.times > 1
                && w.worth_logging()
            {
                log!("{} works again", a.label());
            }
            self.mods.push(a);
        }
        self.unnamed = unnamed;
    }

    fn setup_all(&mut self) {
        self.settle_looks();
        self.want_live();
        self.deck.show(&self.cfg.profiles[self.active]);
        if self.asleep {
            return;
        }
        let mut mods = std::mem::take(&mut self.mods);
        mods.retain_mut(|a| match self.setup(a) {
            Ok(()) => true,
            Err(e) => {
                let keep = !device_trouble(&e);
                if keep {
                    log!("setting up {}: {e:#}", a.label());
                } else {
                    self.failed(a, &e);
                    self.let_go_of_module();
                }
                keep
            }
        });
        self.mods = mods;
    }

    /// Note that `a` wouldn't take its setup and is let go, and when to try it again.
    fn failed(&mut self, a: &Attached, e: &anyhow::Error) {
        let now = Instant::now();
        let before = self.failing.get(&a.module.path).copied();
        let w = Failing::after(before.filter(|w| !w.is_over(now)));
        self.failing.insert(a.module.path.clone(), w);
        if w.worth_logging() {
            log!("setting up {}: {e:#}", a.label());
            log!("letting go of {}; will try again", a.label());
        }
        if w.times == 3 {
            log!(
                "{} keeps failing; trying again less often. If it stays like this, unplug the hub and plug it back in.",
                a.label()
            );
        }
    }

    /// Whether to keep `a` after drawing `what` on it went as `result` says. One that wouldn't
    /// take it is let go, to be opened and set up afresh after a wait.
    fn kept(&mut self, a: &Attached, what: &str, result: anyhow::Result<()>) -> bool {
        match result {
            Ok(()) => true,
            Err(e) if device_trouble(&e) => {
                self.failed(a, &e.context(what.to_owned()));
                self.let_go_of_module();
                false
            }
            Err(e) => {
                log!("{what} on {}: {e:#}", a.label());
                true
            }
        }
    }

    /// Draw `what` with `draw` on every `model`, letting go of one that won't take it.
    fn redraw(
        &mut self,
        model: Model,
        what: &str,
        draw: impl Fn(&Self, &mut Attached) -> anyhow::Result<()>,
    ) {
        // A dark hub stays so, and is drawn whole once it's lit.
        if self.asleep {
            return;
        }
        let mut mods = std::mem::take(&mut self.mods);
        mods.retain_mut(|a| {
            if a.module.model != model {
                return true;
            }
            let result = draw(self, a);
            self.kept(a, what, result)
        });
        self.mods = mods;
    }

    /// Put a module into the state the active profile describes.
    fn setup(&self, a: &mut Attached) -> anyhow::Result<()> {
        let p = self.profile();
        let m = &a.module;
        match m.model {
            Model::Keypad15 | Model::DialEncoder if self.saver.is_some() => {
                a.take_screen()?;
                if let Some(s) = &self.cfg.screensaver {
                    self.draw_saver(a, s)?;
                }
            }
            Model::Keypad15 => {
                a.anims.clear();
                a.keys_anim = None;
                a.take_screen()?;
                a.set_backlight(self.screen_level.or(p.keypad.backlight).unwrap_or(100))?;
                // Black by command when there's no picture: no full-screen JPEG to send.
                let picture = p.keypad.screen.as_ref().and_then(|path| {
                    let loaded =
                        imaging::load(path).with_context(|| format!("loading {}", path.display()));
                    usable(path, loaded)
                });
                let screen = match picture {
                    Some(img) => Some(self.upright_screen(&img)),
                    None if a.screen_color([0, 0, 0]) => None,
                    None => Some(DynamicImage::ImageRgb8(image::RgbImage::new(
                        imaging::KEYPAD_SCREEN.0,
                        imaging::KEYPAD_SCREEN.1,
                    ))),
                };
                if let Some(screen) = screen {
                    a.screen_jpeg(&imaging::to_jpeg(
                        &screen,
                        imaging::KEYPAD_SCREEN,
                        JPEG_QUALITY,
                    )?)?;
                }
                a.shown = Default::default();
                if let Some(path) = &p.keypad.scene {
                    match self.scene_tiles(path) {
                        Ok(tiles) => {
                            let delay = tiles.frames[0].1;
                            a.keys_anim = Some(KeysAnim {
                                frames: tiles
                                    .frames
                                    .iter()
                                    .map(|(_, d)| (vec![Vec::new(); 15], *d))
                                    .collect(),
                                frame: 0,
                                due: Instant::now() + delay,
                                timed: false,
                                scene: Some(tiles),
                                pace: Pace::default(),
                            });
                        }
                        Err(e) => log!("key scene {}: {e:#}", path.display()),
                    }
                }
                for key in 0..15u8 {
                    self.draw_key(a, key)?;
                }
            }
            Model::DialEncoder => {
                a.anims.clear();
                a.take_screen()?;
                a.set_backlight(self.screen_level.or(p.dial.backlight).unwrap_or(100))?;
                a.shown_dial = None;
                if p.dial.plugin.is_some() {
                    return self.draw_plugin_dial(a);
                }
                if !p.dial.menu.is_empty() {
                    return self.draw_menu(a);
                }
                if let Some(Screen::Live(kind)) = &p.dial.screen {
                    return self.draw_dial(a, &self.view(*kind, true, None));
                }
                let picture = match &p.dial.screen {
                    Some(Screen::Image(path)) => {
                        usable(path, load_picture(path, imaging::DIAL_SCREEN))
                    }
                    _ => None,
                };
                match picture {
                    Some(picture) => self.show_frames(a, AnimAt::Dial, picture.frames())?,
                    None if a.screen_color([0, 0, 0]) => {}
                    None => {
                        let black = DynamicImage::ImageRgb8(image::RgbImage::new(240, 240));
                        a.screen_jpeg(&imaging::to_jpeg(
                            &black,
                            imaging::DIAL_SCREEN,
                            JPEG_QUALITY,
                        )?)?;
                    }
                }
            }
            Model::Base | Model::Knob3 | Model::Slider5 if self.saver_lights().is_some() => {
                self.draw_saver_lights(a)?;
            }
            Model::Base | Model::Knob3 | Model::Slider5 if a.status.take().is_some() => {
                // A status light was on show: the next check puts it back over this profile.
                self.setup_lights(a, led_module(m.model))?
            }
            Model::Base => self.setup_lights(a, LedModule::Base)?,
            Model::Knob3 => self.setup_lights(a, LedModule::Knobs)?,
            Model::Slider5 => self.setup_lights(a, LedModule::Sliders)?,
            _ => {}
        }
        Ok(())
    }

    /// Set an LED module's effect, brightness and colour. With no lighting configured for it,
    /// the module goes back to how the service found it.
    fn setup_lights(&self, a: &mut Attached, module: LedModule) -> anyhow::Result<()> {
        let p = self.profile();
        let mut light = self.light(module);
        let mut knob_colors: Vec<(u8, Color)> = match module {
            LedModule::Knobs => p
                .knobs
                .iter()
                .filter_map(|(pos, k)| Some((pos.index(), k.color?)))
                .collect(),
            LedModule::Sliders => p
                .faders
                .iter()
                .filter_map(|(no, f)| Some((no.index(), f.color?)))
                .collect(),
            _ => Vec::new(),
        };
        // Set from a key, one colour or effect is for the whole module.
        if self
            .lighting
            .get(module)
            .is_some_and(|l| l.effect.is_some())
        {
            knob_colors.clear();
        }
        // The lights switch, over whatever the profile says.
        match self.lights {
            LightSwitch::On => {}
            LightSwitch::Dim => {
                light.brightness = Some(self.lights.scale(light.brightness.unwrap_or(100)));
            }
            LightSwitch::Off => {
                light = Light {
                    effect: Some(LedEffect::Off),
                    ..Light::default()
                };
                knob_colors.clear();
            }
        }
        if light.is_empty() && knob_colors.is_empty() {
            return a.restore_leds();
        }
        let wanted = (light, knob_colors.clone());
        if a.drawn.leds.as_ref() == Some(&wanted) {
            return Ok(());
        }
        a.drawn.leds = None;
        a.remember_leds();
        let m = &a.module;
        // The base has one LED zone, addressed as 0; the others take "all".
        let all = if module == LedModule::Base {
            0
        } else {
            ALL_LEDS
        };
        if light.effect.is_none() && light.color.is_none() && knob_colors.is_empty() {
            // Only a brightness: the modules keep their own effect, at that brightness.
            let level = light.brightness.unwrap_or(100);
            match &a.leds_before {
                Some(s) => {
                    for (zone, &mode) in s.modes.iter().enumerate() {
                        m.set_led_mode(zone as u8, mode)?;
                        m.set_led_brightness(zone as u8, level)?;
                    }
                }
                None => m.set_led_brightness(all, level)?,
            }
            a.drawn.leds = Some(wanted);
            return Ok(());
        }
        // A colour on its own means a steady colour, as in the vendor app.
        let effect = light.effect.unwrap_or(LedEffect::Static);
        m.set_led_mode(all, effect.mode())?;
        m.set_led_brightness(all, light.brightness.unwrap_or(100))?;
        if let Some(c) = light.color {
            m.set_led_color(all, c.0)?;
        }
        for (index, c) in knob_colors {
            m.set_led_color(index, c.0)?;
        }
        a.drawn.leds = Some(wanted);
        Ok(())
    }

    /// The lighting for `module` now: what a key set, over the profile's.
    fn light(&self, module: LedModule) -> Light {
        let own = self.cfg.light(self.profile(), module);
        self.lighting.get(module).map_or(own, |l| l.or(own))
    }

    /// What a light of `module` shows now, for the hub on a screen: `own` is the knob's or
    /// slider's own colour. As `setup_lights` and the status lights have it.
    fn light_now(&self, module: LedModule, own: Option<Color>) -> Json {
        let set = self.light(module);
        let by_key = self
            .lighting
            .get(module)
            .is_some_and(|l| l.effect.is_some());
        let color = own.filter(|_| !by_key).or(set.color);
        // Left alone, the modules run a rainbow of their own.
        let unset = color.map_or(LedEffect::Rainbow, |_| LedEffect::Static);
        let look = self.status_looks[module as usize].unwrap_or(StatusLook {
            effect: set.effect.unwrap_or(unset),
            color,
            brightness: self.lights.scale(set.brightness.unwrap_or(100)),
        });
        if self.lights == LightSwitch::Off || look.effect == LedEffect::Off {
            return json!({ "effect": "off", "color": null, "level": 0 });
        }
        let one = matches!(
            look.effect,
            LedEffect::Static | LedEffect::Breathing | LedEffect::Strobe | LedEffect::Spring
        );
        let [r, g, b] = look.color.map_or([255; 3], |c| c.0);
        json!({
            "effect": format!("{:?}", look.effect).to_lowercase(),
            "color": one.then(|| format!("#{r:02x}{g:02x}{b:02x}")),
            "level": look.brightness,
        })
    }

    fn current_volume(&self) -> Option<(u8, bool)> {
        self.runner.volume().and_then(|v| v.get().ok())
    }

    /// The live things the active profile shows.
    fn live_shown(&self) -> (Vec<(u8, Live)>, Option<Live>) {
        let p = self.profile();
        let keys = p
            .keys
            .iter()
            .filter(|k| k.plugin.is_none())
            .filter_map(|k| Some((k.key, k.show?)))
            .collect();
        let dial = match p.dial.screen {
            Some(Screen::Live(l)) if p.dial.plugin.is_none() && p.dial.menu.is_empty() => Some(l),
            _ => None,
        };
        (keys, dial)
    }

    /// What's followed whichever profile is on show: for the status lights, and for what's done
    /// by itself.
    fn whens(&self) -> impl Iterator<Item = &When> {
        let lights = self.cfg.status_lights.iter().map(|s| &s.when);
        lights.chain(self.cfg.automatic.iter().map(|a| &a.when))
    }

    /// Do what's to be done by itself when something starts or ends. What already holds when
    /// it's first looked at hasn't started, and what isn't known hasn't ended.
    fn tick_automatic(&mut self) {
        /// How long one rests after it did something: two that undo each other don't race.
        const REST: Duration = Duration::from_secs(2);
        let now = Instant::now();
        let all = self.cfg.automatic.len();
        self.automatic.resize(all, Follows::default());
        self.look_in_front();
        for i in 0..all {
            let was = self.automatic[i];
            if was.rests.is_some_and(|until| now < until) {
                continue;
            }
            let a = &self.cfg.automatic[i];
            match self.known(&a.when) {
                Known::Yes => {}
                Known::No => continue,
                Known::NotNow => {
                    let since = *self.automatic[i].unsure.get_or_insert(now);
                    if now.duration_since(since) < UNSURE {
                        continue;
                    }
                }
            }
            let on = self.fact(&a.when);
            self.automatic[i] = Follows {
                held: Some(on),
                rests: None,
                // Still not answering: no new wait.
                unsure: (self.known(&a.when) == Known::NotNow)
                    .then_some(was.unsure)
                    .flatten(),
            };
            // While it starts, MisterHUB is still finding out how things are.
            if was.held.is_none_or(|w| w == on) || now < self.automatic_from {
                continue;
            }
            let does = if on { &a.starts } else { &a.ends };
            if let Some(does) = does.clone() {
                self.automatic[i].rests = Some(now + REST);
                log!(
                    "automatic action {}: {}",
                    i + 1,
                    if on { "starts" } else { "ends" }
                );
                self.by_itself = true;
                self.act(None, &does);
                self.by_itself = false;
            }
        }
    }

    /// Tell the sampler what's on show, so it reads only that.
    fn want_live(&self) {
        let (keys, dial) = self.live_shown();
        let looks = self.profile().keys.iter().flat_map(|k| &k.looks);
        let whens = self.whens().chain(looks.map(|l| &l.when));
        self.live.want(
            keys.into_iter()
                .map(|(_, l)| l)
                .chain(dial)
                .chain(whens.filter_map(When::needs)),
        );
        self.watch_home();
    }

    /// Have Home Assistant asked after what the active profile shows of it.
    fn watch_home(&self) {
        let keys = &self.profile().keys;
        let whens = (self.whens()).chain(keys.iter().flat_map(|k| &k.looks).map(|l| &l.when));
        let looked_at = whens.filter_map(|w| match w {
            When::Home(h) => Some(&h.entity),
            _ => None,
        });
        let shown = (keys.iter())
            .filter(|k| k.show == Some(Live::Home))
            .filter_map(|k| k.entity.as_ref());
        // Those with a dot while what they switch is on.
        let dotted = keys.iter().filter_map(|k| match &k.action {
            Some(Action::HomeAssistant(c)) if k.dot != Some(false) => c.entity.as_ref(),
            _ => None,
        });
        let entities = (looked_at.chain(shown).chain(dotted))
            .filter(|e| crate::home_assistant::is_entity(e))
            .cloned()
            .collect();
        let url = self.cfg.home_assistant.as_ref().map(|h| h.url.as_str());
        crate::home_assistant::watch(url, entities);
    }

    /// What `kind` looks like now, on `key` or (`dial`) the round screen.
    fn view(&self, kind: Live, dial: bool, key: Option<u8>) -> View {
        let snap = self.live.get();
        let p = self.profile();
        let degrees = |t: Option<f32>, caption: &str| match t {
            Some(t) => View::Reading {
                value: format!("{}\u{b0}", t.round() as i32),
                caption: caption.into(),
                level: Some(t.round().clamp(0.0, 100.0) as u8),
                dim: false,
                art: Art::Temperature,
            },
            None => View::Reading {
                value: "\u{2013}".into(),
                caption: caption.into(),
                level: None,
                dim: true,
                art: Art::Temperature,
            },
        };
        let level_of = |level: Option<u8>, caption: &str, dim: bool, art: Art| match level {
            Some(v) => View::Reading {
                value: if dial { v.to_string() } else { format!("{v}%") },
                caption: caption.into(),
                level: Some(v),
                dim,
                art: art.clone(),
            },
            None => View::Reading {
                value: "–".into(),
                caption: caption.into(),
                level: None,
                dim: true,
                art: art.clone(),
            },
        };
        let reading = |level, caption: &str, dim| level_of(level, caption, dim, Art::Plain);
        // How a load went, only for a key that shows it: it's drawn again each second then.
        let graphed = key
            .and_then(|k| p.key(k))
            .is_some_and(|k| k.gauge == Some(Gauge::Graph));
        let load = |level, caption: &str, was: &[u8]| {
            let was = if graphed { was.to_vec() } else { Vec::new() };
            level_of(level, caption, false, Art::Load(was))
        };
        match kind {
            Live::Claude => {
                let which = key.and_then(|k| p.key(k)).and_then(|k| k.session.as_ref());
                let (state, name) = match self.claude.pick(which) {
                    Some(s) => (s.state(), s.label().to_owned()),
                    None => (State::None, session_name(which)),
                };
                claude_view(state, name)
            }
            Live::Home => {
                let k = key.and_then(|k| p.key(k));
                let named = k.and_then(|k| k.label.as_deref()).map(str::to_owned);
                let now = k
                    .and_then(|k| k.entity.as_deref())
                    .and_then(crate::home_assistant::now);
                match now.filter(|n| !n.is_unknown()) {
                    Some(n) => View::Reading {
                        value: crate::i18n::tr(&n.value).into_owned(),
                        caption: named.unwrap_or(n.name),
                        level: n.level,
                        dim: false,
                        art: Art::Plain,
                    },
                    None => reading(None, named.as_deref().unwrap_or("Home Assistant"), true),
                }
            }
            Live::Clock if zone_of(p, key).is_some() => {
                let zone = zone_of(p, key).unwrap_or_default();
                let named = key
                    .and_then(|k| p.key(k))
                    .and_then(|k| k.label.as_deref())
                    .and_then(|l| l.lines().next())
                    .map(str::to_owned);
                match crate::live::clock_in(zone) {
                    Some((time, weekday, day, month_day)) => View::Reading {
                        value: time,
                        caption: named.unwrap_or_else(|| {
                            if dial {
                                format!("{weekday}, {month_day}")
                            } else {
                                format!("{weekday} {day}")
                            }
                        }),
                        level: None,
                        dim: false,
                        art: Art::Plain,
                    },
                    None => View::Reading {
                        value: "?".into(),
                        caption: "Unknown zone".into(),
                        level: None,
                        dim: true,
                        art: Art::Plain,
                    },
                }
            }
            Live::Timer => {
                // Not running, it says what a press would start.
                let starts = match key {
                    Some(k) => p.key(k).and_then(|k| k.action.as_ref()),
                    None => p.dial.press.as_ref(),
                };
                let starts = match starts {
                    Some(Action::Timer(crate::config::Timer::Minutes(m))) => Some(*m),
                    _ => None,
                };
                self.countdown.view(dial, starts)
            }
            Live::Stopwatch => self.stopwatch.view(),
            Live::Disk => load(snap.disk, "DISK", &snap.disk_was),
            Live::NetDown | Live::NetUp => {
                let down = kind == Live::NetDown;
                net_view(snap.net.map(|(i, o)| if down { i } else { o }), down)
            }
            Live::Battery => match snap.battery {
                Some(b) => reading(
                    Some(b.level),
                    if b.charging { "CHARGING" } else { "BATTERY" },
                    false,
                ),
                None => reading(None, "NO BATTERY", true),
            },
            Live::Weather => match &self.cfg.weather {
                Some(w) => {
                    let f = w.units == crate::config::Units::Fahrenheit;
                    match crate::weather::now(&w.place, f) {
                        Some(now) => View::Reading {
                            value: format!("{}\u{b0}", now.temp.round() as i32),
                            caption: now.sky().into(),
                            level: None,
                            dim: false,
                            art: Art::Weather(now.code, now.night),
                        },
                        None => degrees(None, "WEATHER"),
                    }
                }
                None => degrees(None, "No place set"),
            },
            Live::CpuTemp => degrees(crate::temps::now().cpu, "CPU TEMP"),
            Live::GpuTemp => degrees(crate::temps::now().gpu, "GPU TEMP"),
            Live::Clock => View::Reading {
                value: snap.time.clone(),
                caption: if dial {
                    format!("{}, {}", snap.weekday, snap.month_day)
                } else {
                    format!("{} {}", snap.weekday, snap.day)
                },
                level: None,
                dim: false,
                art: Art::Plain,
            },
            Live::Cpu => load(snap.cpu, "CPU", &snap.cpu_was),
            Live::Ram => load(snap.ram, "RAM", &snap.ram_was),
            Live::Gpu => load(snap.gpu, "GPU", &snap.gpu_was),
            Live::Volume => {
                let state = self.current_volume();
                let muted = state.is_some_and(|(_, m)| m);
                let caption = match (muted, dial) {
                    (true, _) => "MUTED",
                    (false, true) => "VOLUME",
                    (false, false) => "VOL",
                };
                reading(state.map(|(l, _)| l), caption, muted)
            }
            Live::Mic => {
                let state = self.runner.volume().and_then(|v| v.mic_get().ok());
                let muted = state.is_some_and(|(_, m)| m);
                let caption = if muted { "MIC OFF" } else { "MIC" };
                reading(state.map(|(l, _)| l), caption, muted)
            }
            Live::AppVolume => {
                let exe = self.front.as_deref().unwrap_or("");
                let name = app_name(exe);
                let state = self
                    .runner
                    .volume()
                    .filter(|_| !exe.is_empty())
                    .and_then(|v| v.app_get(exe).ok().flatten());
                let muted = state.is_some_and(|(_, m)| m);
                let caption = if muted { "MUTED".to_owned() } else { name };
                reading(state.map(|(l, _)| l), &caption, muted)
            }
            Live::NowPlaying => match &snap.media {
                Some(m) => View::Playing {
                    title: m.title.clone(),
                    artist: m.artist.clone(),
                    cover: m.cover.clone(),
                    playing: m.playing,
                    track: m.track,
                },
                None => View::Reading {
                    value: "–".into(),
                    caption: "Nothing playing".into(),
                    level: None,
                    dim: true,
                    art: Art::Plain,
                },
            },
        }
    }

    /// Draw `key` as it should look now: its message, live reading or face.
    fn draw_key(&self, a: &mut Attached, key: u8) -> anyhow::Result<()> {
        if self.saver.is_some() {
            // Drawn afresh when the screensaver ends.
            return Ok(());
        }
        a.anims.retain(|x| x.at != AnimAt::Key(key));
        let p = self.profile();
        // Before anything a program put there: it mustn't cover what's being allowed.
        if let Some(asked) = &self.allowing[key as usize]
            && let Some(face) = self.renderer.asked_face(a.key_size(), &asked.what)
        {
            a.shown[key as usize] = None;
            return self.send_key(a, key, &DynamicImage::ImageRgb8(face));
        }
        if let Some(m) = &self.messages[key as usize] {
            let face =
                self.renderer
                    .key_face(a.key_size(), m.color, None, Some(&m.text), DEFAULT_FG);
            a.shown[key as usize] = None;
            self.send_key(a, key, &DynamicImage::ImageRgb8(face))?;
            return Ok(());
        }
        if self.asking[key as usize].is_some() {
            let text = crate::i18n::tr("Press again");
            let face =
                self.renderer
                    .key_face(a.key_size(), ASKING_COLOR, None, Some(&text), DEFAULT_FG);
            a.shown[key as usize] = None;
            self.send_key(a, key, &DynamicImage::ImageRgb8(face))?;
            return Ok(());
        }
        if self.marks[key as usize].is_some() {
            return self.draw_marked_key(a, key);
        }
        if p.key(key).is_some_and(|k| k.plugin.is_some())
            && let Some(face) = self.deck.key_face(&self.renderer, imaging::KEY, key)
        {
            a.shown[key as usize] = None;
            self.send_key(a, key, &DynamicImage::ImageRgb8(face))?;
            return Ok(());
        }
        let state = KeyState {
            toggled: self.is_toggled(key),
            look: self.looks[key as usize],
            dot: self.dots[key as usize],
        };
        let scene = a.keys_anim.as_ref().and_then(|ka| ka.scene.clone());
        if let Some(tiles) = scene {
            let faces = if on_scene(p, key, state) && self.sound_view(key).is_none() {
                Some(self.scene_faces(&tiles, p, key, state, a.key_size())?)
            } else {
                None
            };
            if let Some(ka) = &mut a.keys_anim {
                for (i, f) in ka.frames.iter_mut().enumerate() {
                    f.0[key as usize] = faces.as_ref().map(|v| v[i].clone()).unwrap_or_default();
                }
                if faces.is_some() {
                    let jpeg = ka.frames[ka.frame].0[key as usize].clone();
                    a.shown[key as usize] = None;
                    return a.key_jpeg(key, &jpeg);
                }
            }
        }
        match p.key(key).and_then(|k| k.show) {
            Some(kind) => self.draw_live_key(a, key, &self.view(kind, false, Some(key))),
            None if let Some(view) = self.sound_view(key) => self.draw_live_key(a, key, &view),
            None => {
                let frames = key_faces(&self.renderer, p, key, state, None, a.key_size())?;
                self.show_frames(a, AnimAt::Key(key), frames)
            }
        }
    }

    /// Draw `key` as it is, held still, with a mark on it: what it did last didn't work.
    fn draw_marked_key(&self, a: &mut Attached, key: u8) -> anyhow::Result<()> {
        let p = self.profile();
        let plugin = p.key(key).is_some_and(|k| k.plugin.is_some());
        let plugin = plugin.then(|| self.deck.key_face(&self.renderer, imaging::KEY, key));
        let mut face = match (plugin.flatten(), p.key(key).and_then(|k| k.show)) {
            (Some(face), _) => face,
            (None, Some(kind)) => {
                let view = self.view(kind, false, Some(key));
                live_key_face(&self.renderer, p, key, a.key_size(), &view)
            }
            (None, None) => {
                let state = KeyState {
                    toggled: self.is_toggled(key),
                    look: self.looks[key as usize],
                    dot: None,
                };
                key_faces(&self.renderer, p, key, state, None, a.key_size())?
                    .swap_remove(0)
                    .0
                    .to_rgb8()
            }
        };
        crate::render::draw_trouble(&mut face);
        a.shown[key as usize] = None;
        self.send_key(a, key, &DynamicImage::ImageRgb8(face))
    }

    /// The dial's screen as the plugin action on it draws it.
    fn draw_plugin_dial(&self, a: &mut Attached) -> anyhow::Result<()> {
        if self.saver.is_some() {
            return Ok(());
        }
        let img = self
            .deck
            .dial_screen(&self.renderer, imaging::DIAL_SCREEN)
            .unwrap_or_else(|| RgbImage::new(imaging::DIAL_SCREEN.0, imaging::DIAL_SCREEN.1));
        self.send_dial(a, &DynamicImage::ImageRgb8(img))
    }

    /// The dial's screen with its menu.
    fn draw_menu(&self, a: &mut Attached) -> anyhow::Result<()> {
        if self.saver.is_some() {
            return Ok(());
        }
        let p = self.profile();
        let at = self.menu_at.min(p.dial.menu.len().saturating_sub(1));
        let pressed = self.menu_pressed.is_some();
        let img = menu_at(&self.renderer, p, a.dial_size(), at, pressed);
        self.send_dial(a, &DynamicImage::ImageRgb8(img))
    }

    /// Draw the menu again on every dial.
    fn redraw_menu(&mut self) {
        self.redraw(Model::DialEncoder, "drawing the menu", Self::draw_menu);
    }

    /// Go through the dial's menu, or do what its line on show does.
    fn menu(&mut self, what: MenuDo) -> anyhow::Result<()> {
        let menu = &self.profile().dial.menu;
        let n = menu.len();
        if n == 0 {
            return Ok(());
        }
        let at = self.menu_at.min(n - 1);
        match what {
            MenuDo::Next | MenuDo::Previous => {
                self.menu_at = menu_step(at, n, what == MenuDo::Next);
                self.menu_pressed = None;
                self.menu_changed = true;
                Ok(())
            }
            MenuDo::Run => {
                let action = menu[at].action.clone();
                self.menu_pressed = Some(Instant::now());
                self.menu_changed = true;
                let before = self.started;
                if let Some(Started::Press(c, _)) = before {
                    self.started = Some(Started::Press(c, Some(at)));
                }
                let done = action.map_or(Ok(()), |a| self.try_act(&a));
                self.started = before;
                done
            }
        }
    }

    /// Go on to the next thing the knob at `pos`, or the dial, turns: its light or the screen
    /// changes with it, and the computer's screen names it.
    fn next_job(&mut self, pos: Option<KnobPos>) {
        let p = &mut self.cfg.profiles[self.active];
        if !p.next_job(pos) {
            return;
        }
        let (label, turn) = match pos {
            Some(pos) => match p.knobs.get(&pos) {
                Some(k) => (&k.label, &k.turn),
                None => return,
            },
            None => (&p.dial.label, &p.dial.turn),
        };
        let title = match label.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
            Some(l) => l.to_owned(),
            None => (turn.as_ref())
                .and_then(|t| action_word(&t.action(true)))
                .map_or_else(
                    || "\u{2013}".to_owned(),
                    |w| crate::i18n::tr(w).into_owned(),
                ),
        };
        if self.cfg.notices != Notices::Off {
            crate::notice::show(Notice {
                title,
                ..Notice::default()
            });
        }
        if pos.is_some() {
            self.redraw(Model::Knob3, "lighting the knobs", Self::setup);
        } else {
            self.want_live();
            self.redraw(Model::DialEncoder, "drawing the dial", Self::setup);
        }
    }

    /// Draw the menu if it changed, and put out a line that was pressed.
    fn tick_menu(&mut self) {
        if self.menu_pressed.is_some_and(|t| t.elapsed() >= MENU_LIT) {
            self.menu_pressed = None;
            self.menu_changed = true;
        }
        let changed = std::mem::take(&mut self.menu_changed);
        let dial = &self.profile().dial;
        if changed && dial.plugin.is_none() && !dial.menu.is_empty() {
            self.redraw_menu();
        }
    }

    /// Switch profile as a plugin asked: to one that came with it, or back to the profile that
    /// was on before.
    fn plugin_switch(&mut self, s: crate::plugins::deck::Switch) {
        let now = self.profile().name.clone();
        let to = match s.profile {
            Some(want) => {
                let same = |p: &&Profile| p.name.eq_ignore_ascii_case(&want);
                let Some(to) = self.cfg.profiles.iter().find(same).map(|p| p.name.clone()) else {
                    log!(
                        "plugins: no profile {want:?} to switch to: add the plugin's profiles in Settings, under Plugins"
                    );
                    return;
                };
                if to != now {
                    // From one of its profiles to another: back still means where it began.
                    let from = match self.by_plugin.take() {
                        Some((from, chosen)) if chosen == now => from,
                        _ => now,
                    };
                    self.by_plugin = Some((from, to.clone()));
                }
                to
            }
            // Only from where the plugin went: a profile picked since stays.
            None => match self.by_plugin.take() {
                Some((from, chosen)) if chosen == now => from,
                _ => return,
            },
        };
        self.switch_profile(&to);
        if let Some(page) = s.page
            && page < self.profile().page_count()
        {
            self.show_page(page);
        }
    }

    /// Draw again what plugins changed.
    fn redraw_places(&mut self, places: &[Place]) {
        for place in places {
            match place {
                Place::Key(k) => self.redraw_key(*k),
                Place::Dial if self.profile().dial.plugin.is_some() => {
                    self.redraw(
                        Model::DialEncoder,
                        "drawing the dial",
                        Self::draw_plugin_dial,
                    );
                }
                _ => {}
            }
        }
    }

    /// Draw `key` again on every keypad.
    fn redraw_key(&mut self, key: u8) {
        let what = format!("drawing key {key}");
        self.redraw(Model::Keypad15, &what, |s, a| s.draw_key(a, key));
    }

    /// Take down messages whose time is up.
    fn expire_messages(&mut self) {
        let now = Instant::now();
        for key in 0..15u8 {
            let due = self.messages[key as usize]
                .as_ref()
                .and_then(|m| m.until)
                .is_some_and(|u| now >= u);
            if due {
                self.messages[key as usize] = None;
                self.redraw_key(key);
            }
        }
    }

    /// Start, stop or move the local API to match the config.
    fn sync_api(&mut self, commands: &Sender<Command>) {
        let want = self.cfg.api_port();
        let open = self.cfg.api.enabled;
        let has = self.api.as_ref().filter(|s| s.open == open);
        if (has.map(|s| s.port) == want && (want.is_some() || self.api.is_none()))
            || (self.api_failed)
                .is_some_and(|(port, again)| Some(port) == want && Instant::now() < again)
        {
            return;
        }
        if self.api.take().is_some() {
            log!("local API stopped");
        }
        let Some(port) = want else {
            return;
        };
        match api::start(port, open, &self.config_path, commands.clone()) {
            Ok(server) => {
                let whom = if open { "" } else { ", for Claude Code only" };
                log!("local API on 127.0.0.1:{port}{whom}");
                self.api = Some(server);
                self.api_failed = None;
            }
            Err(e) => {
                if self.api_failed.is_none_or(|(p, _)| p != port) {
                    log!("local API: {e:#}; will try again");
                }
                self.api_failed = Some((port, Instant::now() + API_AGAIN));
            }
        }
    }

    fn has_plugin(&self, place: Place) -> bool {
        let p = self.profile();
        match place {
            Place::Key(k) => p.key(k).is_some_and(|k| k.plugin.is_some()),
            Place::Dial => p.dial.plugin.is_some(),
            Place::Knob(pos) => p.knobs.get(&pos).is_some_and(|k| k.plugin.is_some()),
        }
    }

    fn status_json(&self) -> Json {
        let messages: Vec<Json> = self
            .messages
            .iter()
            .enumerate()
            .filter_map(|(k, m)| Some(json!({ "key": k, "text": m.as_ref()?.text })))
            .collect();
        json!({
            "profile": self.profile().name,
            "profiles": self.cfg.profiles.iter().map(|p| &p.name).collect::<Vec<_>>(),
            "home_profile": self.cfg.profiles[self.home].name,
            "app_in_front": self.app,
            "follow_apps": self.follow,
            "pinned": self.pinned,
            "why": self.why(),
            "last_problem": self.trouble.as_ref().map(|(why, _)| why),
            "modules": self.mods.iter().filter(|a| !a.module.is_page()).map(|a| json!({
                "model": a.module.model.name(),
                "serial": a.module.serial,
            })).collect::<Vec<_>>(),
            "messages": messages,
            "claude": self.cfg.claude.enabled.then(|| self.claude.json()),
            "config_error": self.config_error,
        })
    }

    /// Do what the local API asked.
    fn answer(&mut self, call: Call) -> Answer {
        match call {
            Call::Claude(_) | Call::ClaudeAnswer(_) if !self.cfg.claude.enabled => {
                Err("Claude Code isn't connected in MisterHUB's Settings".into())
            }
            Call::Claude(news) => {
                let answers = self.cfg.answers_claude();
                let wait = self.claude.take(*news, answers, Instant::now());
                if !self.asleep {
                    self.refresh_live(false);
                }
                Ok(json!({ "wait": wait }))
            }
            Call::ClaudeAnswer(id) => Ok(match self.claude.answer_for(id, Instant::now()) {
                Ok(None) => json!({ "waiting": true }),
                Ok(allow) => json!({ "allow": allow }),
                Err(()) => json!({ "waiting": false }),
            }),
            Call::Status => Ok(self.status_json()),
            Call::Profile(name) => {
                if self.cfg.index_of(&name).is_none() {
                    let names: Vec<&str> =
                        self.cfg.profiles.iter().map(|p| p.name.as_str()).collect();
                    return Err(format!(
                        "no profile {name:?}; there are: {}",
                        names.join(", ")
                    ));
                }
                self.switch_profile(&name);
                Ok(self.status_json())
            }
            Call::Follow(on) => {
                self.set_follow(on);
                Ok(self.status_json())
            }
            Call::Press { control, how } => {
                let b = Binding::of(self.profile(), control);
                let action = match how {
                    How::Press => b.press,
                    How::Hold => b.hold,
                    How::Double => b.double,
                }
                .cloned();
                // A program can't say yes to Claude, which could be the one asking.
                if action == Some(Action::Claude(ClaudeDo::Allow)) {
                    return Err("only a press on the hub allows what Claude asks".into());
                }
                let place = match control {
                    Pressable::Key(k) => Place::Key(k),
                    Pressable::Dial => Place::Dial,
                    Pressable::Knob(pos) => Place::Knob(pos),
                    Pressable::Sound | Pressable::Macro => {
                        return Err("that isn't on the hub".into());
                    }
                };
                if how == How::Press && self.has_plugin(place) {
                    self.stop_macro(control);
                    let mut redraw = self.deck.press(place, true);
                    redraw.extend(self.deck.press(place, false));
                    self.redraw_places(&redraw);
                    return Ok(json!({ "ran": "the plugin action" }));
                }
                // As on the hub: pressed again while its macro runs, it stops that.
                if how == How::Press && self.stop_macro(control) {
                    return Ok(json!({ "stopped": "the macro" }));
                }
                let Some(action) = action else {
                    let what = match how {
                        How::Press => "press",
                        How::Hold => "hold",
                        How::Double => "double-press",
                    };
                    let name = match control {
                        Pressable::Key(k) => format!("key:{k}"),
                        Pressable::Dial => "dial".to_owned(),
                        Pressable::Sound => "sound".to_owned(),
                        Pressable::Macro => "macro".to_owned(),
                        Pressable::Knob(pos) => {
                            format!("knob:{}", format!("{pos:?}").to_lowercase())
                        }
                    };
                    return Err(format!(
                        "{name} has no {what} action in profile {:?}",
                        self.profile().name
                    ));
                };
                self.acting = Some(control);
                self.started = Some(Started::Press(control, None));
                let done = self.try_act(&action);
                self.acting = None;
                self.started = None;
                done.map_err(|e| format!("{e:#}"))?;
                Ok(json!({ "ran": format!("{action:?}") }))
            }
            Call::Run(action) => {
                self.cfg.check(&action)?;
                self.try_act(&action).map_err(|e| format!("{e:#}"))?;
                Ok(json!({ "ran": format!("{action:?}") }))
            }
            Call::Stop => Ok(json!({ "stopped": self.stop_macros(|_| true) })),
            Call::Message(m) => {
                let shown = m.text.is_some();
                self.messages[m.key as usize] = m.text.map(|text| KeyMessage {
                    text,
                    color: m.color.unwrap_or(MESSAGE_COLOR),
                    until: (m.seconds > 0)
                        .then(|| Instant::now() + Duration::from_secs(m.seconds.into())),
                });
                self.redraw_key(m.key);
                Ok(json!({ "shown": shown }))
            }
        }
    }

    fn draw_live_key(&self, a: &mut Attached, key: u8, view: &View) -> anyhow::Result<()> {
        let img = live_key_face(&self.renderer, self.profile(), key, a.key_size(), view);
        let img = DynamicImage::ImageRgb8(img);
        self.send_key(a, key, &img)?;
        a.shown[key as usize] = Some(view.signature());
        Ok(())
    }

    fn draw_dial(&self, a: &mut Attached, view: &View) -> anyhow::Result<()> {
        let img = live_dial_face(&self.renderer, self.profile(), a.dial_size(), view);
        self.send_dial(a, &DynamicImage::ImageRgb8(img))?;
        a.shown_dial = Some(view.signature());
        Ok(())
    }

    /// A key or dial picture turned to read upright the way the hub sits. Standing up, the hub
    /// is a quarter turn anticlockwise from lying flat, so its pictures turn clockwise.
    fn upright(&self, img: &DynamicImage) -> DynamicImage {
        match self.cfg.orientation {
            Orientation::Horizontal => img.clone(),
            Orientation::Vertical => img.rotate90(),
        }
    }

    /// The keypad's whole-screen picture, upright: standing up, the screen is tall, so the
    /// picture is fitted to a tall shape before it's turned.
    fn upright_screen(&self, img: &DynamicImage) -> DynamicImage {
        let (w, h) = imaging::KEYPAD_SCREEN;
        match self.cfg.orientation {
            Orientation::Horizontal => img.clone(),
            Orientation::Vertical => self.upright(&img.resize_to_fill(h, w, FilterType::Lanczos3)),
        }
    }

    fn send_key(&self, a: &mut Attached, key: u8, img: &DynamicImage) -> anyhow::Result<()> {
        if let Some(rgb) = solid(img)
            && a.key_color(key, rgb)
        {
            return Ok(());
        }
        a.key_jpeg(key, &self.jpeg(img, a.key_size())?)
    }

    fn send_dial(&self, a: &mut Attached, img: &DynamicImage) -> anyhow::Result<()> {
        if let Some(rgb) = solid(img)
            && a.screen_color(rgb)
        {
            return Ok(());
        }
        a.screen_jpeg(&self.jpeg(img, a.dial_size())?)
    }

    /// A key or dial picture as the module takes it: square, upright, JPEG.
    fn jpeg(&self, img: &DynamicImage, size: (u32, u32)) -> anyhow::Result<Vec<u8>> {
        jpeg_for(self.cfg.orientation, img, size)
    }

    /// Show the first of `frames` at `at`; when there are more, play them.
    fn show_frames(
        &self,
        a: &mut Attached,
        at: AnimAt,
        frames: Vec<(DynamicImage, Duration)>,
    ) -> anyhow::Result<()> {
        let size = match at {
            AnimAt::Key(_) => a.key_size(),
            AnimAt::Dial => a.dial_size(),
        };
        let mut ready = Vec::with_capacity(frames.len());
        for (img, delay) in &frames {
            ready.push((self.jpeg(img, size)?, *delay));
        }
        let Some((first, delay)) = ready.first() else {
            return Ok(());
        };
        match at {
            AnimAt::Key(k) => a.key_jpeg(k, first)?,
            AnimAt::Dial => a.screen_jpeg(first)?,
        }
        if ready.len() > 1 {
            // The frames after aren't kept track of.
            match at {
                AnimAt::Key(k) => a.drawn.keys[k as usize] = None,
                AnimAt::Dial => a.drawn.screen = None,
            }
            a.anims.push(Anim {
                at,
                due: Instant::now() + *delay,
                frames: ready,
                frame: 0,
            });
        }
        Ok(())
    }

    /// Start the screensaver when the hub has been left alone long enough, and keep its clock
    /// right while it's on.
    fn tick_saver(&mut self) {
        let Some(s) = self.cfg.screensaver.clone() else {
            if self.saver.is_some() {
                self.end_saver();
            }
            return;
        };
        let has_screens = self
            .mods
            .iter()
            .filter(|a| !a.module.is_page())
            .any(|a| matches!(a.module.model, Model::Keypad15 | Model::DialEncoder));
        let clock = self.live.get().time.clone();
        let redraw = match &self.saver {
            None if has_screens && self.touched.elapsed() >= s.after() => {
                log!(
                    "screensaver: {} after {} min untouched",
                    format!("{:?}", s.show).to_lowercase(),
                    s.after
                );
                true
            }
            Some(drawn) => s.show == SaverShow::Clock && *drawn != clock,
            None => false,
        };
        if !redraw {
            return;
        }
        // Only the clock is drawn again; the lights stay as they were set.
        let lights = self.saver.is_none();
        self.saver = Some(clock);
        let mut mods = std::mem::take(&mut self.mods);
        mods.retain_mut(|a| match a.module.model {
            Model::Keypad15 | Model::DialEncoder => {
                let drawn = self.draw_saver(a, &s);
                self.kept(a, "screensaver", drawn)
            }
            Model::Base | Model::Knob3 | Model::Slider5 if lights => {
                if let Err(e) = self.draw_saver_lights(a) {
                    log!("screensaver on {}: {e:#}", a.label());
                }
                true
            }
            _ => true,
        });
        self.mods = mods;
    }

    fn end_saver(&mut self) {
        self.saver = None;
        log!("screensaver: off");
        self.setup_all();
    }

    /// The LEDs' brightness while the screensaver dims the screens or puts them out: the
    /// lights follow. None when it shows a clock or a picture, or isn't on.
    fn saver_lights(&self) -> Option<u8> {
        self.saver.as_ref()?;
        let s = self.cfg.screensaver.as_ref()?;
        match s.show {
            SaverShow::Off => Some(0),
            SaverShow::Dim => Some(s.brightness.unwrap_or(10)),
            SaverShow::Clock | SaverShow::Picture => None,
        }
    }

    /// Dim an LED module's lights, or put them out, for the screensaver. Setting the module up
    /// again when it ends puts them back.
    fn draw_saver_lights(&self, a: &mut Attached) -> anyhow::Result<()> {
        let Some(level) = self.saver_lights() else {
            return Ok(());
        };
        // A status light comes back at the first check after.
        a.status = None;
        if level == 0 || self.lights == LightSwitch::Off {
            return a.go_dark();
        }
        a.remember_leds();
        a.drawn.leds = None;
        let all = if a.module.model == Model::Base {
            0
        } else {
            ALL_LEDS
        };
        // As dim as the screens, or dimmer if the lights were set dimmer still.
        let set = self.lights.scale(
            self.cfg
                .light(self.profile(), led_module(a.module.model))
                .brightness
                .unwrap_or(100),
        );
        a.module.set_led_brightness(all, level.min(set))?;
        Ok(())
    }

    /// Show the screensaver on a keypad or dial.
    fn draw_saver(&self, a: &mut Attached, s: &Screensaver) -> anyhow::Result<()> {
        a.anims.clear();
        a.keys_anim = None;
        a.shown = Default::default();
        a.shown_dial = None;
        // The screensaver draws across the keys without keeping track.
        a.forget_drawn();
        let level = match s.show {
            SaverShow::Off => Some(0),
            SaverShow::Dim => Some(s.brightness.unwrap_or(10)),
            SaverShow::Clock | SaverShow::Picture => s.brightness,
        };
        if let Some(l) = level {
            a.set_backlight(l)?;
        }
        let keypad = a.module.model == Model::Keypad15;
        match s.show {
            SaverShow::Clock => {
                let snap = self.live.get();
                if keypad {
                    let face = Face {
                        label: Some(&snap.time),
                        size: Some(120),
                        ..Face::plain(Color([0, 0, 0]), DEFAULT_FG)
                    };
                    let all = self.renderer.face(self.key_grid(), &face);
                    self.send_across_keys(a, &DynamicImage::ImageRgb8(all))?;
                } else {
                    let view = View::Reading {
                        value: snap.time.clone(),
                        caption: format!("{}, {}", snap.weekday, snap.month_day),
                        level: None,
                        dim: false,
                        art: Art::Plain,
                    };
                    let img = self.renderer.live_screen(imaging::DIAL_SCREEN, &view);
                    self.send_dial(a, &DynamicImage::ImageRgb8(img))?;
                }
            }
            SaverShow::Picture => {
                let Some(path) = &s.image else {
                    return Ok(());
                };
                let size = if keypad {
                    self.key_grid()
                } else {
                    imaging::DIAL_SCREEN
                };
                // Black without it.
                let picture = usable(path, load_picture(path, size))
                    .unwrap_or_else(|| Picture::Still(DynamicImage::new_rgb8(size.0, size.1)));
                let frames = picture.frames();
                if keypad {
                    self.play_across_keys(a, &frames)?;
                } else {
                    self.show_frames(a, AnimAt::Dial, frames)?;
                }
            }
            SaverShow::Off | SaverShow::Dim => {}
        }
        Ok(())
    }

    /// The keys side by side, as the hub sits: 5 by 3 lying flat, 3 by 5 standing up.
    fn key_grid(&self) -> (u32, u32) {
        let (k, _) = imaging::KEY;
        match self.cfg.orientation {
            Orientation::Horizontal => (5 * k, 3 * k),
            Orientation::Vertical => (3 * k, 5 * k),
        }
    }

    /// Show `img` cut up across the keys.
    fn send_across_keys(&self, a: &Attached, img: &DynamicImage) -> anyhow::Result<()> {
        for (key, jpeg) in self.key_tiles(img)?.iter().enumerate() {
            a.module.show_key_jpeg(key as u8, jpeg)?;
        }
        Ok(())
    }

    /// `img`, filling [`Self::key_grid`], cut into each key's picture, ready to send.
    fn key_tiles(&self, img: &DynamicImage) -> anyhow::Result<Vec<Vec<u8>>> {
        self.cut(img)
            .iter()
            .map(|tile| self.jpeg(tile, imaging::KEY))
            .collect()
    }

    /// `img`, filling [`Self::key_grid`], cut into each key's part, by key.
    fn cut(&self, img: &DynamicImage) -> Vec<DynamicImage> {
        let (k, _) = imaging::KEY;
        let (w, h) = self.key_grid();
        let img = img.resize_to_fill(w, h, FilterType::Triangle);
        (0..15u8)
            .map(|key| {
                let (x, y) = scene_place(self.cfg.orientation, key);
                img.crop_imm(x * k, y * k, k, k)
            })
            .collect()
    }

    /// The key scene at `path`, cut up for the keys: kept from the last time when it's the
    /// same, so turning a page doesn't load it again. A long one is thinned to [`KEYS_FRAMES`]
    /// frames, as the screensaver's is, but each shows as long as the picture says, down to
    /// [`SCENE_FRAME`]: at the screensaver's pace a scene looked choppy, and sending a frame's
    /// keys took 8 ms on the hub.
    fn scene_tiles(&self, path: &Path) -> anyhow::Result<Arc<SceneTiles>> {
        let grid = self.key_grid();
        let mut kept = self.scene.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = kept.as_ref()
            && t.path == path
            && t.grid == grid
        {
            return Ok(t.clone());
        }
        let started = Instant::now();
        let frames = match load_picture(path, grid)? {
            Picture::Still(img) => vec![(img, STILL)],
            Picture::Moving(frames) => frames,
        };
        let step = frames.len().div_ceil(KEYS_FRAMES).max(1);
        let frames: Vec<(Vec<DynamicImage>, Duration)> = frames
            .chunks(step)
            .map(|run| {
                let delay: Duration = run.iter().map(|(_, d)| *d).sum();
                (self.cut(&run[0].0), delay.max(SCENE_FRAME))
            })
            .collect();
        anyhow::ensure!(!frames.is_empty(), "it has no pictures in it");
        log!(
            "key scene {}: {} frame(s), cut up in {} ms",
            path.display(),
            frames.len(),
            started.elapsed().as_millis()
        );
        let tiles = Arc::new(SceneTiles {
            path: path.to_owned(),
            grid,
            frames,
        });
        *kept = Some(tiles.clone());
        Ok(tiles)
    }

    /// `key`'s face over its part of each of the scene's frames, ready to send. Drawn on as
    /// many threads as the PC has cores, as a moving scene has many frames.
    fn scene_faces(
        &self,
        tiles: &SceneTiles,
        p: &Profile,
        key: u8,
        state: KeyState,
        size: (u32, u32),
    ) -> anyhow::Result<Vec<Vec<u8>>> {
        // Only what the threads need: the service itself stays on this one.
        let (renderer, orientation) = (&self.renderer, self.cfg.orientation);
        let one = |tile: &DynamicImage| -> anyhow::Result<Vec<u8>> {
            let mut f = key_faces(renderer, p, key, state, Some(tile), size)?;
            jpeg_for(orientation, &f.swap_remove(0).0, size)
        };
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let per = tiles.frames.len().div_ceil(threads).max(1);
        std::thread::scope(|s| {
            let parts: Vec<_> = tiles
                .frames
                .chunks(per)
                .map(|run| {
                    s.spawn(move || {
                        run.iter()
                            .map(|(t, _)| one(&t[key as usize]))
                            .collect::<anyhow::Result<Vec<_>>>()
                    })
                })
                .collect();
            let mut out = Vec::new();
            for part in parts {
                out.extend(
                    part.join()
                        .map_err(|_| anyhow::anyhow!("drawing the key scene failed"))??,
                );
            }
            Ok(out)
        })
    }

    /// Show a picture across the keys and, when it moves, play it there. A long one is thinned
    /// to [`KEYS_FRAMES`] frames, each shown at least [`KEYS_FRAME`].
    fn play_across_keys(
        &self,
        a: &mut Attached,
        frames: &[(DynamicImage, Duration)],
    ) -> anyhow::Result<()> {
        let step = frames.len().div_ceil(KEYS_FRAMES).max(1);
        let mut ready: Vec<(Vec<Vec<u8>>, Duration)> = Vec::new();
        for run in frames.chunks(step) {
            let delay: Duration = run.iter().map(|(_, d)| *d).sum();
            ready.push((self.key_tiles(&run[0].0)?, delay.max(KEYS_FRAME)));
        }
        let Some((first, delay)) = ready.first() else {
            return Ok(());
        };
        for (key, jpeg) in first.iter().enumerate() {
            a.module.show_key_jpeg(key as u8, jpeg)?;
        }
        if ready.len() > 1 {
            a.keys_anim = Some(KeysAnim {
                due: Instant::now() + *delay,
                frames: ready,
                frame: 0,
                timed: false,
                scene: None,
                pace: Pace::default(),
            });
        }
        Ok(())
    }

    /// Show the next frame of each animation that's due. A module that won't take one is let
    /// go, to be set up afresh.
    fn tick_anims(&mut self) {
        let now = Instant::now();
        let mut mods = std::mem::take(&mut self.mods);
        mods.retain_mut(|a| {
            let result = self.next_frames(a, now);
            self.kept(a, "animating", result)
        });
        self.mods = mods;
    }

    /// The next frame of each of `a`'s animations that's due by `now`.
    fn next_frames(&self, a: &mut Attached, now: Instant) -> anyhow::Result<()> {
        for anim in &mut a.anims {
            if now < anim.due {
                continue;
            }
            // A message is on the key: wait under it.
            if let AnimAt::Key(k) = anim.at
                && self.is_covered(k)
            {
                anim.due = now + Duration::from_millis(200);
                continue;
            }
            anim.frame = (anim.frame + 1) % anim.frames.len();
            let (jpeg, delay) = &anim.frames[anim.frame];
            match anim.at {
                AnimAt::Key(k) => a.module.show_key_jpeg(k, jpeg)?,
                AnimAt::Dial => a.module.show_screen_jpeg(jpeg)?,
            }
            // Keep time, unless the hub fell far behind.
            anim.due = if now.duration_since(anim.due) > *delay {
                now + *delay
            } else {
                anim.due + *delay
            };
        }
        if let Some(ka) = &mut a.keys_anim
            && now >= ka.due
        {
            let before = ka.frame;
            ka.frame = (ka.frame + 1) % ka.frames.len();
            let started = Instant::now();
            let late = now.duration_since(ka.due);
            let mut sent = 0;
            for key in 0..15 {
                // Only the keys whose part of the picture changed; for a scene, not those
                // it doesn't cover or that show a message.
                let jpeg = &ka.frames[ka.frame].0[key];
                if jpeg.is_empty() || (ka.scene.is_some() && self.is_covered(key as u8)) {
                    continue;
                }
                if *jpeg != ka.frames[before].0[key] {
                    sent += 1;
                    a.drawn.keys[key] = None;
                    a.module.show_key_jpeg(key as u8, jpeg)?;
                }
            }
            let what = if ka.scene.is_some() {
                "key scene"
            } else {
                "screensaver"
            };
            if !ka.timed && sent > 0 {
                ka.timed = true;
                log!(
                    "{what}: {sent} keys took {} ms",
                    started.elapsed().as_millis()
                );
            }
            let pace = &mut ka.pace;
            let since = *pace.since.get_or_insert(started);
            pace.frames += 1;
            pace.late = pace.late.max(late);
            pace.send = pace.send.max(started.elapsed());
            if !pace.told && since.elapsed() >= PACE_CHECK {
                pace.told = true;
                let wanted: Duration = ka.frames.iter().map(|f| f.1).sum();
                let secs = since.elapsed().as_secs_f32();
                log!(
                    "{what}: {:.1} frames a second over {secs:.0} s (the picture asks for {:.1}); latest frame {} ms late, slowest sent in {} ms",
                    pace.frames as f32 / secs,
                    ka.frames.len() as f32 / wanted.as_secs_f32().max(0.001),
                    pace.late.as_millis(),
                    pace.send.as_millis()
                );
            }
            // Keep time, unless the hub fell behind: then skip ahead rather than queue up.
            let delay = ka.frames[ka.frame].1;
            let after = Instant::now();
            ka.due = if after.duration_since(ka.due) > delay {
                after + delay
            } else {
                ka.due + delay
            };
        }
        Ok(())
    }

    /// Whether it can be told if `w` holds.
    fn known(&self, w: &When) -> Known {
        let live = || self.live.get();
        let (known, else_) = match w {
            When::Home(h) => (
                crate::home_assistant::now(&h.entity).is_some_and(|n| !n.is_unknown()),
                Known::No,
            ),
            When::App(_) => (!self.window.0.is_empty(), Known::No),
            When::CpuOver(_) => (crate::live::enough(&live().cpu_was), Known::No),
            When::RamOver(_) => (crate::live::enough(&live().ram_was), Known::No),
            When::GpuOver(_) => (crate::live::enough(&live().gpu_was), Known::No),
            When::CpuTempOver(_) => (crate::temps::now().cpu.is_some(), Known::No),
            When::GpuTempOver(_) => (crate::temps::now().gpu.is_some(), Known::No),
            When::BatteryUnder(_) => (live().battery.is_some(), Known::No),
            When::Playing => (live().media.is_some(), Known::NotNow),
            When::ObsRecording | When::ObsStreaming => (crate::obs::connected(), Known::NotNow),
            When::StreamlabsRecording | When::StreamlabsStreaming => {
                (crate::streamlabs::connected(), Known::NotNow)
            }
            When::DiscordMuted | When::DiscordDeafened | When::DiscordInVoice => {
                (crate::discord::connected(), Known::NotNow)
            }
            // Nor while one device takes over from another.
            When::Muted => (self.current_volume().is_some(), Known::NotNow),
            When::MicMuted => {
                let mic = self.runner.volume().and_then(|v| v.mic_get().ok());
                (mic.is_some(), Known::NotNow)
            }
            _ => (true, Known::Yes),
        };
        if known { Known::Yes } else { else_ }
    }

    /// Whether `w` holds now.
    fn fact(&self, w: &When) -> bool {
        let hot = |t: Option<f32>, over: u8| t.is_some_and(|t| t > f32::from(over));
        match w {
            When::Always => true,
            When::Locked => crate::power::locked(),
            When::Muted => self.current_volume().is_some_and(|(_, m)| m),
            When::MicMuted => self
                .runner
                .volume()
                .and_then(|v| v.mic_get().ok())
                .is_some_and(|(_, m)| m),
            When::MicInUse => crate::in_use::now(crate::in_use::Device::Microphone),
            When::CameraInUse => crate::in_use::now(crate::in_use::Device::Camera),
            When::Playing => self.live.get().media.as_ref().is_some_and(|m| m.playing),
            When::TimerRunning => self.countdown.ends.is_some(),
            When::TimerDone => self.countdown.just_done(),
            When::ObsRecording => crate::obs::recording(),
            When::ObsStreaming => crate::obs::streaming(),
            When::StreamlabsRecording => crate::streamlabs::recording(),
            When::StreamlabsStreaming => crate::streamlabs::streaming(),
            When::DiscordMuted => crate::discord::muted(),
            When::DiscordDeafened => crate::discord::deafened(),
            When::DiscordInVoice => crate::discord::in_voice(),
            When::Pinned => self.pinned,
            When::ClaudeNeedsYou => self.claude.any(State::NeedsYou),
            When::ClaudeWorking => self.claude.any(State::Working),
            When::ClaudeDone => self.claude.any(State::Done),
            When::Home(h) => crate::home_assistant::holds(&h.entity, h.is.as_deref()),
            When::App(rule) => rule.matches(&self.window.0, &self.window.1),
            When::Time(hours) => hours.has(crate::live::minute()),
            When::CpuOver(n) => crate::live::over(&self.live.get().cpu_was, *n),
            When::RamOver(n) => crate::live::over(&self.live.get().ram_was, *n),
            When::GpuOver(n) => crate::live::over(&self.live.get().gpu_was, *n),
            When::CpuTempOver(n) => hot(crate::temps::now().cpu, *n),
            When::GpuTempOver(n) => hot(crate::temps::now().gpu, *n),
            When::BatteryUnder(n) => {
                let battery = self.live.get().battery;
                battery.is_some_and(|b| !b.charging && b.level < *n)
            }
        }
    }

    /// Look at which app is in front, for looks that go by it. A window that only passes by,
    /// such as the taskbar, doesn't count.
    fn look_in_front(&mut self) {
        let looks = self.profile().keys.iter().flat_map(|k| &k.looks);
        if !(self.whens().chain(looks.map(|l| &l.when))).any(|w| matches!(w, When::App(_))) {
            return;
        }
        if let Some(w) = foreground::current().filter(|w| !w.is_passing() && !w.exe.is_empty()) {
            self.window = (w.exe, w.title);
        }
    }

    /// Which look each key of the active profile has now, by the facts in `facts` (worked out
    /// as needed). The keys whose look changed.
    fn looks_now(
        &self,
        facts: &mut std::collections::HashMap<When, bool>,
    ) -> Vec<(u8, Option<usize>)> {
        let mut changed = Vec::new();
        for k in self.profile().keys.iter().filter(|k| !k.looks.is_empty()) {
            let now = k.look_holding(|w| *facts.entry(w.clone()).or_insert_with(|| self.fact(w)));
            if k.key < 15 && now != self.looks[k.key as usize] {
                changed.push((k.key, now));
            }
        }
        changed
    }

    /// Work out every key's look afresh, before the profile is drawn.
    fn settle_looks(&mut self) {
        self.look_in_front();
        self.looks = [None; 15];
        for (key, look) in self.looks_now(&mut Default::default()) {
            self.looks[key as usize] = look;
        }
        self.open = [false; 15];
        for key in self.open_now() {
            self.open[key as usize] = true;
        }
        self.dots = self.dots_now();
    }

    /// The dot each key of the active profile should have: its app is open, or what it does in
    /// OBS or the like is on. A key with looks or states of its own shows that in its own way.
    fn dots_now(&self) -> [Option<Dot>; 15] {
        let mut dots = [None; 15];
        for k in self.profile().keys.iter().filter(|k| k.key < 15) {
            dots[k.key as usize] = match &k.action {
                _ if k.running.is_some() => self.open[k.key as usize].then_some(Dot::Green),
                Some(Action::Pin(_)) if self.pinned && k.dot != Some(false) => Some(Dot::Green),
                Some(a) if k.dot != Some(false) && k.looks.is_empty() && k.toggle.is_none() => {
                    dot_for(a)
                }
                _ => None,
            };
        }
        dots
    }

    /// The keys of the active profile whose app is open.
    fn open_now(&self) -> Vec<u8> {
        let (keys, apps): (Vec<u8>, Vec<_>) = self
            .profile()
            .keys
            .iter()
            .filter(|k| k.key < 15)
            .filter_map(|k| Some((k.key, crate::apps::named(k.running.as_deref()?))))
            .unzip();
        if keys.is_empty() {
            return keys;
        }
        let open = foreground::open(&apps.iter().collect::<Vec<_>>());
        keys.into_iter()
            .zip(open)
            .filter_map(|(k, o)| o.then_some(k))
            .collect()
    }

    /// What `key` shows while its sound plays: how much longer it goes on, and the key's name.
    /// Keys with a reading, looks or states of their own keep to those.
    fn sound_view(&self, key: u8) -> Option<View> {
        let k = self.profile().key(key)?;
        let Some(Action::Sound(sound)) = &k.action else {
            return None;
        };
        if k.show.is_some() || k.plugin.is_some() || k.toggle.is_some() {
            return None;
        }
        let folder = self.config_path.parent().unwrap_or(Path::new("."));
        let ends = crate::sound::playing(sound, folder)?;
        Some(sound_reading(
            ends,
            k.label.as_deref().unwrap_or(""),
            Instant::now(),
        ))
    }

    /// Light up the keys whose sound plays, put them back once it's over, and hold down the
    /// push-to-talk keys meanwhile.
    fn tick_sounds(&mut self) {
        let talk = crate::sound::talk();
        // Everything the hub holds down goes up when it turns to another profile: not this.
        let dropped = self.talks && !self.runner.is_holding(Pressable::Sound);
        if talk != self.talking || dropped {
            self.runner.let_go(Pressable::Sound);
            self.talks = !talk.is_empty();
            if self.talks
                && let Err(e) = self.runner.hold(Pressable::Sound, &talk.join("+"))
            {
                log!("push to talk: {e:#}");
                self.talks = false;
            }
            self.talking = talk;
        }
        let mut now = [false; 15];
        for key in 0..15u8 {
            now[key as usize] = self.sound_view(key).is_some();
        }
        if now != self.sounding {
            let was = std::mem::replace(&mut self.sounding, now);
            for key in (0..15u8).filter(|&k| was[k as usize] != now[k as usize]) {
                self.redraw_key(key);
            }
        }
    }

    /// Draw the keys whose dot changed. Which apps are open is looked at about once a second.
    fn refresh_dots(&mut self) {
        if self.asleep {
            return;
        }
        if self.open_checked.elapsed() >= Duration::from_secs(1) {
            self.open_checked = Instant::now();
            self.open = [false; 15];
            for key in self.open_now() {
                self.open[key as usize] = true;
            }
        }
        let now = self.dots_now();
        for key in 0..15u8 {
            let dot = now[key as usize];
            if dot != self.dots[key as usize] {
                self.dots[key as usize] = dot;
                self.redraw_key(key);
            }
        }
    }

    /// Show the status lights that apply now, and the profile's lighting where none does.
    fn refresh_status(&mut self) {
        if self.asleep {
            return;
        }
        self.look_in_front();
        let mut facts: std::collections::HashMap<When, bool> = Default::default();
        for (key, look) in self.looks_now(&mut facts) {
            self.looks[key as usize] = look;
            self.redraw_key(key);
        }
        if self.saver_lights().is_some() {
            // The screensaver has the lights dimmed or out.
            return;
        }
        self.status_looks = [None; 3];
        if self.cfg.status_lights.is_empty() && self.mods.iter().all(|a| a.status.is_none()) {
            return;
        }
        let mut holds = |w: &When, this: &Self| -> bool {
            *facts.entry(w.clone()).or_insert_with(|| this.fact(w))
        };
        let lights = |a: &Attached| {
            matches!(a.module.model, Model::Base | Model::Knob3 | Model::Slider5)
                .then(|| led_module(a.module.model))
        };
        // The hub on a screen has every light, whatever is plugged in.
        let paged = self.mods.iter().any(|a| a.module.is_page());
        let mut looks = [None; 3];
        for module in LedModule::ALL {
            if !paged && !self.mods.iter().any(|a| lights(a) == Some(module)) {
                continue;
            }
            let look = self
                .cfg
                .status_lights
                .iter()
                .filter(|_| self.lights != LightSwitch::Off)
                .filter(|s| s.lights.covers(module))
                .find(|s| holds(&s.when, self))
                .map(|s| StatusLook {
                    effect: s.effect.unwrap_or(LedEffect::Static),
                    color: s.color,
                    brightness: match s.brightness {
                        Some(Level::Fixed(n)) => n,
                        Some(Level::Follow(Follow::Volume)) => self
                            .current_volume()
                            .map_or(0, |(l, muted)| if muted { 0 } else { l }),
                        Some(Level::Follow(Follow::Mic)) => self
                            .runner
                            .volume()
                            .and_then(|v| v.mic_get().ok())
                            .map_or(0, |(l, muted)| if muted { 0 } else { l }),
                        None => self.light(module).brightness.unwrap_or(100),
                    },
                });
            looks[module as usize] = look.map(|l| StatusLook {
                brightness: self.lights.scale(l.brightness),
                ..l
            });
        }
        self.status_looks = looks;
        let wanted: Vec<(usize, Option<StatusLook>)> = (self.mods.iter().enumerate())
            .filter_map(|(i, a)| Some((i, looks[lights(a)? as usize])).filter(|w| w.1 != a.status))
            .collect();
        let mut mods = std::mem::take(&mut self.mods);
        for (i, look) in wanted {
            let a = &mut mods[i];
            let module = led_module(a.module.model);
            let all = if module == LedModule::Base {
                0
            } else {
                ALL_LEDS
            };
            let result = match look {
                Some(l) => {
                    a.remember_leds();
                    a.drawn.leds = None;
                    let m = &a.module;
                    m.set_led_mode(all, l.effect.mode())
                        .and_then(|()| m.set_led_brightness(all, l.brightness))
                        .and_then(|()| l.color.map_or(Ok(()), |c| m.set_led_color(all, c.0)))
                        .map_err(anyhow::Error::from)
                }
                None => self.setup_lights(a, module),
            };
            match result {
                Ok(()) => {
                    a.status = look;
                    a.status_error = None;
                }
                // Tried again at the next check; said once, not each time.
                Err(e) => {
                    let e = format!("{e:#}");
                    if a.status_error.as_ref() != Some(&e) {
                        log!("status light on {}: {e}", a.label());
                        a.status_error = Some(e);
                    }
                }
            }
        }
        self.mods = mods;
    }

    fn refresh_live(&mut self, force: bool) {
        if self.countdown.tick() {
            log!("timer: time's up");
        }
        if self.asleep {
            return;
        }
        self.refresh_status();
        self.refresh_dots();
        let (keys, dial) = self.live_shown();
        let sounding = self.sounding.contains(&true);
        if (keys.is_empty() && dial.is_none() && !sounding) || self.saver.is_some() {
            return;
        }
        if (keys.iter().any(|(_, l)| *l == Live::AppVolume) || dial == Some(Live::AppVolume))
            && let Some(w) = foreground::current().filter(|w| !w.is_passing() && !w.exe.is_empty())
        {
            self.front = Some(w.exe);
        }
        let key_views: Vec<(u8, View)> = keys
            .iter()
            .filter(|&&(k, _)| !self.is_covered(k))
            .map(|&(k, l)| (k, self.view(l, false, Some(k))))
            .chain(
                (0..15u8)
                    .filter(|&k| self.sounding[k as usize] && !self.is_covered(k))
                    .filter_map(|k| Some((k, self.sound_view(k)?))),
            )
            .collect();
        let dial_view = dial.map(|l| self.view(l, true, None));
        let mut mods = std::mem::take(&mut self.mods);
        mods.retain_mut(|a| {
            let result = match a.module.model {
                Model::Keypad15 => key_views.iter().try_for_each(|(k, v)| {
                    if force || a.shown[*k as usize].as_deref() != Some(&v.signature()) {
                        self.draw_live_key(a, *k, v)
                    } else {
                        Ok(())
                    }
                }),
                Model::DialEncoder => match &dial_view {
                    Some(v) if force || a.shown_dial.as_deref() != Some(&v.signature()) => {
                        self.draw_dial(a, v)
                    }
                    _ => Ok(()),
                },
                _ => Ok(()),
            };
            self.kept(a, "drawing live readings", result)
        });
        self.mods = mods;
    }

    /// Read whatever input is waiting on each module and act on it.
    fn poll_input(&mut self) {
        let mut lost = Vec::new();
        let mut todo: Vec<Input> = Vec::new();
        // Each module is waited on for input in turn: no longer, all told, than until the next
        // animation frame is due, so frames go out on time.
        let now = Instant::now();
        let next = self
            .mods
            .iter()
            .flat_map(|a| {
                a.anims
                    .iter()
                    .map(|x| x.due)
                    .chain(a.keys_anim.as_ref().map(|k| k.due))
            })
            .min()
            .map(|d| d.saturating_duration_since(now));
        let most = u128::from(POLL_MS) * 5;
        let budget = next.map_or(most, |d| d.as_millis().min(most));
        let wait = (budget / self.mods.len().max(1) as u128).min(u128::from(POLL_MS)) as i32;
        let mut touched = false;
        'mods: for (i, a) in self.mods.iter_mut().enumerate() {
            // A slider on its way sends more reports than there are turns: all that wait are
            // read, or it would trail behind the hand. Anything else goes one report at a time,
            // as what it does may change what the next one means.
            for n in 0..SLID_AT_ONCE {
                let events = match a.module.read_events(if n == 0 { wait } else { 0 }) {
                    Ok(Some((_, events))) => events,
                    Ok(None) => continue 'mods,
                    Err(e) => {
                        log!("disconnected: {} ({e})", a.label());
                        lost.push(i);
                        continue 'mods;
                    }
                };
                let slides =
                    !events.is_empty() && events.iter().all(|e| matches!(e, Event::Sliders(_)));
                {
                    for e in events {
                        touched |= is_touch(&e);
                        if matches!(e, Event::Orientation { .. }) {
                            self.tilt.note(Instant::now());
                        }
                        let slid = matches!(e, Event::Sliders(_));
                        if slid && a.module.is_page() {
                            // It tells only of the slider that moved, not where the rest are.
                            a.faders = Some([Slider::at(UNMOVED); 5]);
                        } else if let Some(w) = &self.watchers {
                            w.tell(&e);
                        }
                        todo.extend(bindings(&self.cfg.profiles[self.active], a, &e));
                    }
                }
                if !slides {
                    break;
                }
            }
        }
        if !lost.is_empty() {
            self.let_go_of_module();
        }
        for i in lost.into_iter().rev() {
            self.mods.remove(i);
        }
        // A slider moved is a touch too, but its level goes out even when it wakes the screens.
        for input in &todo {
            if let Input::Fader(no, level) = input
                && !self.locked
            {
                self.fader_queue.moved(*no, *level);
                touched = true;
            }
        }
        let now = Instant::now();
        if touched {
            self.touched = now;
            if self.saver.is_some() {
                // The touch that wakes the screens does nothing else.
                self.end_saver();
                self.let_go();
                return;
            }
        }
        for input in todo {
            if self.locked {
                if let Input::Press(c) = input {
                    self.failed_at(Some(c), "", LOCKED);
                }
                continue;
            }
            let mut by = None;
            self.held_down = false;
            let action = match input {
                Input::Turn(t, forward, a) => {
                    if self.turn_goes_on(t, forward) {
                        self.started = Some(Started::Turn(t, forward));
                        if let Some(a) = a {
                            // Named first: it may turn to another profile.
                            let note = self.turn_note(t, forward, &a);
                            if self.act(None, &a)
                                && let Some(n) = note
                            {
                                crate::notice::show(n);
                            }
                        }
                        self.started = None;
                    }
                    None
                }
                Input::Plugin(place, down) => {
                    if down {
                        // As with a turn: see below.
                        self.stop_macro(match place {
                            Place::Key(k) => Pressable::Key(k),
                            Place::Dial => Pressable::Dial,
                            Place::Knob(pos) => Pressable::Knob(pos),
                        });
                    }
                    // Only a press it was told of is let go: not one that woke the screens.
                    let told = if down {
                        self.told_down.insert(place);
                        true
                    } else {
                        self.told_down.remove(&place)
                    };
                    if told {
                        let redraw = self.deck.press(place, down);
                        self.redraw_places(&redraw);
                    }
                    None
                }
                Input::PluginTurn(place, ticks) => {
                    // A macro it started where it was no plugin's is stopped all the same.
                    match place {
                        Place::Dial => self.turn_goes_on(Turned::Dial, ticks > 0),
                        Place::Knob(pos) => self.turn_goes_on(Turned::Knob(pos), ticks > 0),
                        Place::Key(_) => true,
                    };
                    self.deck.turn(place, ticks);
                    None
                }
                Input::Fader(..) => None,
                // Pressed again while its macro runs, it stops that and does nothing else.
                Input::Press(c) if self.stop_macro(c) => {
                    self.gestures.press(c, now, Binding::default())
                }
                Input::Press(c) => {
                    let b = Binding::of(&self.cfg.profiles[self.active], c);
                    by = Some(c);
                    self.held_down = true;
                    self.gestures.press(c, now, b)
                }
                Input::Release(c) => {
                    let b = Binding::of(&self.cfg.profiles[self.active], c);
                    by = Some(c);
                    self.runner.let_go(c);
                    self.gestures.release(c, now, b)
                }
            };
            if let Some(a) = action {
                self.act(by, &a);
            }
        }
        self.held_down = false;
    }

    /// Holds whose time is up, single presses no second press followed.
    fn tick_gestures(&mut self) {
        let p = &self.cfg.profiles[self.active];
        let t = self.cfg.timing;
        let due = self
            .gestures
            .tick(Instant::now(), t.hold(), t.double(), |c| Binding::of(p, c));
        for (c, a) in due {
            // One that repeats waits for the macro it started: they'd pile up.
            let runs = |s: &Step| s.of.as_ref().is_some_and(|o| o.by.is(c));
            if Binding::of(self.profile(), c).repeat.is_some() && self.steps.iter().any(runs) {
                continue;
            }
            self.act(Some(c), &a);
        }
    }

    /// Run macro steps until one has to wait. A macro's steps are never mixed with another's, so
    /// what's held down for one is let go before the next.
    fn run_steps(&mut self) {
        const AT_ONCE: Duration = Duration::from_millis(100);
        let since = Instant::now();
        if std::mem::take(&mut self.module_gone) {
            let there: Vec<Model> = self.mods.iter().map(|a| a.module.model).collect();
            self.stop_macros(|of| {
                let on = of.and_then(|o| o.by.on());
                on.is_some_and(|m| !there.contains(&m))
            });
        }
        // The press that stops a long one has to be noticed, so the hub gets its turn, too.
        while since.elapsed() < AT_ONCE {
            if let Some(until) = self.steps_wait {
                if Instant::now() < until {
                    return;
                }
                self.steps_wait = None;
            }
            let Some(step) = self.steps.pop_front() else {
                return;
            };
            let Step {
                by,
                action,
                unpressed,
                ..
            } = step;
            let Some(step) = action else {
                self.runner.let_go(Pressable::Macro);
                continue;
            };
            self.stepping = true;
            let before = std::mem::replace(&mut self.by_itself, unpressed);
            self.act(by, &step);
            self.by_itself = before;
            self.stepping = false;
        }
    }

    /// Where `by` is now, to know it by later: a key is another one on another page or profile.
    fn place(&self, by: Started) -> (String, usize) {
        let p = self.profile();
        let page = match by {
            Started::Press(Pressable::Key(_), _) => p.page,
            _ => 0,
        };
        (p.name.clone(), page)
    }

    /// `c` is pressed: stop the macros it started, by a press or a turn, that still run or wait
    /// for their turn. Whether the press is over with that. It isn't where `c` is another control
    /// by now, on another page or profile, which does what it does there; nor for another line of
    /// the dial's menu, which leaves the first one's macro alone.
    fn stop_macro(&mut self, c: Pressable) -> bool {
        if self.steps.is_empty() {
            return false;
        }
        let here = self.place(Started::Press(c, None));
        let p = self.profile();
        let menu = Binding::of(p, c).press == Some(&Action::Menu(MenuDo::Run));
        let line = menu.then(|| self.menu_at.min(p.dial.menu.len().saturating_sub(1)));
        let again = |o: &Origin| {
            let other = |ran: usize| line.is_some_and(|l| l != ran);
            let elsewhere = matches!(o.by, Started::Press(_, Some(ran)) if other(ran));
            o.place == here && !elsewhere
        };
        let over = self.stop_macros(|of| of.is_some_and(|o| o.by.is(c) && again(o)));
        self.stop_macros(|of| of.is_some_and(|o| o.by.is(c) && o.place != here));
        over
    }

    /// `t` is turned a notch: whether that does what it's set to. Not while the macro of the
    /// notch before runs, or they'd pile up; the other way, it only stops that one.
    fn turn_goes_on(&mut self, t: Turned, forward: bool) -> bool {
        let here = self.place(Started::Turn(t, forward));
        let same = Origin {
            place: here,
            by: Started::Turn(t, forward),
        };
        if self.steps.iter().any(|s| s.of.as_ref() == Some(&same)) {
            return false;
        }
        let back = Origin {
            by: Started::Turn(t, !forward),
            ..same.clone()
        };
        if self.stop_macros(|of| of == Some(&back)) {
            return false;
        }
        self.stop_macros(|of| {
            of.is_some_and(|o| {
                o.place != same.place && matches!(o.by, Started::Turn(x, _) if x == t)
            })
        });
        true
    }

    /// Stop the macros whose origin is one `which` says, whether they run or wait for their
    /// turn. Whether there was one.
    fn stop_macros(&mut self, which: impl Fn(Option<&Origin>) -> bool) -> bool {
        // The first step is of the one that runs.
        let running = (self.steps.front()).is_some_and(|s| which(s.of.as_ref()));
        let before = self.steps.len();
        self.steps.retain(|s| !which(s.of.as_ref()));
        if running {
            self.steps_wait = None;
            self.runner.let_go(Pressable::Macro);
        }
        let any = self.steps.len() < before;
        if any {
            log!("macro stopped");
        }
        any
    }

    /// The profiles are about to be those of `new`: a macro of one that has another name there
    /// is known by that, as is one of a line of the dial's menu that moved. One whose profile or
    /// line is gone is stopped.
    fn follow_macros(&mut self, new: &Config) {
        let old = &self.cfg;
        let now = |o: &Origin| -> Option<Origin> {
            let i = old.index_of(&o.place.0)?;
            let j = same_profile(old, new, i)?;
            let mut by = o.by;
            if let Started::Press(_, Some(line)) = &mut by {
                let (was, is) = (&old.profiles[i].dial.menu, &new.profiles[j].dial.menu);
                let ran = was.get(*line)?;
                let same = |m: &MenuItem| m.action == ran.action && m.label == ran.label;
                *line = match is.get(*line) {
                    Some(m) if same(m) => *line,
                    // Moved, or else changed where it was.
                    at => (is.iter().position(same))
                        .or(at.filter(|_| is.len() == was.len()).map(|_| *line))?,
                };
            }
            Some(Origin {
                place: (new.profiles[j].name.clone(), o.place.1),
                by,
            })
        };
        let moved: Vec<Option<Option<Origin>>> =
            self.steps.iter().map(|s| s.of.as_ref().map(now)).collect();
        // The first step is of the one that runs.
        let first_gone = matches!(moved.first(), Some(Some(None)));
        let mut moved = moved.into_iter();
        self.steps.retain_mut(|s| match moved.next().flatten() {
            Some(None) => false,
            Some(at) => {
                s.of = at;
                true
            }
            None => true,
        });
        if first_gone {
            self.steps_wait = None;
            self.runner.let_go(Pressable::Macro);
            log!("macro stopped: what started it is gone");
        }
    }

    /// Whether what's being done goes by itself or by turning something: nobody pressed for it, so
    /// there's no pressing it again to undo it.
    fn unpressed(&self) -> bool {
        self.by_itself || matches!(self.started, Some(Started::Turn(..)))
    }

    /// Do `action`, which `by` asked for. What goes wrong is said there.
    /// Whether it went well.
    fn act(&mut self, by: Option<Pressable>, action: &Action) -> bool {
        let before = std::mem::replace(&mut self.acting, by);
        let started = self.started;
        if let Some(c) = by {
            self.started = Some(Started::Press(c, None));
        }
        let done = self.try_act(action);
        if let Err(e) = &done {
            // Not what it types or runs: that could be a password.
            self.failed_at(by, &action.kind(), &format!("{e:#}"));
        }
        self.acting = before;
        self.started = started;
        done.is_ok()
    }

    /// Something `by` asked for didn't work: mark the key, and say why in the log and in
    /// Settings. `what` is for the log only.
    fn failed_at(&mut self, by: Option<Pressable>, what: &str, why: &str) {
        if let Some(c) = by {
            self.gestures.stop_repeating(c);
        }
        let now = Instant::now();
        if let Some(Pressable::Key(k)) = by
            && !self.asleep
        {
            let marked = self.marks[usize::from(k)].replace(now + MARKED).is_some();
            if !marked {
                self.redraw_key(k);
            }
        }
        let same = self
            .trouble
            .as_ref()
            .is_some_and(|(w, at)| w == why && now.duration_since(*at) < SAID_AGAIN);
        // A press is answered each time; a knob that turns isn't, step after step.
        if same && by.is_none() {
            return;
        }
        self.trouble = Some((why.to_owned(), now));
        if !what.is_empty() {
            log!("{what}: {why}");
        }
        if let Some(w) = &self.watchers {
            w.failed(by, why);
        }
    }

    /// Trouble found out about after the press was over, on a thread of its own.
    fn hear_of_trouble(&mut self) {
        for (who, why) in crate::trouble::take() {
            let by = self
                .asked
                .get(who)
                .filter(|(_, at)| at.elapsed() < BLAMED)
                .map(|(c, _)| *c);
            // Whoever tells of it has put it in the log already.
            self.failed_at(by, "", &format!("{who}: {why}"));
        }
    }

    /// Take down marks and questions whose time is up.
    fn expire_marks(&mut self) {
        let now = Instant::now();
        for key in 0..15u8 {
            let i = usize::from(key);
            let mut due = false;
            for at in [&mut self.marks[i], &mut self.asking[i]] {
                due |= at.take_if(|t| now >= *t).is_some();
            }
            let claude = &self.claude;
            let over = |a: &mut Allowing| now >= a.since + ALLOWING || !claude.asks(a.id, now);
            due |= self.allowing[i].take_if(over).is_some();
            if due {
                self.redraw_key(key);
            }
        }
    }

    /// A key with `confirm` was pressed: ask, or if that was the answer, do what it does.
    fn confirm(&mut self, key: u8) -> anyhow::Result<()> {
        let i = usize::from(key);
        let now = Instant::now();
        let asked = self.asking[i].take().is_some_and(|until| now < until);
        if !asked {
            self.asking[i] = Some(now + ASKED);
        }
        self.redraw_key(key);
        let action = self.profile().key(key).and_then(|k| k.press()).cloned();
        match action {
            Some(a) if asked => self.try_act(&a),
            _ => Ok(()),
        }
    }

    /// Whether `key` shows something else than its own face now, which comes and goes: a
    /// message, a question or a mark.
    fn is_covered(&self, key: u8) -> bool {
        let i = usize::from(key);
        self.messages[i].is_some()
            || self.asking[i].is_some()
            || self.allowing[i].is_some()
            || self.marks[i].is_some()
    }

    /// Forget sessions whose Claude Code has gone.
    fn tidy_claude(&mut self) {
        if !self.claude.is_empty() {
            self.claude.tidy(Instant::now(), |p| {
                foreground::process_name(p.pid).is_some_and(|e| e.eq_ignore_ascii_case(&p.exe))
            });
        }
    }

    /// Open a Claude Code session's window, or answer what it asks.
    fn claude(&mut self, what: ClaudeDo) -> anyhow::Result<()> {
        if !self.cfg.claude.enabled {
            anyhow::bail!("Claude Code isn't connected: see Connections in Settings");
        }
        let now = Instant::now();
        let key = match self.acting {
            Some(Pressable::Key(k)) => Some(k),
            _ => None,
        };
        let which = key
            .and_then(|k| self.profile().key(k))
            .and_then(|k| k.session.clone());
        let which = which.as_ref();
        if what == ClaudeDo::Open {
            return self.open_claude(which);
        }
        if !self.cfg.claude.answer {
            anyhow::bail!("Answering Claude on the hub is turned off: see Connections in Settings");
        }
        if what == ClaudeDo::Allow
            && let Some(k) = key
            && let Some(asked) = &self.allowing[usize::from(k)]
        {
            if now < asked.since + UNREAD {
                return Ok(());
            }
            let id = asked.id;
            self.allowing[usize::from(k)] = None;
            let allowed = self.claude.answer(id, true, now);
            self.redraw_key(k);
            self.refresh_live(false);
            anyhow::ensure!(allowed, "Claude doesn't wait for that answer any more");
            return Ok(());
        }
        let Some(q) = self.claude.question(which, now) else {
            // It asks something else, or in a way only its own window can answer.
            if self.claude.pick(which).map(|s| s.state()) == Some(State::NeedsYou) {
                return self.open_claude(which);
            }
            anyhow::bail!("Claude isn't asking for anything");
        };
        if what == ClaudeDo::Deny {
            self.claude.answer(q.id, false, now);
            self.refresh_live(false);
            return Ok(());
        }
        // Whose it is comes first: one that can't be read in full counts as not fitting.
        let name = q.name;
        let fits = q
            .what
            .map(|w| format!("{name}: {w}"))
            .filter(|w| self.renderer.asked_face(imaging::KEY, w).is_some());
        match (key, fits) {
            (Some(k), Some(what)) => {
                self.allowing[usize::from(k)] = Some(Allowing {
                    id: q.id,
                    what,
                    since: now,
                });
                self.redraw_key(k);
                Ok(())
            }
            // More than a key can show: it's to be read in its window.
            _ => self.open_claude(Some(&Which::Number(q.session))),
        }
    }

    fn open_claude(&mut self, which: Option<&Which>) -> anyhow::Result<()> {
        let s = self
            .claude
            .pick(which)
            .context("there's no such Claude Code session open")?;
        let number = s.number;
        let shown = foreground::bring_forward(s.window, &s.under, s.name());
        anyhow::ensure!(shown, "the window of that Claude Code session wasn't found");
        self.claude.seen(number);
        self.refresh_live(false);
        Ok(())
    }

    fn try_act(&mut self, action: &Action) -> anyhow::Result<()> {
        // Pick the action for the app in front first, so timers and toggles work there too.
        if let Action::ByApp(apps) = action {
            let front = foreground::current().unwrap_or_default();
            return match Action::for_app(apps, &front.exe, &front.title) {
                Some(a) => self.try_act(a),
                None => {
                    log!("nothing set for {:?} on this control", front.exe);
                    Ok(())
                }
            };
        }
        if let Some(by) = self.acting
            && let Some(who) = crate::trouble::who(action)
        {
            self.asked.insert(who, (by, Instant::now()));
        }
        if let Action::Toggle(key) = action {
            return self.toggle(*key);
        }
        if let Action::Confirm(key) = action {
            return self.confirm(*key);
        }
        if let (Action::HoldKeys(combo), true) = (action, self.stepping) {
            let held = self.runner.hold_for_macro(combo);
            if held.is_err() {
                // The steps after count on it: without Ctrl down, W is only a W.
                while self.steps.front().is_some_and(|s| s.action.is_some()) {
                    self.steps.pop_front();
                }
            }
            return held;
        }
        if let (Action::HoldKeys(combo), true, Some(by)) = (action, self.held_down, self.acting) {
            return self.runner.hold(by, combo);
        }
        if let Action::Pin(to) = action {
            self.set_pinned(to.from(self.pinned));
            return Ok(());
        }
        if let Action::LastProfile(_) = action {
            return self.last_profile();
        }
        if let Action::Run(_) = action
            && let Some(app) = self.app_to_raise(action)
            && let Some(done) = foreground::raise(&app)
        {
            anyhow::ensure!(done, "the app isn't responding");
            return Ok(());
        }
        if let Action::Stopwatch(what) = action {
            match what {
                crate::config::StopwatchDo::Start => self.stopwatch.press(),
                crate::config::StopwatchDo::Reset => self.stopwatch = Stopwatch::default(),
            }
            self.refresh_live(false);
            return Ok(());
        }
        if let Action::Claude(what) = action {
            return self.claude(*what);
        }
        if let Action::Menu(what) = action {
            return self.menu(*what);
        }
        if let Action::NextJob(pos) = action {
            self.next_job(*pos);
            return Ok(());
        }
        if let Action::Plugin(pa) = action {
            return self.deck.run(pa);
        }
        if let Action::Timer(t) = action {
            match t {
                crate::config::Timer::Minutes(m) => self.countdown.press(*m),
                crate::config::Timer::Do(_) => self.countdown = Countdown::default(),
            }
            self.refresh_live(false);
            return Ok(());
        }
        let effect = self.runner.run(action)?;
        self.take_effect(effect)?;
        self.note_level(action);
        Ok(())
    }

    /// Note on the computer's screen the level `action` set, if it did set one. A monitor's
    /// brightness is told by whoever sets it, once it's known.
    fn note_level(&self, action: &Action) {
        use crate::i18n::tr;
        // Reading a level back takes a while elsewhere, where there are no notes yet.
        if self.cfg.notices == Notices::Off || !cfg!(windows) {
            return;
        }
        let volume = self.runner.volume();
        let note = match action {
            Action::Volume(_) => self
                .current_volume()
                .map(|(l, m)| Notice::level(tr("Volume"), l, m)),
            Action::Mic(_) => volume
                .and_then(|v| v.mic_get().ok())
                .map(|(l, m)| Notice::level(tr("Microphone"), l, m)),
            Action::AppVolume(spec) => {
                let names = match spec {
                    AppVolume::App { app, .. } | AppVolume::AppDo { app, .. } => {
                        app.names().to_vec()
                    }
                    AppVolume::Front(_) | AppVolume::FrontDo(_) => {
                        foreground::current().map(|w| w.exe).into_iter().collect()
                    }
                };
                names.iter().find_map(|exe| {
                    let (l, m) = volume?.app_get(exe).ok().flatten()?;
                    Some(Notice::level(app_name(exe), l, m))
                })
            }
            Action::HubBrightness(_) => self
                .screen_level
                .map(|l| Notice::level(tr("Hub screen brightness"), l, false)),
            _ => None,
        };
        if let Some(n) = note {
            crate::notice::show(n);
        }
    }

    /// The note for turning a knob, a wheel or the dial where it has a name and sets no level of
    /// its own: "Brush size", and which way.
    fn turn_note(&self, t: Turned, forward: bool, action: &Action) -> Option<Notice> {
        if self.cfg.notices == Notices::Off || sets_level(action) {
            return None;
        }
        let p = self.profile();
        let name = match t {
            Turned::Dial => p.dial.label.as_deref(),
            Turned::Knob(at) => p.knobs.get(&at).and_then(|k| k.label.as_deref()),
            Turned::Wheel(at) => p.wheels.get(&at).and_then(|w| w.label.as_deref()),
        };
        let name = name.map(str::trim).filter(|n| !n.is_empty())?;
        Some(Notice {
            title: name.to_owned(),
            value: if forward { "\u{2192}" } else { "\u{2190}" }.into(),
            ..Notice::default()
        })
    }

    /// Note the level fader `no` was moved to.
    fn note_fader(&self, no: FaderNo, sets: &FaderSets, level: u8) {
        use crate::i18n::tr;
        if self.cfg.notices == Notices::Off {
            return;
        }
        let named = (self.profile().faders.get(&no)).and_then(|f| f.label.clone());
        let title = match (named.filter(|n| !n.trim().is_empty()), sets) {
            (Some(name), _) => name,
            (None, FaderSets::Volume) => tr("Volume").into_owned(),
            (None, FaderSets::Mic) => tr("Microphone").into_owned(),
            (None, FaderSets::AppInFront) => {
                foreground::current().map_or_else(String::new, |w| app_name(&w.exe))
            }
            (None, FaderSets::AppVolume(a)) => {
                a.names().first().map_or_else(String::new, |n| app_name(n))
            }
            (None, FaderSets::HubBrightness) => tr("Hub screen brightness").into_owned(),
            (None, FaderSets::Obs(s) | FaderSets::Streamlabs(s) | FaderSets::Light(s)) => s.clone(),
            (None, FaderSets::Midi(m)) => format!("CC {}", m.cc),
            // Told by whoever sets it.
            (None, FaderSets::Brightness | FaderSets::Monitor(_)) => return,
        };
        crate::notice::show(Notice::level(title, level, false));
    }

    /// The app whose window a press of the key now acting brings forward rather than starting
    /// it: that of a key for an app, when `action` is what the key itself does. One that hands the
    /// app something to open, such as a page or a profile of its own, has it do that each time.
    fn app_to_raise(&self, action: &Action) -> Option<crate::apps::Named> {
        let Some(Pressable::Key(k)) = self.acting else {
            return None;
        };
        let k = self.profile().key(k)?;
        let app = k.running.as_deref().filter(|_| !k.start_again)?;
        let app = (k.press() == Some(action)).then(|| crate::apps::named(app))?;
        let hands_it = |v: &[String]| v.len() > 1 && app.is(&v[0]);
        match action {
            Action::Run(RunSpec::Argv(v)) if hands_it(v) => None,
            _ => Some(app),
        }
    }

    /// React to what an action or a fader did.
    fn take_effect(&mut self, effect: Effect) -> anyhow::Result<()> {
        match effect {
            Effect::None => {}
            Effect::VolumeChanged => self.refresh_live(false),
            Effect::SwitchProfile(name) => self.switch_profile(&name),
            Effect::Lights(to) => self.set_lights(to.from(self.lights)),
            Effect::Lighting(l) => {
                self.lighting.press(&l, !self.unpressed());
                self.relight();
            }
            Effect::Page(to) => {
                let p = self.profile();
                self.show_page(to.from(p.page, p.page_count()));
            }
            Effect::Steps(steps) => {
                let by = self.acting;
                let unpressed = self.unpressed();
                let of = self.started.map(|by| Origin {
                    place: self.place(by),
                    by,
                });
                let steps = steps.into_iter().map(Some).chain([None]);
                self.steps.extend(steps.map(|action| Step {
                    by,
                    of: of.clone(),
                    unpressed,
                    action,
                }));
                self.run_steps();
            }
            Effect::Wait(ms) => {
                self.steps_wait = Some(Instant::now() + Duration::from_millis(ms.into()));
            }
            Effect::HubBrightness(delta) => {
                let p = self.profile();
                let now = self
                    .screen_level
                    .unwrap_or_else(|| p.keypad.backlight.or(p.dial.backlight).unwrap_or(100));
                let level = (i32::from(now) + delta).clamp(0, 100) as u8;
                self.set_screen_level(level)?;
            }
            Effect::HubLevel(level) => self.set_screen_level(level)?,
        }
        Ok(())
    }

    /// The hub's screens at `level`, over what the profile sets, until MisterHUB stops.
    fn set_screen_level(&mut self, level: u8) -> anyhow::Result<()> {
        self.screen_level = Some(level);
        if self.asleep {
            return Ok(());
        }
        for a in &mut self.mods {
            if matches!(a.module.model, Model::Keypad15 | Model::DialEncoder) {
                a.set_backlight(level)?;
            }
        }
        Ok(())
    }

    /// Send what each fader that moved sets, no faster than its target takes it.
    fn flush_faders(&mut self) {
        let now = Instant::now();
        for i in 0..FaderNo::COUNT {
            let Some(no) = FaderNo::from_index(i) else {
                continue;
            };
            let Some(sets) = self.profile().faders.get(&no).and_then(|f| f.sets.clone()) else {
                self.fader_queue.drop(no);
                continue;
            };
            let Some(level) = self.fader_queue.take(no, sets.gap(), now) else {
                continue;
            };
            let done = self
                .runner
                .set_level(&sets, level)
                .and_then(|e| self.take_effect(e));
            if let Some(who) = crate::trouble::who_for(&sets) {
                // It isn't the key's doing, whatever goes wrong now.
                self.asked.remove(who);
            }
            match done {
                Ok(()) => self.note_fader(no, &sets, level),
                Err(e) => self.failed_at(None, &format!("fader {}", i + 1), &format!("{e:#}")),
            }
        }
    }

    /// A toggle key was pressed: run the action of the state it's in, and switch state.
    fn toggle(&mut self, key: u8) -> anyhow::Result<()> {
        let id = self.toggle_id(key);
        let p = self.profile();
        let Some(k) = p.key(key) else { return Ok(()) };
        let second = self.toggled.contains(&id);
        let action = match (second, &k.toggle) {
            (true, Some(t)) => t.action.clone().or_else(|| k.action.clone()),
            _ => k.action.clone(),
        };
        if second {
            self.toggled.remove(&id);
        } else {
            self.toggled.insert(id);
        }
        self.redraw_key(key);
        match action {
            Some(a) => self.try_act(&a),
            None => Ok(()),
        }
    }

    fn is_toggled(&self, key: u8) -> bool {
        self.toggled.contains(&self.toggle_id(key))
    }

    /// Which toggle key this is: its profile, and its place on the page on show.
    fn toggle_id(&self, key: u8) -> (String, u8) {
        let p = self.profile();
        (p.name.clone(), p.page as u8 * 15 + key)
    }

    /// Put page `n` (from 0) of the active profile on the keypad.
    fn show_page(&mut self, n: usize) {
        let p = &mut self.cfg.profiles[self.active];
        if !p.show_page(n) {
            return;
        }
        let count = p.page_count();
        if let Some(w) = &self.watchers {
            w.page(n);
        }
        self.start_keys_over();
        let started = Instant::now();
        self.setup_all();
        log!(
            "page {} of {count} ({} ms)",
            n + 1,
            started.elapsed().as_millis()
        );
    }

    /// Go back to the profile that was on before this one, so pressing again comes back here.
    fn last_profile(&mut self) -> anyhow::Result<()> {
        let to = self
            .before
            .clone()
            .filter(|n| self.cfg.index_of(n).is_some_and(|i| i != self.active))
            .context("no other profile was on the hub before this one")?;
        self.switch_profile(&to);
        Ok(())
    }

    /// A profile picked by hand (tray, a key, the settings window): it becomes home, and stays
    /// even if the app in front has a profile of its own, until another program comes forward.
    fn switch_profile(&mut self, name: &str) {
        let Some(i) = self.cfg.index_of(name) else {
            return;
        };
        self.home = i;
        self.held_for = (self.last_window.as_ref())
            .map(|(exe, _)| exe.clone())
            .or_else(|| Some(foreground::current().filter(|w| !w.is_passing())?.exe));
        self.app = None;
        self.show(i);
    }

    fn show(&mut self, i: usize) {
        if i == self.active {
            return;
        }
        self.before = Some(self.profile().name.clone());
        self.active = i;
        // Where a slider was going, it was going for the other profile.
        self.fader_queue = FaderQueue::default();
        // It has its own lighting, and its menu starts at the top.
        self.lighting = LightingOver::default();
        self.menu_at = 0;
        self.menu_pressed = None;
        // A profile comes in on its first page.
        self.cfg.profiles[i].show_page(0);
        self.start_keys_over();
        match &self.app {
            Some(exe) => log!("profile: {} (for {exe})", self.profile().name),
            None => log!("profile: {}", self.profile().name),
        }
        if let Some(w) = &self.watchers {
            w.profile(&self.cfg.profiles[i].name);
        }
        if self.cfg.notices == Notices::All {
            crate::notice::show(Notice {
                title: crate::i18n::tr("Profile").into_owned(),
                value: self.profile().name.clone(),
                ..Notice::default()
            });
        }
        self.setup_all();
    }

    /// Flip the lights switch: the LED modules show the profile's lighting, dimmed, or nothing.
    fn set_lights(&mut self, s: LightSwitch) {
        if s == self.lights {
            return;
        }
        self.lights = s;
        log!("lights: {}", s.name());
        if let Err(e) = crate::state::set_lights(s) {
            log!("keeping the lights switch: {e:#}");
        }
        if let Some(w) = &self.watchers {
            w.lights(s);
        }
        self.relight();
    }

    /// Light the LED modules afresh.
    fn relight(&mut self) {
        if self.asleep {
            return;
        }
        let mut mods = std::mem::take(&mut self.mods);
        for a in mods
            .iter_mut()
            .filter(|a| matches!(a.module.model, Model::Base | Model::Knob3 | Model::Slider5))
        {
            if let Err(e) = self.setup(a) {
                log!("lights on {}: {e:#}", a.label());
            }
        }
        self.mods = mods;
        self.refresh_status();
    }

    fn set_follow(&mut self, on: bool) {
        log!("follow the app in front: {}", if on { "on" } else { "off" });
        self.follow = on;
        self.last_window = None;
        self.held_for = None;
        if !on && !self.pinned {
            self.app = None;
            self.show(self.home);
        }
    }

    /// Whether an app with a profile that stays on in calls is in one: using the microphone or
    /// camera, as Windows records. A call starting puts its profile on the hub; once it ends,
    /// the profile follows the app in front again.
    fn check_calls(&mut self) {
        if !self.follow || self.pinned || !self.cfg.profiles.iter().any(|p| p.stay_in_calls) {
            return;
        }
        let now = self.cfg.profile_for_call(&crate::in_use::apps());
        if now == self.in_call {
            return;
        }
        match now {
            Some(i) => log!(
                "in a call: keeping {} on the hub",
                self.cfg.profiles[i].name
            ),
            None => log!("the call ended"),
        }
        self.in_call = now;
        if now.is_some() {
            self.held_for = None;
        }
        self.last_window = None;
        self.follow_app();
    }

    /// Switch to the profile of the app in front, or back home when it has none.
    fn follow_app(&mut self) {
        if !self.follow || self.pinned {
            return;
        }
        let Some(w) = foreground::current() else {
            return;
        };
        if w.is_passing() {
            return;
        }
        let seen = (w.exe.clone(), w.title.clone());
        if self.last_window.as_ref() == Some(&seen) {
            return;
        }
        self.last_window = Some(seen);
        // A profile picked by hand stays for as long as the program it was picked over does.
        if self.held_for.as_ref() == Some(&w.exe) {
            return;
        }
        self.held_for = None;
        // In a call, its profile stays whatever comes to the front.
        if let Some(i) = self.in_call {
            self.app = None;
            self.show(i);
            return;
        }
        let target = self.cfg.profile_for_app(&w.exe, &w.title);
        self.app = target.map(|_| w.exe.clone());
        self.show(target.unwrap_or(self.home));
    }
}

/// The colours of `key` under profile `p`, in the profile's style, with how the key looks `now`.
fn skin(p: &Profile, now: &LookNow) -> Skin {
    Skin {
        style: p.keypad.style(),
        color: now.color.or(p.keypad.key_color),
        text: now.text_color.or(p.keypad.text_color),
        icon: now.icon_color,
    }
}

/// What a Claude Code session is doing, for a key or the dial.
pub(crate) fn claude_view(state: State, name: String) -> View {
    View::Reading {
        value: crate::i18n::tr(state.word()).into_owned(),
        caption: name,
        level: None,
        dim: state == State::None,
        art: Art::Claude(state),
    }
}

/// What a key for `which` session says while there's none.
fn session_name(which: Option<&Which>) -> String {
    match which {
        Some(Which::Folder(f)) => {
            let f = f.trim().trim_end_matches(['/', '\\']);
            f.rsplit(['/', '\\']).next().unwrap_or(f).to_owned()
        }
        Some(Which::Number(n)) => format!("Claude {n}"),
        None => "Claude".into(),
    }
}

/// The colour and icon a session's key has while it's in `state`, and whether it stands out.
fn claude_look(state: State) -> (Option<Color>, &'static str) {
    match state {
        State::NeedsYou => (Some(Color([0xFF, 0xB0, 0x20])), "help"),
        State::Failed => (Some(Color([0xD3, 0x2F, 0x2F])), "warning"),
        State::Done => (Some(Color([0x2E, 0x9E, 0x4F])), "check"),
        State::Working => (Some(Color([0x1E, 0x6F, 0xD9])), "robot"),
        State::Idle | State::None => (None, "robot"),
    }
}

/// A key for a Claude Code session: its colour says what it's doing from across the desk.
fn claude_face(
    r: &Renderer,
    p: &Profile,
    key: u8,
    size: (u32, u32),
    state: State,
    name: &str,
) -> RgbImage {
    let b = p.key(key);
    let mut skin = skin(p, &b.map(|b| b.look_now(false, None)).unwrap_or_default());
    let (color, icon) = claude_look(state);
    if let Some(c) = color {
        skin.color = Some(c);
        skin.text = None;
        skin.icon = None;
    }
    let bg = skin.color.unwrap_or(DEFAULT_KEY_BG);
    let grey = Color([0x8A, 0x8D, 0x96]);
    let ink = match (state, skin.style) {
        (State::None, _) => grey,
        (_, KeyStyle::Classic) if color.is_some() => crate::keystyle::ink_on(bg),
        _ => skin.fg(),
    };
    let icon_color = match (state, skin.style) {
        (State::None, _) => grey,
        (_, KeyStyle::Classic) => ink,
        _ => skin.icon(),
    };
    let named = IconName::parse(icon).ok();
    let name = r.shorten(name, size.0 as f32 * 5.0 / 6.0, 13.0 * size.0 as f32 / 72.0);
    r.face(
        size,
        &Face {
            icon: named.as_ref().and_then(|i| r.icons.art(i, skin.style)),
            icon_color,
            label: Some(&name),
            position: Some(LabelPosition::Bottom),
            size: Some(13),
            scale: size.0 as f32 / 72.0,
            skin: Some(skin),
            ..Face::plain(bg, ink)
        },
    )
}

/// `key` under profile `p`, showing `view`.
pub(crate) fn live_key_face(
    r: &Renderer,
    p: &Profile,
    key: u8,
    size: (u32, u32),
    view: &View,
) -> RgbImage {
    if let View::Reading {
        caption,
        art: Art::Claude(state),
        ..
    } = view
    {
        return claude_face(r, p, key, size, *state, caption);
    }
    let b = p.key(key);
    let skin = skin(p, &b.map(|b| b.look_now(false, None)).unwrap_or_default());
    let gauge = b.and_then(|b| b.gauge);
    if skin.style == KeyStyle::Classic && gauge.is_none() {
        return r.live_key(size, skin.color.unwrap_or(DEFAULT_KEY_BG), skin.fg(), view);
    }
    r.styled_live_key(size, &skin, gauge, view)
}

/// The dial's screen under profile `p`, showing `view`.
pub(crate) fn live_dial_face(r: &Renderer, p: &Profile, size: (u32, u32), view: &View) -> RgbImage {
    match p.keypad.style() {
        KeyStyle::Classic => r.live_screen(size, view),
        _ => r.styled_live_screen(size, view),
    }
}

/// The dial's menu under profile `p`, on line `at`.
fn menu_at(r: &Renderer, p: &Profile, size: (u32, u32), at: usize, pressed: bool) -> RgbImage {
    let style = p.keypad.style();
    let lines: Vec<(&str, Option<IconArt>)> = p
        .dial
        .menu
        .iter()
        .map(|m| {
            let art = m.icon.as_ref().and_then(|i| r.icons.art(i, style));
            (m.label.as_deref().unwrap_or(""), art)
        })
        .collect();
    r.menu_screen(size, &lines, at, pressed, style)
}

/// The dial's menu under profile `p`, on its first line.
pub(crate) fn menu_face(r: &Renderer, p: &Profile, size: (u32, u32)) -> RgbImage {
    menu_at(r, p, size, 0, false)
}

/// Which column and row of a key scene is behind `key`. Standing up, the hub is a quarter turn
/// anticlockwise: the right-hand column is on top, and a key's row becomes its column.
pub(crate) fn scene_place(sits: Orientation, key: u8) -> (u32, u32) {
    let (col, row) = (u32::from(key % 5), u32::from(key / 5));
    match sits {
        Orientation::Horizontal => (col, row),
        Orientation::Vertical => (row, 4 - col),
    }
}

/// The dot for what `action` does in another program, while it's on there: red for what the
/// audience, or the others in a call, notice.
fn dot_for(action: &Action) -> Option<Dot> {
    use crate::config::{DiscordDo, DiscordVerb};
    let (on, live) = match action {
        Action::Obs(what) => (crate::obs::on(what), what.is_live()),
        Action::Streamlabs(what) => (crate::streamlabs::on(what), what.is_live()),
        Action::Twitch(what) => (crate::twitch::on(what), false),
        Action::Discord(what) => (
            crate::discord::on(what),
            matches!(
                what,
                DiscordDo::Verb(DiscordVerb::Mute | DiscordVerb::Deafen)
            ),
        ),
        Action::HomeAssistant(c) => (
            (c.entity.as_deref()).is_some_and(|e| crate::home_assistant::holds(e, None)),
            false,
        ),
        _ => return None,
    };
    on.then_some(if live { Dot::Red } else { Dot::Green })
}

/// What an action does, in a word (in English), for a control with no label.
fn action_word(a: &Action) -> Option<&'static str> {
    Some(match a {
        Action::Volume(_) => "Volume",
        Action::AppVolume(_) => "App volume",
        Action::Mic(_) => "Microphone",
        Action::Scroll(_) => "Scroll",
        Action::Brightness(_) | Action::HubBrightness(_) => "Brightness",
        Action::Page(_) => "Page",
        Action::Timer(_) => "Timer",
        Action::Stopwatch(_) => "Stopwatch",
        Action::MonitorInput(_) => "Monitor input",
        Action::Pin(_) => "Pin",
        Action::Media(_) | Action::Seek(_) => "Media",
        Action::Lights(_) | Action::Lighting(_) => "Lights",
        Action::Sound(_) => "Sound",
        Action::Profile(_) => "Profile",
        _ => return None,
    })
}

/// The kind of LED module a model is (for the base, knobs and sliders).
fn led_module(model: Model) -> LedModule {
    match model {
        Model::Knob3 => LedModule::Knobs,
        Model::Slider5 => LedModule::Sliders,
        _ => LedModule::Base,
    }
}

/// The time zone a clock on `key` (or the dial) is set to.
fn zone_of(p: &Profile, key: Option<u8>) -> Option<&str> {
    match key {
        Some(k) => p.key(k).and_then(|k| k.zone.as_deref()),
        None => p.dial.zone.as_deref(),
    }
    .filter(|z| !z.trim().is_empty())
}

/// The countdown the `timer` action runs: start, pause, resume, and a while showing it's done.
#[derive(Debug, Default)]
struct Countdown {
    total: Duration,
    /// Running: when it ends.
    ends: Option<Instant>,
    /// Paused: what's left.
    left: Option<Duration>,
    /// When it ran out.
    done: Option<Instant>,
}

impl Countdown {
    /// How long "done" stays on show.
    const DONE_FOR: Duration = Duration::from_secs(60);

    /// Start `minutes`, or pause or resume the countdown going.
    fn press(&mut self, minutes: u32) {
        let now = Instant::now();
        match (self.ends, self.left) {
            (Some(end), _) => {
                self.left = Some(end.saturating_duration_since(now));
                self.ends = None;
            }
            (None, Some(left)) => {
                self.ends = Some(now + left);
                self.left = None;
            }
            _ => {
                self.total = Duration::from_secs(u64::from(minutes) * 60);
                self.ends = Some(now + self.total);
                self.done = None;
            }
        }
    }

    /// Whether it ran out within the last minute.
    fn just_done(&self) -> bool {
        self.done.is_some_and(|d| d.elapsed() < Self::DONE_FOR)
    }

    /// Whether it ran out just now.
    fn tick(&mut self) -> bool {
        match self.ends {
            Some(end) if Instant::now() >= end => {
                self.ends = None;
                self.done = Some(Instant::now());
                true
            }
            _ => false,
        }
    }

    /// What it shows; at rest, the minutes a press `starts`, if it does.
    fn view(&self, dial: bool, starts: Option<u32>) -> View {
        let left = match (self.ends, self.left) {
            (Some(end), _) => Some((end.saturating_duration_since(Instant::now()), false)),
            (None, Some(l)) => Some((l, true)),
            _ => None,
        };
        let fraction = |l: Duration| {
            (self.total.as_secs_f32() > 0.0)
                .then(|| (l.as_secs_f32() / self.total.as_secs_f32() * 100.0).round() as u8)
        };
        match left {
            Some((l, paused)) => View::Reading {
                value: clock_text(l),
                caption: if paused { "PAUSED" } else { "TIMER" }.into(),
                level: fraction(l),
                dim: paused,
                art: Art::Plain,
            },
            None if self.just_done() => View::Reading {
                value: "0:00".into(),
                caption: if dial { "TIME'S UP" } else { "DONE" }.into(),
                level: Some(0),
                dim: false,
                art: Art::Plain,
            },
            None => View::Reading {
                value: starts.map_or("\u{2013}".into(), |m| {
                    clock_text(Duration::from_secs(u64::from(m) * 60))
                }),
                caption: "TIMER".into(),
                level: starts.map(|_| 100),
                dim: true,
                art: Art::Plain,
            },
        }
    }
}

/// A playing sound on its key: how much longer it goes on, over the key's name.
fn sound_reading(ends: crate::sound::Ends, name: &str, now: Instant) -> View {
    use crate::sound::Ends;
    let (value, level) = match ends {
        Ends::Unknown => ("\u{25b6}".to_owned(), Some(100)),
        Ends::Never => ("\u{221e}".to_owned(), Some(100)),
        Ends::At { end, total } => {
            let left = end.saturating_duration_since(now);
            let part = left.as_secs_f32() / total.as_secs_f32().max(0.001);
            (clock_text(left), Some((part * 100.0).round() as u8))
        }
    };
    let name = name.lines().next().unwrap_or("").trim();
    View::Reading {
        value,
        caption: if name.is_empty() { "PLAYING" } else { name }.into(),
        level,
        dim: false,
        art: Art::Plain,
    }
}

/// What the `stopwatch` action counts: started, paused, resumed.
#[derive(Debug, Default)]
struct Stopwatch {
    /// What it had counted when it was last paused.
    before: Duration,
    /// Running: since when.
    since: Option<Instant>,
}

impl Stopwatch {
    /// Start, pause or resume it.
    fn press(&mut self) {
        match self.since.take() {
            Some(at) => self.before += at.elapsed(),
            None => self.since = Some(Instant::now()),
        }
    }

    fn view(&self) -> View {
        let so_far = self.before + self.since.map_or(Duration::ZERO, |at| at.elapsed());
        let paused = self.since.is_none() && !self.before.is_zero();
        View::Reading {
            // Whole seconds gone by, where a countdown shows the one it's in.
            value: clock_text(Duration::from_secs(so_far.as_secs())),
            caption: if paused { "PAUSED" } else { "STOPWATCH" }.into(),
            level: None,
            dim: self.since.is_none(),
            art: Art::Plain,
        }
    }
}

/// How much is coming in (`down`) or going out over the network.
fn net_view(bytes: Option<u64>, down: bool) -> View {
    let way = if down { "\u{2193}" } else { "\u{2191}" };
    let (value, unit) = bytes.map_or(("\u{2013}".to_owned(), "KB/s"), crate::live::rate);
    View::Reading {
        value,
        caption: format!("{way} {unit}"),
        level: None,
        dim: bytes.is_none(),
        art: Art::Plain,
    }
}

/// Whether `action` sets a level, or depends on the app: then it isn't what its knob is named
/// for that's worth telling.
fn sets_level(action: &Action) -> bool {
    matches!(
        action,
        Action::Volume(_)
            | Action::AppVolume(_)
            | Action::Mic(_)
            | Action::Brightness(_)
            | Action::HubBrightness(_)
            | Action::Scroll(_)
            | Action::Menu(_)
            | Action::NextJob(_)
            | Action::ByApp(_)
    )
}

/// 25:00, or 1:05:00 past an hour. Rounded up, so it shows 0:00 only when it's over.
fn clock_text(d: Duration) -> String {
    let s = d.as_secs() + u64::from(d.subsec_nanos() > 0);
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `chrome.exe` → `Chrome`.
pub(crate) fn app_name(exe: &str) -> String {
    let p = foreground::program(exe);
    let mut c = p.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => "App".into(),
    }
}

/// How a load went, made up.
const SAMPLE_LOAD: [u8; 40] = [
    22, 18, 20, 26, 34, 41, 36, 30, 24, 20, 17, 15, 18, 16, 14, 12, 10, 14, 30, 46, 44, 38, 52, 61,
    57, 48, 33, 24, 22, 28, 31, 24, 17, 12, 14, 11, 9, 10, 9, 8,
];

/// Made-up readings, for `--preview` and for pictures of keys that aren't on the hub.
pub(crate) fn sample_view(kind: Live, dial: bool) -> View {
    if kind == Live::Claude {
        return claude_view(State::Working, "My project".into());
    }
    let art = match kind {
        Live::Cpu | Live::Ram | Live::Gpu | Live::Disk => Art::Load(SAMPLE_LOAD.to_vec()),
        Live::CpuTemp | Live::GpuTemp => Art::Temperature,
        Live::Weather => Art::Weather(2, false),
        _ => Art::Plain,
    };
    let reading = |value: &str, caption: &str, level: Option<u8>| View::Reading {
        value: value.into(),
        caption: caption.into(),
        level,
        dim: false,
        art: art.clone(),
    };
    let pct = |v: u8| if dial { v.to_string() } else { format!("{v}%") };
    match kind {
        Live::Clock => reading(
            "12:34",
            if dial { "Tue, December 16" } else { "Tue 16" },
            None,
        ),
        Live::Volume => reading(&pct(42), if dial { "VOLUME" } else { "VOL" }, Some(42)),
        Live::AppVolume => reading(&pct(65), "Spotify", Some(65)),
        Live::Mic => reading(&pct(80), "MIC", Some(80)),
        Live::Timer => reading("25:00", "TIMER", Some(100)),
        Live::Stopwatch => reading("1:23", "STOPWATCH", None),
        // Above.
        Live::Claude => reading("", "", None),
        Live::Home => reading("21.5\u{b0}", "Living room", None),
        Live::Disk => reading(&pct(12), "DISK", Some(12)),
        Live::Battery => reading(&pct(82), "BATTERY", Some(82)),
        Live::NetDown => net_view(Some(12_400_000), true),
        Live::NetUp => net_view(Some(860_000), false),
        Live::Weather => reading("12\u{b0}", "Cloudy", None),
        Live::CpuTemp => reading("54\u{b0}", "CPU TEMP", Some(54)),
        Live::GpuTemp => reading("48\u{b0}", "GPU TEMP", Some(48)),
        Live::Cpu => reading(&pct(23), "CPU", Some(23)),
        Live::Ram => reading(&pct(61), "RAM", Some(61)),
        Live::Gpu => reading(&pct(8), "GPU", Some(8)),
        Live::NowPlaying => View::Playing {
            title: "Song title".into(),
            artist: "Artist".into(),
            cover: None,
            playing: true,
            track: 1,
        },
    }
}

/// The face of `key` under profile `p`, in its second state (`toggled`) and with look `look`
/// holding: one frame, or an animated picture's frames with how long each shows. Live keys get
/// made-up readings (for `--preview`; the service draws the real ones).
/// The size app icons are read at for keys: more than a key needs, so they shrink cleanly.
const APP_ICON_PX: u32 = 128;

/// A key or dial picture as the module takes it, with the hub sitting as `o` says: square,
/// upright, JPEG.
fn jpeg_for(o: Orientation, img: &DynamicImage, (w, h): (u32, u32)) -> anyhow::Result<Vec<u8>> {
    // Fill the square first, so a picture that isn't square turns as it will be shown.
    let square = img.resize_to_fill(w, h, FilterType::Lanczos3);
    let upright = match o {
        Orientation::Horizontal => square,
        Orientation::Vertical => square.rotate90(),
    };
    Ok(imaging::to_jpeg(&upright, (w, h), JPEG_QUALITY)?)
}

/// Whether `key` shows the key scene behind it: it has no picture, colour, live reading or
/// plugin of its own.
fn on_scene(p: &Profile, key: u8, state: KeyState) -> bool {
    p.key(key).is_none_or(|b| {
        let now = b.look_now(state.toggled, state.look);
        b.plugin.is_none() && b.show.is_none() && now.image.is_none() && now.color.is_none()
    })
}

/// What changes how a key looks from moment to moment.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyState {
    /// A toggle key in its second state.
    toggled: bool,
    /// Which of the key's looks holds.
    look: Option<usize>,
    /// The dot in its corner.
    dot: Option<Dot>,
}

/// `r`, or none when the picture at `path` can't be opened or read: what shows it goes without,
/// and the rest carries on. Said once, until it opens again.
fn usable<T>(path: &Path, r: anyhow::Result<T>) -> Option<T> {
    static GONE: std::sync::Mutex<std::collections::BTreeSet<PathBuf>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let mut gone = GONE.lock().unwrap_or_else(|e| e.into_inner());
    match r {
        Ok(p) => {
            gone.remove(path);
            Some(p)
        }
        Err(e) => {
            if gone.insert(path.to_owned()) {
                log!("going without a picture: {e:#}");
            }
            None
        }
    }
}

/// `backdrop`, when given, is the key's part of the key scene, drawn behind the icon and label
/// of a key with no picture of its own. A picture that can't be opened or read is an error.
pub fn key_frames(
    renderer: &Renderer,
    p: &Profile,
    key: u8,
    state: KeyState,
    backdrop: Option<&DynamicImage>,
    size: (u32, u32),
) -> anyhow::Result<Vec<(DynamicImage, Duration)>> {
    let load = |path: &Path| load_picture(path, size).map(Some);
    key_frames_with(renderer, p, key, state, backdrop, size, load)
}

/// As [`key_frames`], for the hub: without its picture when that can't be opened or read.
fn key_faces(
    renderer: &Renderer,
    p: &Profile,
    key: u8,
    state: KeyState,
    backdrop: Option<&DynamicImage>,
    size: (u32, u32),
) -> anyhow::Result<Vec<(DynamicImage, Duration)>> {
    let load = |path: &Path| Ok(usable(path, load_picture(path, size)));
    key_frames_with(renderer, p, key, state, backdrop, size, load)
}

fn key_frames_with(
    renderer: &Renderer,
    p: &Profile,
    key: u8,
    state: KeyState,
    backdrop: Option<&DynamicImage>,
    size: (u32, u32),
    load: impl Fn(&Path) -> anyhow::Result<Option<Picture>>,
) -> anyhow::Result<Vec<(DynamicImage, Duration)>> {
    let b = p.key(key);
    let now = b
        .map(|b| b.look_now(state.toggled, state.look))
        .unwrap_or_default();
    let skin = skin(p, &now);
    let (bg, fg) = (skin.color.unwrap_or(DEFAULT_KEY_BG), skin.fg());
    let still = |img: RgbImage| Ok(vec![(DynamicImage::ImageRgb8(img), Duration::ZERO)]);
    if b.is_some_and(|b| b.plugin.is_some()) {
        return still(renderer.key_face(size, bg, None, Some("Plugin"), fg));
    }
    if let Some(kind) = b.and_then(|b| b.show) {
        let view = sample_view(kind, false);
        return still(live_key_face(renderer, p, key, size, &view));
    }
    let picture = match now.image {
        Some(path) => load(path)?,
        None => None,
    };
    // The app's own icon when it's installed here, unless the key's second state or a look
    // shows an icon of its own.
    let own_icon = b.is_some_and(|b| now.icon == b.icon.as_ref());
    let app_pic = b
        .and_then(|b| b.app_icon.as_deref())
        .filter(|_| own_icon)
        .and_then(|name| crate::installed::icon_for(name, APP_ICON_PX));
    let art = match &app_pic {
        Some(pic) => Some(IconArt::Picture(pic)),
        None => now.icon.and_then(|i| renderer.icons.art(i, skin.style)),
    };
    // Icon only or label only: only when there's an icon to show instead.
    let display = b.and_then(|b| b.display).filter(|_| art.is_some());
    let face = |image: Option<&DynamicImage>| {
        let fit = match (image, backdrop) {
            (None, Some(_)) => ImageFit::Fill,
            _ => b.map(|b| b.image_fit).unwrap_or_default(),
        };
        DynamicImage::ImageRgb8(renderer.face(
            size,
            &Face {
                bg,
                fg,
                image: image.or(backdrop),
                fit,
                icon: art.filter(|_| display != Some(KeyDisplay::Label)),
                icon_color: skin.icon(),
                label: now.label.filter(|_| display != Some(KeyDisplay::Icon)),
                position: b.and_then(|b| b.label_position),
                size: b.and_then(|b| b.label_size),
                dot: state.dot,
                scale: size.0 as f32 / imaging::KEY.0 as f32,
                skin: Some(skin),
            },
        ))
    };
    Ok(match picture {
        None => vec![(face(None), Duration::ZERO)],
        Some(Picture::Still(img)) => vec![(face(Some(&img)), Duration::ZERO)],
        Some(Picture::Moving(frames)) => frames
            .iter()
            .map(|(img, delay)| (face(Some(img)), *delay))
            .collect(),
    })
}

/// What one input event means: turns act at once; presses and releases go through
/// [`Gestures`], which decides between press, hold and double press.
enum Input {
    /// Something turned (true: clockwise, or down), and what that does, if anything.
    Turn(Turned, bool, Option<Action>),
    Press(Pressable),
    Release(Pressable),
    /// A control with a plugin action went down (true) or up.
    Plugin(Place, bool),
    /// A dial or knob with a plugin action turned this many notches (positive clockwise).
    PluginTurn(Place, i32),
    /// A slider moved to here, 0 (bottom) to 100.
    Fader(FaderNo, u8),
}

#[cfg(test)]
mod tilt_tests {
    use super::*;

    #[test]
    fn a_fast_slider_sends_its_last_level_no_faster_than_the_gap() {
        let mut q = FaderQueue::default();
        let no = FaderNo::from_index(2).unwrap();
        let gap = Duration::from_millis(30);
        let t0 = Instant::now();
        assert_eq!(q.take(no, gap, t0), None);
        q.moved(no, 10);
        assert_eq!(q.take(no, gap, t0), Some(10));
        // Two more reports within the gap: only the newer goes, once the gap is over.
        q.moved(no, 11);
        q.moved(no, 12);
        assert_eq!(q.take(no, gap, t0 + Duration::from_millis(10)), None);
        assert_eq!(q.take(no, gap, t0 + Duration::from_millis(30)), Some(12));
        assert_eq!(q.take(no, gap, t0 + Duration::from_millis(90)), None);
        // Another slider waits on its own.
        let other = FaderNo::from_index(0).unwrap();
        q.moved(other, 50);
        q.drop(other);
        assert_eq!(q.take(other, gap, t0 + Duration::from_millis(90)), None);
    }

    #[test]
    fn a_menu_goes_round() {
        assert_eq!(menu_step(0, 3, true), 1);
        assert_eq!(menu_step(2, 3, true), 0);
        assert_eq!(menu_step(0, 3, false), 2);
        assert_eq!(menu_step(0, 1, false), 0);
    }

    #[test]
    fn only_sliders_that_moved_count() {
        let mut last = None;
        // The report when the module is attached says where they stand, and does nothing.
        let t = Instant::now();
        assert!(moved_sliders(&mut last, [10, 20, 30, 40, 50], t).is_empty());
        let moved = moved_sliders(&mut last, [10, 25, 30, 40, 0], t);
        let got: Vec<(u8, u8)> = moved
            .iter()
            .filter_map(|i| match i {
                Input::Fader(no, level) => Some((no.index(), *level)),
                _ => None,
            })
            .collect();
        assert_eq!(got, [(1, 25), (4, 0)]);
    }

    /// The reports, `gap` apart, that a slider standing at `from` takes for moves.
    fn slid(from: u8, gap: u64, to: &[u8]) -> Vec<u8> {
        let mut s = Slider::at(from);
        let t = Instant::now();
        (to.iter().zip(1..))
            .filter(|&(&n, i)| s.moved(n, t + Duration::from_millis(gap * i)))
            .map(|(n, _)| *n)
            .collect()
    }

    #[test]
    fn a_slider_resting_between_two_values_isnt_moving() {
        let nothing: [u8; 0] = [];
        assert_eq!(slid(50, 30, &[51, 50, 51, 50, 51, 50]), nothing);
        assert_eq!(slid(50, 5000, &[51, 50, 51, 50]), nothing);
        // Left there by a hand: it settles on one of the two.
        assert_eq!(
            slid(40, 30, &[45, 49, 50, 51, 50, 51, 50, 51]),
            [45, 49, 50, 51]
        );
        // One that shakes by more is found out.
        let shaky: Vec<u8> = [52, 50].repeat(20);
        assert!(slid(50, 100, &shaky).len() < 10);
    }

    #[test]
    fn a_slider_follows_the_hand_to_both_ends() {
        // Slowly up, step by step, and back.
        assert_eq!(slid(50, 100, &[51, 52, 53, 54]), [52, 53, 54]);
        assert_eq!(slid(54, 100, &[52, 51, 50]), [52, 51, 50]);
        assert_eq!(slid(50, 3000, &[51, 52, 53, 54]), [52, 54]);
        // All the way, however slowly.
        assert_eq!(slid(1, 3000, &[0]), [0]);
        assert_eq!(slid(99, 3000, &[100]), [100]);
        // Then it shakes at the end without starting again.
        assert_eq!(slid(3, 100, &[1, 0, 1, 0, 1, 0]), [1, 0]);
    }

    #[test]
    fn a_base_that_never_settles_is_noticed() {
        let mut w = TiltWatch::default();
        let t0 = Instant::now();
        // Moving the hub now and then: a few reports, no warning.
        for i in 0..10 {
            w.note(t0 + Duration::from_millis(100 * i));
        }
        assert_eq!(w.warning(), None);
        // Twice a second for good: warned within the minute.
        for i in 0..40 {
            w.note(t0 + Duration::from_secs(5) + Duration::from_millis(500 * i));
        }
        assert_eq!(w.warning(), Some(TILT_WARNING));
        // A quiet minute ends it.
        w.tick(t0 + Duration::from_secs(5 + 20 + 61));
        assert_eq!(w.warning(), None);
    }
}

/// Whether `e` is someone using the hub: a press or a turn. Modules also report on their own
/// (the base's tilt, a knob report carrying every knob), so those don't count.
fn is_touch(e: &Event) -> bool {
    match e {
        Event::Keys(held) => held.iter().any(|&h| h),
        Event::DialPress
        | Event::DialTurn(_)
        | Event::KnobPress { .. }
        | Event::KnobTurn { .. }
        | Event::Wheel { .. } => true,
        Event::DialRelease
        | Event::KnobRelease { .. }
        | Event::Sliders(_)
        | Event::Orientation { .. } => false,
    }
}

/// The menu line after `at` (or before it) of `n`, round and round.
fn menu_step(at: usize, n: usize, next: bool) -> usize {
    (at + if next { 1 } else { n - 1 }) % n
}

/// `t` was turned a notch, `forward` or back, where turning does what `turn` says.
fn turned(t: Turned, forward: bool, turn: Option<&Turn>) -> Input {
    Input::Turn(t, forward, turn.map(|t| t.action(forward)))
}

fn bindings(p: &Profile, a: &mut Attached, e: &Event) -> Vec<Input> {
    let mut out = Vec::new();
    match e {
        Event::Keys(state) => {
            for (i, (&now, was)) in state.iter().zip(a.held.iter_mut()).enumerate() {
                let c = Pressable::Key(i as u8);
                let plugin = p.key(i as u8).is_some_and(|k| k.plugin.is_some());
                match (now, *was) {
                    (true, false) if plugin => out.push(Input::Plugin(Place::Key(i as u8), true)),
                    (false, true) if plugin => out.push(Input::Plugin(Place::Key(i as u8), false)),
                    (true, false) => out.push(Input::Press(c)),
                    (false, true) => out.push(Input::Release(c)),
                    _ => {}
                }
                *was = now;
            }
        }
        Event::DialTurn(dir) if p.dial.plugin.is_some() => out.push(Input::PluginTurn(
            Place::Dial,
            if *dir == Dir::Right { 1 } else { -1 },
        )),
        Event::DialPress if p.dial.plugin.is_some() => out.push(Input::Plugin(Place::Dial, true)),
        Event::DialRelease if p.dial.plugin.is_some() => {
            out.push(Input::Plugin(Place::Dial, false))
        }
        Event::DialTurn(dir) => out.push(turned(
            Turned::Dial,
            *dir == Dir::Right,
            p.dial.turn.as_ref(),
        )),
        Event::DialPress => out.push(Input::Press(Pressable::Dial)),
        Event::DialRelease => out.push(Input::Release(Pressable::Dial)),
        Event::KnobTurn { index, dir } if knob_plugin(p, *index).is_some() => {
            out.extend(knob_plugin(p, *index).map(|pos| {
                Input::PluginTurn(Place::Knob(pos), if *dir == Dir::Right { 1 } else { -1 })
            }));
        }
        Event::KnobPress { index } if knob_plugin(p, *index).is_some() => {
            out.extend(knob_plugin(p, *index).map(|pos| Input::Plugin(Place::Knob(pos), true)));
        }
        Event::KnobRelease { index } if knob_plugin(p, *index).is_some() => {
            out.extend(knob_plugin(p, *index).map(|pos| Input::Plugin(Place::Knob(pos), false)));
        }
        Event::KnobTurn { index, dir } => {
            out.extend(KnobPos::from_index(*index).map(|pos| {
                let turn = p.knobs.get(&pos).and_then(|k| k.turn.as_ref());
                turned(Turned::Knob(pos), *dir == Dir::Right, turn)
            }));
        }
        Event::KnobPress { index } => {
            out.extend(KnobPos::from_index(*index).map(|pos| Input::Press(Pressable::Knob(pos))));
        }
        Event::KnobRelease { index } => {
            out.extend(KnobPos::from_index(*index).map(|pos| Input::Release(Pressable::Knob(pos))));
        }
        Event::Wheel { index, down } => {
            out.extend(WheelSide::from_index(*index).map(|side| {
                let turn = p.wheels.get(&side).and_then(|w| w.turn.as_ref());
                turned(Turned::Wheel(side), *down, turn)
            }));
        }
        Event::Sliders(now) => {
            out.extend(moved_sliders(&mut a.faders, *now, Instant::now()));
        }
        _ => {}
    }
    out
}

/// The module reports every slider together, and once on its own when attached: only a slider
/// that a hand moved since then counts.
fn moved_sliders(sliders: &mut Option<[Slider; 5]>, now: [u8; 5], when: Instant) -> Vec<Input> {
    let Some(sliders) = sliders else {
        *sliders = Some(now.map(Slider::at));
        return Vec::new();
    };
    (sliders.iter_mut().zip(now).enumerate())
        .filter_map(|(i, (s, n))| {
            let no = FaderNo::from_index(i as u8)?;
            s.moved(n, when).then_some(Input::Fader(no, n))
        })
        .collect()
}

/// Where a slider stands. One that rests between two values reports both in turn, for as long
/// as it rests there: that's no hand moving it, and would set its volume over and over, against
/// whatever else changed it meanwhile.
#[derive(Debug, Clone, Copy)]
struct Slider {
    at: u8,
    /// The way it moved last (up when true), and when.
    last: Option<(bool, Instant)>,
    /// How far it has to go, against the way it moved last or from rest, to count as moved:
    /// more once it's seen to shake by more.
    slack: u8,
    /// How many times in a row it went back a little way.
    shakes: u8,
}

impl Slider {
    /// Moving within this long of its last step, it's still being moved.
    const MOVING: Duration = Duration::from_millis(1000);
    /// The most it's taken to shake by.
    const SLACK: u8 = 5;

    fn at(at: u8) -> Self {
        Self {
            at,
            last: None,
            slack: 2,
            shakes: 0,
        }
    }

    /// Whether a report of `now` means it was moved there.
    fn moved(&mut self, now: u8, when: Instant) -> bool {
        if now == self.at {
            return false;
        }
        let (by, up) = (now.abs_diff(self.at), now > self.at);
        let moving = (self.last).filter(|(_, t)| when.saturating_duration_since(*t) < Self::MOVING);
        let onward = moving.is_some_and(|(way, _)| way == up);
        // The ends are always reached: a volume all the way down is to be silent.
        if by < self.slack && !onward && now != 0 && now != 100 {
            return false;
        }
        let back = moving.is_some_and(|(way, _)| way != up);
        self.shakes = if back && by < Self::SLACK {
            self.shakes + 1
        } else {
            0
        };
        if self.shakes >= 4 {
            self.slack = self.slack.max(by + 1);
            self.shakes = 0;
        }
        self.at = now;
        self.last = Some((up, when));
        true
    }
}

/// The knob at `index`, when a plugin action is on it.
fn knob_plugin(p: &Profile, index: u8) -> Option<KnobPos> {
    KnobPos::from_index(index).filter(|pos| p.knobs.get(pos).is_some_and(|k| k.plugin.is_some()))
}

/// `--preview`: write every profile's faces and screens as PNGs. One that can't be drawn doesn't
/// keep the others from being, and is an error at the end.
pub fn preview(cfg: &Config, dir: &Path) -> anyhow::Result<()> {
    let renderer = renderer_for(cfg)?;
    std::fs::create_dir_all(dir)?;
    let mut taken = Vec::new();
    let mut failed = Vec::new();
    for p in &cfg.profiles {
        let name = preview_name(&p.name, &mut taken);
        if let Err(e) = preview_profile(&renderer, p, dir, &name) {
            log!("drawing {}: {e:#}", p.name);
            failed.push(p.name.as_str());
        }
    }
    anyhow::ensure!(failed.is_empty(), "couldn't draw {}", failed.join(", "));
    Ok(())
}

/// What `profile`'s files start with: its name as far as a file can have it, and not one that's
/// `taken` already.
fn preview_name(profile: &str, taken: &mut Vec<String>) -> String {
    let name = crate::settings::file_name(profile);
    // Windows and macOS take capitals for the same letters.
    let free = |n: &str, taken: &[String]| !taken.contains(&n.to_lowercase());
    let mut own = name.clone();
    let mut n = 2;
    while !free(&own, taken) {
        own = format!("{name} {n}");
        n += 1;
    }
    taken.push(own.to_lowercase());
    own
}

fn preview_profile(renderer: &Renderer, p: &Profile, dir: &Path, name: &str) -> anyhow::Result<()> {
    // One sheet per profile: the 3 × 5 keys as they sit on the pad, 8 px apart.
    let (kw, kh) = imaging::KEY;
    let gap = 8;
    let mut sheet =
        image::RgbImage::from_pixel(5 * kw + 6 * gap, 3 * kh + 4 * gap, image::Rgb([90, 90, 90]));
    for key in 0..15u8 {
        let face = key_faces(renderer, p, key, KeyState::default(), None, imaging::KEY)?
            .swap_remove(0)
            .0
            .to_rgb8();
        let (col, row) = (key as u32 % 5, key as u32 / 5);
        image::imageops::overlay(
            &mut sheet,
            &face,
            (gap + col * (kw + gap)) as i64,
            (gap + row * (kh + gap)) as i64,
        );
    }
    let save = |img: &RgbImage, what: &str| -> anyhow::Result<()> {
        let out = dir.join(format!("{name}-{what}.png"));
        img.save(&out)
            .with_context(|| format!("writing {}", out.display()))?;
        log!("wrote {}", out.display());
        Ok(())
    };
    save(&sheet, "keys")?;
    if let Some(Screen::Live(kind)) = p.dial.screen
        && (kind != Live::Volume || p.keypad.style() != KeyStyle::Classic)
    {
        let face = live_dial_face(renderer, p, imaging::DIAL_SCREEN, &sample_view(kind, true));
        save(&face, &format!("dial-{}", kind.name()))?;
    }
    if p.dial.screen == Some(Screen::Live(Live::Volume)) && p.keypad.style() == KeyStyle::Classic {
        for (level, muted) in [(42, false), (42, true)] {
            let screen = renderer.volume_screen(imaging::DIAL_SCREEN, level, muted);
            save(
                &screen,
                &format!("dial-{level}{}", if muted { "-muted" } else { "" }),
            )?;
        }
    }
    Ok(())
}

/// Whether an error came from talking to a module (rather than, say, a picture that won't load).
#[test]
fn a_failing_module_is_tried_less_often() {
    let mut w = None;
    let mut waits = Vec::new();
    for _ in 0..9 {
        let now = Instant::now();
        let f = Failing::after(w);
        waits.push((f.next - now).as_secs_f32().round() as u64);
        w = Some(f);
    }
    assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
    let logged: Vec<u32> = (1..=30)
        .filter(|&times| {
            Failing {
                times,
                next: Instant::now(),
            }
            .worth_logging()
        })
        .collect();
    assert_eq!(logged, [1, 2, 3, 10, 20, 30]);
}

fn device_trouble(e: &anyhow::Error) -> bool {
    e.chain()
        .any(|c| c.downcast_ref::<misterhub_device::Error>().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timer_at_rest_says_what_it_would_start() {
        let shown = |c: &Countdown, starts| match c.view(false, starts) {
            View::Reading {
                value, level, dim, ..
            } => (value, level, dim),
            _ => unreachable!(),
        };
        let mut c = Countdown::default();
        assert_eq!(shown(&c, Some(25)), ("25:00".into(), Some(100), true));
        assert_eq!(shown(&c, None), ("\u{2013}".into(), None, true));
        c.press(5);
        assert_eq!(shown(&c, Some(25)), ("5:00".into(), Some(100), false));
    }

    #[test]
    fn only_module_errors_let_a_module_go() {
        use anyhow::Context;
        let hid: anyhow::Result<()> =
            Err(misterhub_device::Error::Unsupported("Dial")).context("drawing");
        assert!(device_trouble(&hid.unwrap_err()));
        let picture: anyhow::Result<()> =
            Err(std::io::Error::other("no such file")).context("loading x.png");
        assert!(!device_trouble(&picture.unwrap_err()));
    }

    /// A service with `text` for its config, in a folder of its own, and a keypad and a dial on
    /// a page: what the hub would show and send, without one. Where it's at, too.
    #[cfg(windows)]
    struct Bench {
        s: Service,
        shared: Arc<crate::on_screen::sheet::Shared>,
        pad: Sender<Event>,
        dial: Sender<Event>,
        dir: PathBuf,
    }

    #[cfg(windows)]
    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[cfg(windows)]
    fn bench(name: &str, text: &str) -> Bench {
        let dir = std::env::temp_dir().join(format!("misterhub-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.toml");
        std::fs::write(&config_path, text).unwrap();
        let mut s = Service::new(Start {
            cfg: Config::load(&config_path).unwrap(),
            changed: mtime(&config_path),
            config_path,
            problem: None,
        })
        .unwrap();
        let (shared, _asks) = crate::on_screen::sheet::Shared::new();
        let (pad, from_pad) = std::sync::mpsc::channel();
        let (dial, from_dial) = std::sync::mpsc::channel();
        for (model, events) in [(Model::Keypad15, from_pad), (Model::DialEncoder, from_dial)] {
            s.mods
                .push(Attached::new(Port::page(model, shared.clone(), events)));
        }
        s.setup_all();
        Bench {
            s,
            shared,
            pad,
            dial,
            dir,
        }
    }

    #[cfg(windows)]
    impl Bench {
        /// The picture at `place` as it is on the page now, if one is.
        fn shown(&self, place: usize) -> Option<image::RgbImage> {
            use crate::on_screen::sheet::{Look, PLACES};
            // A place that was just cleared is told of a moment later.
            std::thread::sleep(Duration::from_millis(300));
            let all = self.shared.changed(&mut [None; PLACES]);
            match all.into_iter().find(|(p, _)| usize::from(*p) == place)?.1 {
                Look::Jpeg(j) => Some(imaging::decode(&j).unwrap().to_rgb8()),
                Look::Color(c) => Some(image::RgbImage::from_pixel(1, 1, image::Rgb(c))),
                Look::Clear => None,
            }
        }

        fn press(&self, key: usize, down: bool) {
            let mut keys = [false; 15];
            keys[key] = down;
            self.pad.send(Event::Keys(keys)).unwrap();
        }

        /// What's waiting is read a report at a time.
        fn read(&mut self) {
            for _ in 0..4 {
                self.s.poll_input();
            }
        }

        fn page(&self) -> usize {
            self.s.profile().page
        }
    }

    /// Whether anything on `img` is about as bright as `rgb`'s brightest.
    #[cfg(windows)]
    fn has(img: &RgbImage, rgb: [u8; 3]) -> bool {
        img.pixels()
            .any(|p| p.0.iter().zip(rgb).all(|(a, b)| a.abs_diff(b) < 40))
    }

    #[cfg(windows)]
    #[test]
    fn a_picture_that_is_gone_leaves_the_rest_as_it_was() {
        let mut b = bench(
            "gone",
            r##"
            [screensaver]
            show = "picture"
            image = "gone-saver.png"
            [[profiles]]
            name = "A"
            [profiles.keypad]
            screen = "gone-screen.png"
            [profiles.dial]
            screen = "gone-dial.png"
            [[profiles.keys]]
            key = 0
            image = "broken.png"
            label = "Mail"
            color = "#ff0000"
            [[profiles.keys]]
            key = 14
            color = "#00ff00"
            "##,
        );
        // Both screens are black behind it all, and the keys after the one without its picture
        // are drawn as ever; that one shows its label on its colour.
        use crate::on_screen::sheet::{DIAL, PAD};
        for place in [PAD, DIAL] {
            let img = b.shown(place).unwrap();
            assert!(img.pixels().all(|p| p.0 == [0, 0, 0]), "{place}");
        }
        let mail = b.shown(0).unwrap();
        assert!(has(&mail, [255, 0, 0]) && has(&mail, [255, 255, 255]));
        assert!(has(&b.shown(14).unwrap(), [0, 255, 0]));
        assert_eq!(b.s.mods.len(), 2);
        // The screensaver without its picture is black, on both.
        let saver = b.s.cfg.screensaver.clone().unwrap();
        b.s.saver = Some(String::new());
        let mut mods = std::mem::take(&mut b.s.mods);
        for a in &mut mods {
            b.s.draw_saver(a, &saver).unwrap();
        }
        b.s.mods = mods;
        for place in [0, 14, DIAL] {
            assert!(!has(&b.shown(place).unwrap(), [255, 0, 0]));
            assert!(!has(&b.shown(place).unwrap(), [0, 255, 0]));
        }
        // Settings is told, though, so it can say so.
        let p = &b.s.cfg.profiles[0];
        let state = KeyState::default();
        assert!(key_frames(&b.s.renderer, p, 0, state, None, imaging::KEY).is_err());
        assert!(key_faces(&b.s.renderer, p, 0, state, None, imaging::KEY).is_ok());
    }

    #[cfg(windows)]
    const PAGES: &str = r#"
        [[profiles]]
        name = "First"
        [[profiles]]
        name = "Work"
        [[profiles.pages]]
        [[profiles.pages.keys]]
        key = 0
        action = { page = "next" }
        [[profiles.pages.keys]]
        key = 3
        plugin = { action = "com.t.do", id = "k3" }
        [[profiles.pages]]
        [[profiles.pages.keys]]
        key = 0
        action = { page = "next" }
        [[profiles.pages]]
    "#;

    #[cfg(windows)]
    #[test]
    fn a_reload_keeps_the_page_on_show() {
        let mut b = bench("reload", PAGES);
        let (tell, _told) = std::sync::mpsc::channel();
        b.s.switch_profile("Work");
        b.s.show_page(2);
        let path = b.s.config_path.clone();
        let save = |b: &mut Bench, text: &str| {
            std::fs::write(&path, text).unwrap();
            b.s.reload(&tell);
            (b.s.profile().name.clone(), b.page())
        };
        // Saved as it was, or with something else changed.
        assert_eq!(save(&mut b, PAGES), ("Work".into(), 2));
        // Its keys came along: the first page's are in their own place.
        assert_eq!(b.s.profile().pages[0].keys.len(), 2);
        // Renamed, it's still the one on show.
        let play = PAGES.replace("Work", "Play");
        assert_eq!(save(&mut b, &play), ("Play".into(), 2));
        // A page fewer: the last there is.
        let short = play.trim_end().trim_end_matches("[[profiles.pages]]");
        assert_eq!(save(&mut b, short), ("Play".into(), 1));
        // A mistake changes nothing.
        assert_eq!(save(&mut b, "profiles = ["), ("Play".into(), 1));
        assert!(b.s.config_error.is_some());
        // Another one put before it, with one taken away after.
        let moved = format!("[[profiles]]\nname = \"New\"\n{}", short.trim_start());
        assert_eq!(save(&mut b, &moved), ("Play".into(), 1));
        assert!(b.s.config_error.is_none());
        // Gone, the deck goes back to where it goes back to.
        b.s.home = 1;
        let first = "[[profiles]]\nname = \"New\"\n[[profiles]]\nname = \"First\"\n";
        assert_eq!(save(&mut b, first), ("First".into(), 0));
    }

    #[cfg(windows)]
    #[test]
    fn what_is_pressed_on_a_dark_hub_does_nothing() {
        let mut b = bench("dark", PAGES);
        b.s.switch_profile("Work");
        // As it is while it's lit.
        b.press(0, true);
        b.press(0, false);
        b.read();
        assert_eq!(b.page(), 1);
        b.s.show_page(0);
        // A plugin's key held as it goes dark is let go for the plugin there and then.
        b.press(3, true);
        b.read();
        assert!(b.s.told_down.contains(&Place::Key(3)));
        b.s.go_dark("test");
        assert!(b.s.told_down.is_empty());
        for _ in 0..40 {
            b.press(0, true);
            b.press(0, false);
        }
        b.s.ignore_input();
        // More that came just before it's lit, the last one held for longer.
        b.press(0, false);
        b.press(0, true);
        b.s.wake();
        assert_eq!(b.s.mods[0].held.iter().filter(|h| **h).count(), 1);
        b.read();
        assert_eq!(b.page(), 0);
        // Letting go of that does nothing either; the next press does what it should.
        b.press(0, false);
        b.read();
        assert_eq!(b.page(), 0);
        b.press(0, true);
        b.press(0, false);
        b.read();
        assert_eq!(b.page(), 1);
    }

    #[cfg(windows)]
    const HELD: &str = r##"
        [[profiles]]
        name = "First"
        [[profiles.keys]]
        key = 0
        action = { hold_keys = "f23" }
        hold = { page = "next" }
        [[profiles.keys]]
        key = 1
        label = "End"
        color = "#00ff00"
        confirm = true
        action = { stopwatch = "start" }
        [[profiles.keys]]
        key = 2
        color = "#00ff00"
        action = { profile = "Second" }
        [[profiles.keys]]
        key = 3
        color = "#00ff00"
        action = { home_assistant = { service = "light.toggle", entity = "light.desk" } }
        [[profiles.keys]]
        key = 4
        action = { pin = "toggle" }
        [[profiles.keys]]
        key = 5
        color = "#00ff00"
        action = { sound = "nothing-here.mp3" }
        [[profiles]]
        name = "Second"
    "##;

    #[cfg(windows)]
    #[test]
    fn some_things_are_done_by_themselves() {
        let mut b = bench(
            "automatic",
            "[[automatic]]\nwhen = \"pinned\"\nstarts = { profile = \"B\" }\nends = { profile = \"A\" }\n\
             [[automatic]]\nwhen = { home = { entity = \"light.a\" } }\nends = { profile = \"C\" }\n\
             [[profiles]]\nname = \"A\"\n[[profiles]]\nname = \"B\"\n[[profiles]]\nname = \"C\"",
        );
        let on_show = |b: &Bench| b.s.profile().name.clone();
        // It's so already: that's no start. Nor is it one while things are being found out.
        b.s.pinned = true;
        b.s.tick_automatic();
        for pinned in [false, true] {
            b.s.pinned = pinned;
            b.s.tick_automatic();
        }
        b.s.automatic_from = Instant::now();
        b.s.tick_automatic();
        assert_eq!(on_show(&b), "A");
        b.s.pinned = false;
        b.s.tick_automatic();
        assert_eq!(on_show(&b), "A");
        // It rests a moment, and then finds what changed meanwhile.
        b.s.pinned = true;
        b.s.tick_automatic();
        assert_eq!(on_show(&b), "A", "still resting");
        b.s.automatic[0].rests = None;
        b.s.tick_automatic();
        assert_eq!(on_show(&b), "B");
        // What Home Assistant doesn't say hasn't ended.
        assert_eq!(b.s.automatic[1].held, None);
    }

    #[cfg(windows)]
    #[test]
    fn a_connection_that_drops_ends_nothing_at_once() {
        let mut b = bench(
            "unsure",
            "[[automatic]]\nwhen = \"streamlabs_streaming\"\nends = { profile = \"B\" }\n\
             [[automatic]]\nwhen = { gpu_over = 99 }\nstarts = { profile = \"B\" }\n\
             [[profiles]]\nname = \"A\"\n[[profiles]]\nname = \"B\"",
        );
        b.s.automatic_from = Instant::now();
        b.s.tick_automatic();
        // The stream was on when Streamlabs was last heard from.
        b.s.automatic[0].held = Some(true);
        b.s.tick_automatic();
        assert_eq!(b.s.profile().name, "A");
        let Some(long_ago) = Instant::now().checked_sub(UNSURE) else {
            return;
        };
        b.s.automatic[0].unsure = Some(long_ago);
        b.s.tick_automatic();
        assert_eq!(b.s.profile().name, "B", "it doesn't come back");
        // What was never read hasn't been under it either.
        assert_eq!(b.s.automatic[1].held, None);
    }

    #[cfg(windows)]
    #[test]
    fn lighting_goes_off_when_asked_again_but_not_by_itself() {
        let red = "{ lighting = { color = \"#ff0000\" } }";
        let mut b = bench(
            "again",
            &format!(
                "[[automatic]]\nwhen = \"pinned\"\nstarts = {{ macro = [{red}] }}\n\
                 [[profiles]]\nname = \"A\"\nkeys = [{{ key = 0, action = {red} }}]"
            ),
        );
        let red = b.s.profile().key(0).unwrap().action.clone().unwrap();
        let off = b.s.lighting;
        // A script's, as a key's.
        assert!(b.s.act(None, &red));
        let lit = b.s.lighting;
        assert_ne!(lit, off);
        assert!(b.s.act(None, &red));
        assert_eq!(b.s.lighting, off);
        // A macro's step, whose key is on another page by now.
        for want in [lit, off] {
            let steps = Effect::Steps(vec![red.clone()]);
            b.s.steps_wait = Some(Instant::now() + Duration::from_secs(60));
            b.s.take_effect(steps).unwrap();
            b.s.start_keys_over();
            b.s.steps_wait = None;
            b.s.run_steps();
            assert_eq!(b.s.lighting, want);
        }
        // Turned further, or by itself: it stays.
        for _ in 0..2 {
            b.s.started = Some(Started::Turn(Turned::Dial, true));
            b.s.act(None, &red);
            assert_eq!(b.s.lighting, lit);
        }
        b.s.started = None;
        b.s.automatic_from = Instant::now();
        b.s.tick_automatic();
        b.s.pinned = true;
        b.s.tick_automatic();
        assert_eq!(b.s.lighting, lit);
        assert!(!b.s.by_itself);
    }

    #[cfg(windows)]
    #[test]
    fn a_dark_hub_does_things_by_itself_and_stays_dark() {
        let mut b = bench(
            "dark",
            "[[automatic]]\nwhen = \"pinned\"\nstarts = { profile = \"B\" }\n\
             [[profiles]]\nname = \"A\"\n[[profiles]]\nname = \"B\"\n\
             [[profiles.keys]]\nkey = 0\ncolor = \"#00ff00\"\naction = { volume = 1 }",
        );
        b.s.automatic_from = Instant::now();
        b.s.tick_automatic();
        b.s.go_dark("the monitors turned off");
        let told = b.s.tray_shows();
        b.s.pinned = true;
        b.s.tick_automatic();
        assert_eq!(b.s.profile().name, "B");
        assert!(b.s.tray_shows() != told, "the tray wouldn't hear of it");
        let green = |p: Option<image::RgbImage>| {
            p.is_some_and(|p| p.pixels().any(|p| p[1] > 150 && p[0] < 90))
        };
        assert!(!green(b.shown(0)), "it lit up");
        b.s.wake();
        assert!(green(b.shown(0)), "it isn't shown");
    }

    #[cfg(windows)]
    #[test]
    fn a_change_in_settings_leaves_the_jobs_and_the_last_profile() {
        let text = "[[profiles]]\nname = \"A\"\n[profiles.knobs.left]\nlabel = \"One\"\n\
             turn = { volume = 1 }\njobs = [{ label = \"Two\", turn = { scroll = 1 } }, \
             { label = \"Three\", turn = { mic = 1 } }]\n[[profiles]]\nname = \"B\"";
        let mut b = bench("jobs-kept", text);
        let (tell, _told) = std::sync::mpsc::channel();
        let label = |b: &Bench| {
            let p = &b.s.cfg.profiles[0];
            p.knobs[&KnobPos::Left].label.clone().unwrap()
        };
        b.s.next_job(Some(KnobPos::Left));
        b.s.next_job(Some(KnobPos::Left));
        b.s.switch_profile("B");
        assert_eq!(label(&b), "Three");
        let renamed = text.replace("name = \"A\"", "name = \"First\"");
        std::fs::write(&b.s.config_path, renamed).unwrap();
        b.s.reload(&tell);
        assert_eq!(label(&b), "Three");
        b.s.last_profile().unwrap();
        assert_eq!(b.s.profile().name, "First");
        // One more, and it starts over; with other jobs, it does too.
        b.s.next_job(Some(KnobPos::Left));
        assert_eq!(label(&b), "One");
    }

    #[cfg(windows)]
    #[test]
    fn a_held_key_goes_on_until_its_let_go() {
        let mut b = bench(
            "repeat",
            "[[profiles]]\nname = \"A\"\n\
             [[profiles.keys]]\nkey = 0\nrepeat = 30\naction = { stopwatch = \"start\" }\n\
             [[profiles.keys]]\nkey = 1\nrepeat = 30\naction = { macro = [{ wait = 5000 }, { wait = 5000 }] }",
        );
        // Each press starts or pauses it, so how often it acted shows.
        let mut flips = 0;
        let mut was = false;
        b.press(0, true);
        b.read();
        let since = Instant::now();
        while since.elapsed() < Duration::from_millis(900) {
            b.s.tick_gestures();
            let on = b.s.stopwatch.since.is_some();
            flips += i32::from(on != was);
            was = on;
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!((5..=35).contains(&flips), "{flips}");
        // The computer is locked: that's as good as letting go.
        b.s.set_locked(true);
        b.s.set_locked(false);
        std::thread::sleep(Duration::from_millis(50));
        b.s.tick_gestures();
        assert_eq!(b.s.stopwatch.since.is_some(), was);
        // A macro isn't started again while it runs.
        b.press(1, true);
        b.read();
        std::thread::sleep(Duration::from_millis(500));
        assert!(!b.s.steps.is_empty());
        let one = b.s.steps.len();
        b.s.tick_gestures();
        assert_eq!(b.s.steps.len(), one);
    }

    #[cfg(windows)]
    #[test]
    fn keys_stay_down_as_long_as_the_control_does() {
        let mut b = bench("held", HELD);
        let held = |b: &Bench| b.s.runner.holding();
        b.press(0, true);
        b.read();
        assert_eq!(held(&b), [Pressable::Key(0)]);
        // However long: it's no hold.
        std::thread::sleep(Duration::from_millis(600));
        b.s.tick_gestures();
        assert_eq!(held(&b), [Pressable::Key(0)]);
        b.press(0, false);
        b.read();
        assert!(held(&b).is_empty());
        // Nothing is left down when what holds it goes: the profile, the light, the module.
        let ways: [fn(&mut Bench); 4] = [
            |b| b.s.switch_profile("Second"),
            |b| b.s.go_dark("test"),
            |b| b.s.show_page(0),
            |b| {
                let gone = Event::Keys([false; 15]);
                b.pad.send(gone).unwrap();
                b.read();
            },
        ];
        for (i, way) in ways.into_iter().enumerate() {
            b.press(0, true);
            b.read();
            assert_eq!(held(&b).len(), 1, "{i}");
            way(&mut b);
            if i == 2 {
                // It's on that page already: the key is held still.
                assert_eq!(held(&b).len(), 1);
                b.s.let_go();
            }
            assert!(held(&b).is_empty(), "{i}");
            b.press(0, false);
            b.s.wake();
            b.read();
            b.s.switch_profile("First");
        }
    }

    #[cfg(windows)]
    const HOLDING_MACRO: &str = r##"
        [[profiles]]
        name = "First"
        [[profiles.keys]]
        key = 0
        action = { macro = [{ hold_keys = "f23" }, { wait = 300 }, { hold_keys = "f24" }, { game_keys = "f22" }, { wait = 300 }] }
        [[profiles.keys]]
        key = 1
        action = { macro = [{ hold_keys = "f23" }, { let_go = "all" }, { wait = 300 }, { hold_keys = "f24" }] }
        [[profiles.keys]]
        key = 2
        action = { macro = [{ wait = 300 }, { stopwatch = "start" }] }
        [[profiles]]
        name = "Second"
        [[profiles.keys]]
        key = 0
        action = { stopwatch = "start" }
    "##;

    /// Press key `k` and let it go.
    #[cfg(windows)]
    fn tap(b: &mut Bench, k: usize) {
        b.press(k, true);
        b.press(k, false);
        b.read();
    }

    /// Run macro steps as the service does until `done`.
    #[cfg(windows)]
    fn until(b: &mut Bench, done: impl Fn(&Bench) -> bool) {
        let since = Instant::now();
        while !done(b) {
            assert!(since.elapsed().as_secs() < 10, "it never came");
            std::thread::sleep(Duration::from_millis(5));
            b.s.run_steps();
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_locked_pc_leaves_the_hub_without_effect() {
        let mut b = bench("locked", HOLDING_MACRO);
        b.s.switch_profile("Second");
        let runs = |b: &Bench| b.s.stopwatch.since.is_some();
        b.press(0, true);
        b.read();
        b.s.set_locked(true);
        // Let go once it's locked, a key does nothing either.
        let before = runs(&b);
        b.press(0, false);
        b.read();
        tap(&mut b, 0);
        assert_eq!(runs(&b), before);
        assert!(b.s.marks[0].is_some(), "the key says it didn't work");
        b.s.set_locked(false);
        tap(&mut b, 0);
        assert_ne!(runs(&b), before);
    }

    #[cfg(windows)]
    #[test]
    fn the_last_profile_comes_back() {
        let mut b = bench(
            "before",
            r#"
            [[profiles]]
            name = "a"
            keys = [{ key = 0, action = { last_profile = true } }]
            [[profiles]]
            name = "b"
            keys = [{ key = 0, action = { last_profile = true } }]
            [[profiles]]
            name = "c"
        "#,
        );
        tap(&mut b, 0);
        assert_eq!(b.s.profile().name, "a", "nowhere to go back to");
        assert!(b.s.marks[0].is_some());
        b.s.switch_profile("c");
        b.s.switch_profile("b");
        for to in ["c", "b", "c"] {
            b.s.last_profile().unwrap();
            assert_eq!(b.s.profile().name, to);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_knobs_press_goes_on_to_its_next_job() {
        let mut b = bench(
            "jobs",
            r#"
            [[profiles]]
            name = "a"
            knobs.left = { label = "One", turn = { scroll = 1 }, jobs = [{ label = "Two", turn = { profile = "b" } }] }
            [[profiles]]
            name = "b"
        "#,
        );
        let label = |b: &Bench| b.s.profile().knobs[&KnobPos::Left].label.clone().unwrap();
        let press = b.s.profile().knobs[&KnobPos::Left].press.clone().unwrap();
        b.s.try_act(&press).unwrap();
        assert_eq!(label(&b), "Two");
        // Turning it does what it's on now, and it's still on it when its profile is back.
        let turn = b.s.profile().knobs[&KnobPos::Left].turn.clone().unwrap();
        b.s.try_act(&turn.action(true)).unwrap();
        assert_eq!(b.s.profile().name, "b");
        b.s.switch_profile("a");
        assert_eq!(label(&b), "Two");
        b.s.try_act(&press).unwrap();
        assert_eq!(label(&b), "One");
    }

    #[cfg(windows)]
    #[test]
    fn only_a_key_for_an_app_brings_it_forward() {
        let mut b = bench(
            "raise",
            r#"
            [[profiles]]
            name = "a"
            keys = [
              { key = 0, action = { run = "x.exe" }, running = "x", hold = { run = "y.exe" } },
              { key = 1, action = { run = "x.exe" }, running = "x", start_again = true },
              { key = 2, action = { run = "x.exe" } },
              { key = 3, action = { run = ["C:\\x.exe", "a page"] }, running = "x" },
              { key = 4, action = { run = ["starts.exe", "x"] }, running = "x" },
            ]
        "#,
        );
        let raises = |b: &mut Bench, key: u8, program: &str| {
            b.s.acting = Some(Pressable::Key(key));
            let run = Action::Run(crate::config::RunSpec::Program(program.into()));
            b.s.app_to_raise(&run).is_some()
        };
        assert!(raises(&mut b, 0, "x.exe"));
        assert!(!raises(&mut b, 0, "y.exe"), "what holding it does");
        assert!(!raises(&mut b, 1, "x.exe"), "asked to start it again");
        assert!(!raises(&mut b, 2, "x.exe"), "a program, not an app");
        let own = |b: &mut Bench, key: u8| {
            b.s.acting = Some(Pressable::Key(key));
            let does = b.s.profile().key(key).unwrap().action.clone().unwrap();
            b.s.app_to_raise(&does).is_some()
        };
        assert!(!own(&mut b, 3), "it has a page to open");
        assert!(own(&mut b, 4), "started by another program");
    }

    #[cfg(windows)]
    #[test]
    fn a_second_press_stops_a_macro() {
        let mut b = bench("stops", HOLDING_MACRO);
        // What it holds goes up, and nothing starts over, not even once the key is up.
        tap(&mut b, 0);
        assert_eq!(b.s.runner.holding(), [Pressable::Macro]);
        tap(&mut b, 0);
        assert!(b.s.steps.is_empty() && b.s.steps_wait.is_none());
        assert!(b.s.runner.holding().is_empty());
        // The press after that starts it again.
        tap(&mut b, 0);
        assert_eq!(b.s.runner.holding(), [Pressable::Macro]);
        // One that waits for its turn is taken out, and the one that runs goes on.
        tap(&mut b, 2);
        tap(&mut b, 2);
        assert_eq!(b.s.runner.holding(), [Pressable::Macro]);
        assert!(b.s.steps.iter().all(|s| s.by == Some(Pressable::Key(0))));
        // Stopping the one that runs lets the next begin.
        tap(&mut b, 2);
        tap(&mut b, 0);
        assert!(b.s.runner.holding().is_empty());
        until(&mut b, |b| b.s.steps.is_empty());
        assert!(b.s.stopwatch.since.is_some());
        // On another profile it stops it, too, and does what it does there; other keys don't.
        tap(&mut b, 0);
        b.s.switch_profile("Second");
        tap(&mut b, 1);
        assert_eq!(b.s.runner.holding(), [Pressable::Macro]);
        let since = b.s.stopwatch.since;
        tap(&mut b, 0);
        assert!(b.s.steps.is_empty() && b.s.runner.holding().is_empty());
        assert_ne!(b.s.stopwatch.since, since);
    }

    #[cfg(windows)]
    const DIAL_MACROS: &str = r##"
        [[profiles]]
        name = "turns"
        [profiles.dial]
        turn = { clockwise = { macro = [{ hold_keys = "f23" }, { wait = 10000 }] }, anticlockwise = { stopwatch = "start" } }
        press = { stopwatch = "start" }
        [[profiles]]
        name = "menu"
        [[profiles.dial.menu]]
        label = "A"
        action = { macro = [{ hold_keys = "f23" }, { wait = 10000 }] }
        [[profiles.dial.menu]]
        label = "B"
        action = { macro = [{ hold_keys = "f24" }, { wait = 10000 }] }
        [[profiles]]
        name = "nothing"
    "##;

    #[cfg(windows)]
    fn on_dial(b: &mut Bench, events: &[Event]) {
        for e in events {
            b.dial.send(e.clone()).unwrap();
            b.read();
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_macro_a_turn_started_can_be_stopped() {
        let mut b = bench("turns", DIAL_MACROS);
        let (on, back) = (Event::DialTurn(Dir::Right), Event::DialTurn(Dir::Left));
        let push = [Event::DialPress, Event::DialRelease];
        // More notches don't pile up.
        on_dial(&mut b, &[on.clone(), on.clone(), on.clone()]);
        assert_eq!(b.s.runner.holding(), [Pressable::Macro]);
        assert_eq!(b.s.steps.len(), 1);
        // The other way stops it, and does nothing else. The notch after that does.
        on_dial(&mut b, std::slice::from_ref(&back));
        assert!(b.s.steps.is_empty() && b.s.steps_wait.is_none());
        assert!(b.s.runner.holding().is_empty() && b.s.stopwatch.since.is_none());
        on_dial(&mut b, std::slice::from_ref(&back));
        assert!(b.s.stopwatch.since.is_some());
        // So does a press.
        let since = b.s.stopwatch.since;
        on_dial(&mut b, std::slice::from_ref(&on));
        assert_eq!(b.s.runner.holding(), [Pressable::Macro]);
        on_dial(&mut b, &push);
        assert!(b.s.steps.is_empty() && b.s.runner.holding().is_empty());
        assert_eq!(b.s.stopwatch.since, since);
    }

    #[cfg(windows)]
    #[test]
    fn a_menu_line_stops_only_its_own_macro() {
        let mut b = bench("menu-lines", DIAL_MACROS);
        b.s.switch_profile("menu");
        let push = [Event::DialPress, Event::DialRelease];
        on_dial(&mut b, &push);
        let a = b.s.runner.held_by(Pressable::Macro);
        assert_eq!((a.len(), b.s.steps.len()), (1, 1));
        // The second line's waits its turn; pressed again, it's taken out.
        on_dial(&mut b, &[Event::DialTurn(Dir::Right)]);
        on_dial(&mut b, &push);
        assert_eq!(b.s.steps.len(), 4);
        on_dial(&mut b, &push);
        assert_eq!(b.s.steps.len(), 1);
        assert_eq!(b.s.runner.held_by(Pressable::Macro), a);
        // One that moves is still the same, and one that's gone ends.
        let cfg = |menu: &str| {
            let head = "[[profiles]]\nname = \"menu\"\n";
            Config::parse(&format!("{head}{menu}")).unwrap()
        };
        let line = |n: &str, key: &str| {
            format!(
                "[[profiles.dial.menu]]\nlabel = \"{n}\"\naction = {{ macro = [{{ hold_keys = \"{key}\" }}, {{ wait = 10000 }}] }}\n"
            )
        };
        let (first, second) = (line("A", "f23"), line("B", "f24"));
        b.s.follow_macros(&cfg(&format!("{second}{first}")));
        let at = b.s.steps[0].of.as_ref().unwrap().by;
        assert_eq!(at, Started::Press(Pressable::Dial, Some(1)));
        b.s.follow_macros(&cfg(&format!("{first}{second}")));
        assert!(!b.s.steps.is_empty());
        b.s.steps[0].of.as_mut().unwrap().by = Started::Press(Pressable::Dial, Some(0));
        b.s.follow_macros(&cfg(&second));
        assert!(b.s.steps.is_empty() && b.s.runner.holding().is_empty());
        on_dial(&mut b, &[Event::DialTurn(Dir::Left)]);
        on_dial(&mut b, &push);
        assert_eq!(b.s.runner.held_by(Pressable::Macro), a);
        on_dial(&mut b, &[Event::DialTurn(Dir::Right)]);
        on_dial(&mut b, &push);
        // Back on the first, a press stops that one, and the second's gets its turn.
        on_dial(&mut b, &[Event::DialTurn(Dir::Left)]);
        on_dial(&mut b, &push);
        until(&mut b, |b| b.s.runner.is_holding(Pressable::Macro));
        assert_ne!(b.s.runner.held_by(Pressable::Macro), a);
        on_dial(&mut b, &[Event::DialTurn(Dir::Right)]);
        on_dial(&mut b, &push);
        assert!(b.s.steps.is_empty() && b.s.runner.holding().is_empty());
        // Where turning does nothing, it still stops what it started elsewhere.
        b.s.switch_profile("turns");
        on_dial(&mut b, &[Event::DialTurn(Dir::Right)]);
        assert!(b.s.runner.is_holding(Pressable::Macro));
        b.s.switch_profile("nothing");
        on_dial(&mut b, &[Event::DialTurn(Dir::Right)]);
        assert!(b.s.steps.is_empty() && b.s.runner.holding().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn a_macro_nothing_can_stop_any_more_ends() {
        let mut b = bench("unplugged", HOLDING_MACRO);
        // Another module that goes away is none of its business; its own is.
        tap(&mut b, 0);
        b.s.mods.retain(|a| a.module.model != Model::DialEncoder);
        b.s.let_go_of_module();
        b.s.run_steps();
        assert_eq!(b.s.runner.holding(), [Pressable::Macro]);
        let pad = b.s.mods.pop().unwrap();
        b.s.let_go_of_module();
        b.s.run_steps();
        assert!(b.s.steps.is_empty() && b.s.runner.holding().is_empty());
        b.s.mods.push(pad);
        // Renamed, it's still the same profile; gone, its macro is over.
        tap(&mut b, 0);
        let renamed = HOLDING_MACRO.replace("First", "Renamed");
        let to = Config::parse(&renamed).unwrap();
        b.s.follow_macros(&to);
        b.s.cfg = to;
        assert_eq!(b.s.runner.holding(), [Pressable::Macro]);
        tap(&mut b, 0);
        assert!(b.s.steps.is_empty());
        tap(&mut b, 0);
        assert!(!b.s.steps.is_empty());
        b.s.follow_macros(&Config::parse("[[profiles]]\nname = \"Second\"").unwrap());
        assert!(b.s.steps.is_empty() && b.s.runner.holding().is_empty());
        // One a program ran stops when a program says so.
        let steps = Action::Macro(vec![Action::HoldKeys("f23".into()), Action::Wait(10000)]);
        b.s.answer(Call::Run(steps)).unwrap();
        assert_eq!(b.s.runner.holding(), [Pressable::Macro]);
        assert_eq!(b.s.answer(Call::Stop).unwrap()["stopped"], true);
        assert!(b.s.steps.is_empty() && b.s.runner.holding().is_empty());
        assert_eq!(b.s.answer(Call::Stop).unwrap()["stopped"], false);
        // One it pressed a key for stops when that is pressed again.
        for (n, held) in [(1, 1), (2, 0)] {
            let control = Pressable::Key(0);
            let how = How::Press;
            b.s.answer(Call::Press { control, how }).unwrap();
            assert_eq!(b.s.runner.holding().len(), held, "press {n}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_long_macro_without_waits_can_be_stopped() {
        let mut b = bench(
            "long",
            &format!(
                "[[profiles]]\nname = \"a\"\n[[profiles.keys]]\nkey = 0\naction = {{ macro = [{}] }}",
                vec![r#"{ game_keys = "f22" }"#; 40].join(", ")
            ),
        );
        tap(&mut b, 0);
        assert!(b.s.steps.len() > 30, "{}", b.s.steps.len());
        tap(&mut b, 0);
        assert!(b.s.steps.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn a_macro_holds_keys_for_the_steps_after() {
        let mut b = bench("holds", HOLDING_MACRO);
        let held = |b: &Bench| b.s.runner.held_by(Pressable::Macro).to_vec();
        const F23: u16 = 0x86;
        const F24: u16 = 0x87;
        // They're the macro's, not the key's: letting go of that, or another profile, changes
        // nothing, as the rest of the macro runs too.
        tap(&mut b, 0);
        assert_eq!(b.s.runner.holding(), [Pressable::Macro]);
        assert_eq!(held(&b), [F23]);
        b.s.switch_profile("Second");
        assert_eq!(held(&b), [F23]);
        // One more is held along with the first, and pressing others leaves both.
        until(&mut b, |b| b.s.steps.len() == 1);
        assert_eq!(held(&b), [F23, F24]);
        // They go up at the end.
        until(&mut b, |b| b.s.steps.is_empty());
        assert!(b.s.runner.holding().is_empty());

        // Or sooner, where a step says so.
        b.s.switch_profile("First");
        tap(&mut b, 1);
        assert!(held(&b).is_empty() && !b.s.steps.is_empty());
        until(&mut b, |b| b.s.steps.is_empty());
        assert!(held(&b).is_empty());

        // A macro pressed meanwhile waits its turn, and has nothing held for it.
        tap(&mut b, 0);
        tap(&mut b, 2);
        until(&mut b, |b| held(b).is_empty());
        assert!(!b.s.steps.is_empty());
        until(&mut b, |b| b.s.steps.is_empty());
        assert!(b.s.stopwatch.since.is_some());

        // Nothing stays down when the rest of a macro is dropped.
        tap(&mut b, 0);
        assert_eq!(held(&b), [F23]);
        b.s.go_dark("test");
        assert!(held(&b).is_empty() && b.s.steps.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn a_macro_that_cant_hold_its_keys_stops_there() {
        // No keyboard layout has this one, so it can't be pressed.
        let text = HOLDING_MACRO.replace(
            r#"{ hold_keys = "f23" }, { wait"#,
            r#"{ hold_keys = "☃" }, { wait"#,
        );
        let mut b = bench("cant-hold", &text);
        b.press(0, true);
        b.read();
        assert!(b.s.steps.is_empty() && b.s.steps_wait.is_none());
        assert!(b.s.runner.holding().is_empty());
        assert!(b.s.trouble.is_some());
    }

    #[cfg(windows)]
    #[test]
    fn a_key_that_asks_first_waits_for_a_second_press() {
        let mut b = bench("asks", HELD);
        let runs = |b: &Bench| b.s.stopwatch.since.is_some();
        let press = |b: &mut Bench, k| {
            b.press(k, true);
            b.press(k, false);
            b.read();
        };
        press(&mut b, 1);
        assert!(!runs(&b));
        let asks = b.shown(1).unwrap();
        assert!(has(&asks, ASKING_COLOR.0) && !has(&asks, [0, 255, 0]));
        press(&mut b, 1);
        assert!(runs(&b));
        assert!(has(&b.shown(1).unwrap(), [0, 255, 0]));
        // Unanswered, it goes back to how it was, and the next press asks again.
        press(&mut b, 1);
        b.s.asking[1] = Instant::now().checked_sub(Duration::from_millis(1));
        b.s.expire_marks();
        assert!(has(&b.shown(1).unwrap(), [0, 255, 0]));
        press(&mut b, 1);
        assert!(runs(&b));
        // Another profile forgets the question.
        b.s.switch_profile("Second");
        assert_eq!(b.s.asking, [None; 15]);
    }

    #[cfg(windows)]
    const CLAUDE: &str = r##"
        [claude]
        enabled = true
        answer = true
        [[profiles]]
        name = "First"
        [[profiles.keys]]
        key = 0
        show = "claude"
        action = { claude = "open" }
        [[profiles.keys]]
        key = 1
        label = "Allow"
        action = { claude = "allow" }
        [[profiles.keys]]
        key = 2
        label = "Deny"
        action = { claude = "deny" }
        [[profiles.keys]]
        key = 3
        show = "claude"
        session = "other"
        [[profiles]]
        name = "Second"
    "##;

    #[cfg(windows)]
    #[test]
    fn what_claude_asks_is_allowed_by_a_second_press_that_was_meant() {
        use crate::claude::News;
        const ASKS: [u8; 3] = [0xFF, 0xB0, 0x20];
        let mut b = bench("claude", CLAUDE);
        let tell = |b: &mut Bench, event: &str, what: Option<&str>| {
            let news = News {
                event: event.into(),
                session: "s".into(),
                folder: "C:/Code/app".into(),
                call: Some("c".into()),
                what: what.map(str::to_owned),
                waits: true,
                ..News::default()
            };
            b.s.answer(Call::Claude(Box::new(news))).unwrap()["wait"].as_u64()
        };
        let press = |b: &mut Bench, k| {
            b.press(k, true);
            b.press(k, false);
            b.read();
        };
        let read = |b: &mut Bench| {
            let a = b.s.allowing[1].as_mut().unwrap();
            a.since = a.since.checked_sub(UNREAD).unwrap();
        };
        let heard = |b: &mut Bench, id| b.s.answer(Call::ClaudeAnswer(id)).unwrap();
        tell(&mut b, "UserPromptSubmit", None);
        let working = b.shown(0).unwrap();
        // Another project's key stays as it is.
        let other = b.shown(3).unwrap();
        let id = tell(&mut b, "PermissionRequest", Some("cargo test")).unwrap();
        assert!(!has(&working, ASKS) && has(&b.shown(0).unwrap(), ASKS));
        assert_eq!(b.shown(3).unwrap(), other);

        // The first press shows it, and so does a slip right after; a program can't press it.
        press(&mut b, 1);
        press(&mut b, 1);
        assert!(has(&b.shown(1).unwrap(), ASKS));
        assert_eq!(heard(&mut b, id), json!({ "waiting": true }));
        for how in [How::Press, How::Hold] {
            let control = Pressable::Key(1);
            assert!(b.s.answer(Call::Press { control, how }).is_err());
        }
        let allow = Action::Claude(ClaudeDo::Allow);
        assert!(b.s.answer(Call::Run(allow)).is_err());
        // Nor cover it with a message.
        let message = api::Message {
            key: 1,
            text: Some("ls".into()),
            seconds: 10,
            color: None,
        };
        b.s.answer(Call::Message(message)).unwrap();
        assert!(has(&b.shown(1).unwrap(), ASKS));
        b.s.messages[1] = None;
        read(&mut b);
        press(&mut b, 1);
        assert_eq!(heard(&mut b, id), json!({ "allow": true }));
        assert!(!has(&b.shown(1).unwrap(), ASKS) && !has(&b.shown(0).unwrap(), ASKS));

        // Answered in Claude Code meanwhile: the key lets go of it.
        tell(&mut b, "PermissionRequest", Some("cargo test")).unwrap();
        press(&mut b, 1);
        tell(&mut b, "PostToolUse", None);
        b.s.expire_marks();
        assert_eq!(b.s.allowing[1], None);

        // What doesn't fit on the key isn't allowed from it, however often it's pressed.
        for what in [None, Some("x".repeat(150))] {
            let id = tell(&mut b, "PermissionRequest", what.as_deref()).unwrap();
            press(&mut b, 1);
            press(&mut b, 1);
            assert_eq!(b.s.allowing[1], None);
            assert_eq!(heard(&mut b, id), json!({ "waiting": true }));
            press(&mut b, 2);
            assert_eq!(heard(&mut b, id), json!({ "allow": false }));
        }

        // Another profile forgets what was shown.
        let id = tell(&mut b, "PermissionRequest", Some("ls")).unwrap();
        press(&mut b, 1);
        b.s.switch_profile("Second");
        assert_eq!(b.s.allowing[1], None);
        assert_eq!(heard(&mut b, id), json!({ "waiting": true }));

        b.s.cfg.claude.enabled = false;
        assert!(b.s.answer(Call::ClaudeAnswer(id)).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_key_says_when_it_did_not_work() {
        let mut b = bench("fails", HELD);
        // Whatever other tests ran into meanwhile isn't this one's.
        crate::trouble::take();
        let press = |b: &mut Bench, k| {
            b.press(k, true);
            b.press(k, false);
            b.read();
        };
        let red = [229, 57, 53];
        press(&mut b, 3);
        assert!(b.s.marks[3].is_some());
        let marked = b.shown(3).unwrap();
        assert!(has(&marked, red) && has(&marked, [0, 255, 0]));
        assert!(b.s.trouble.as_ref().unwrap().0.contains("Home Assistant"));
        b.s.marks[3] = Instant::now().checked_sub(Duration::from_millis(1));
        b.s.expire_marks();
        assert!(!has(&b.shown(3).unwrap(), red));
        // Found out later, on another thread: it's put on the key that asked.
        press(&mut b, 5);
        let until = Instant::now() + Duration::from_secs(5);
        while b.s.marks[5].is_none() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(20));
            b.s.hear_of_trouble();
        }
        assert!(has(&b.shown(5).unwrap(), red));
        // What works leaves no mark.
        press(&mut b, 4);
        assert!(b.s.marks[4].is_none());
    }

    #[cfg(windows)]
    #[test]
    fn a_pinned_profile_stays() {
        let text = HELD.replace("name = \"Second\"", "name = \"Second\"\napps = [\"never\"]");
        let mut b = bench("pinned", &text);
        assert_eq!(b.s.why()["because"], "home");
        b.press(4, true);
        b.press(4, false);
        b.read();
        assert!(b.s.pinned);
        assert_eq!(b.s.why()["because"], "pinned");
        assert_eq!(b.s.dots_now()[4], Some(Dot::Green));
        b.s.last_window = None;
        b.s.follow_app();
        assert_eq!(b.s.last_window, None);
        // Picked by hand, another is on show, and stays then.
        b.s.switch_profile("Second");
        assert_eq!(b.s.profile().name, "Second");
        assert_eq!(b.s.status_json()["pinned"], true);
        b.s.set_pinned(false);
        assert_eq!(b.s.profile().name, "Second");
        b.s.set_follow(false);
        assert_eq!(b.s.why()["because"], "not_following");
    }

    #[cfg(windows)]
    #[test]
    fn after_sleep_the_modules_are_set_up_once_more() {
        let mut b = bench("slept", HELD);
        b.s.go_dark("the monitors turned off");
        b.s.wake();
        assert!(b.s.set_up_at.is_none());
        b.s.go_dark("the monitors turned off");
        b.s.go_dark(GOING_TO_SLEEP);
        b.s.wake();
        let at = b.s.set_up_at.unwrap();
        b.s.set_up_again();
        assert_eq!(b.s.set_up_at, Some(at));
        b.s.set_up_at = Some(Instant::now());
        b.s.set_up_again();
        assert!(b.s.set_up_at.is_none() && !b.s.slept);
    }

    #[test]
    fn a_stopwatch_counts_pauses_and_goes_on() {
        let mut w = Stopwatch::default();
        let shown = |w: &Stopwatch| match w.view() {
            View::Reading {
                value,
                caption,
                dim,
                ..
            } => (value, caption, dim),
            _ => unreachable!(),
        };
        assert_eq!(shown(&w), ("0:00".into(), "STOPWATCH".into(), true));
        w.press();
        w.before = Duration::from_millis(83_900);
        assert_eq!(shown(&w), ("1:23".into(), "STOPWATCH".into(), false));
        w.press();
        assert_eq!(shown(&w).1, "PAUSED");
        w.press();
        assert!(!shown(&w).2);
    }

    #[cfg(windows)]
    #[test]
    fn a_slider_moved_in_the_dark_counts_from_where_it_ended_up() {
        let mut b = bench("dark-slider", PAGES);
        let (sliders, from_sliders) = std::sync::mpsc::channel();
        let port = Port::page(Model::Slider5, b.shared.clone(), from_sliders);
        b.s.mods.push(Attached::new(port));
        let i = b.s.mods.len() - 1;
        b.s.mods[i].faders = Some([10, 20, 30, 40, 50].map(Slider::at));
        b.s.fader_queue.moved(FaderNo::from_index(4).unwrap(), 50);
        b.s.go_dark("test");
        sliders.send(Event::Sliders([90, 20, 30, 40, 50])).unwrap();
        b.s.ignore_input();
        assert_eq!(b.s.fader_queue.waiting, [None; 5]);
        // It stands at 90 now: only what moves from there is a move.
        let faders = &mut b.s.mods[i].faders;
        assert!(moved_sliders(faders, [90, 20, 30, 40, 50], Instant::now()).is_empty());
        assert_eq!(
            moved_sliders(faders, [80, 20, 30, 40, 50], Instant::now()).len(),
            1
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_module_that_wont_take_a_picture_is_let_go_and_waited_for() {
        let mut b = bench("let-go", PAGES);
        let a = b.s.mods.remove(0);
        let path = a.module.path.clone();
        let wont = || Err(misterhub_device::Error::Unsupported("Keypad").into());
        assert!(b.s.kept(&a, "drawing", Ok(())));
        assert!(b.s.kept(&a, "drawing", Err(anyhow::anyhow!("a bad picture"))));
        assert!(!b.s.failing.contains_key(&path));
        assert!(!b.s.kept(&a, "drawing", wont()));
        assert_eq!(b.s.failing[&path].times, 1);
        // Set up again and failing again soon after, it's waited for longer.
        assert!(!b.s.kept(&a, "drawing", wont()));
        assert_eq!(b.s.failing[&path].times, 2);
        // After a while of working, that's over.
        let w = b.s.failing[&path];
        assert!(!w.is_over(w.next + STEADY - Duration::from_millis(1)));
        assert!(w.is_over(w.next + STEADY));
        // Only the module that wouldn't take it goes: here the dial, on its next redraw.
        b.s.mods.insert(0, a);
        b.s.redraw(Model::DialEncoder, "drawing", |_, _| wont());
        let left: Vec<_> = b.s.mods.iter().map(|a| a.module.model).collect();
        assert_eq!(left, [Model::Keypad15]);
    }

    #[cfg(windows)]
    #[test]
    fn a_start_on_a_backup_says_why_and_takes_the_config_once_it_works() {
        let mut b = bench("on-backup", PAGES);
        let path = b.s.config_path.clone();
        std::fs::write(&path, "profiles = [").unwrap();
        b.s = Service::new(Start {
            cfg: Config::parse(PAGES).unwrap(),
            changed: mtime(&path),
            config_path: path.clone(),
            problem: Some("it's broken".into()),
        })
        .unwrap();
        assert_eq!(b.s.status().error.as_deref(), Some("it's broken"));
        assert_eq!(b.s.config_mtime, mtime(&path));
        std::fs::write(&path, "[[profiles]]\nname = \"Mended\"\n").unwrap();
        let (tell, told) = std::sync::mpsc::channel();
        b.s.reload(&tell);
        let now: Status = told.try_iter().last().unwrap();
        assert_eq!((now.active.as_str(), now.error), ("Mended", None));
    }

    #[test]
    fn previews_have_names_that_are_files_and_their_own() {
        let mut taken = Vec::new();
        let mut name = |p| preview_name(p, &mut taken);
        assert_eq!(name("Chrome"), "Chrome");
        assert_eq!(name("chrome: YouTube"), "chrome_ YouTube");
        assert_eq!(name("chrome/ YouTube"), "chrome_ YouTube 2");
        assert_eq!(name("CHROME"), "CHROME 2");
        assert_eq!(name("Chrome 2"), "Chrome 2 2");
        assert_eq!(name("../x"), "___x");
    }

    #[cfg(windows)]
    #[test]
    fn a_preview_goes_on_past_what_it_cant_draw() {
        let dir = std::env::temp_dir().join(format!("misterhub-preview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let text = r#"
            [[profiles]]
            name = "a: b"
            [[profiles.keys]]
            key = 0
            image = "gone.png"
            [[profiles]]
            name = "c"
        "#;
        let cfg = Config::parse(text).unwrap();
        // The first one's file can't be written: there's a folder in its place.
        std::fs::create_dir_all(dir.join("a_ b-keys.png")).unwrap();
        let e = preview(&cfg, &dir).unwrap_err();
        assert_eq!(e.to_string(), "couldn't draw a: b");
        assert!(dir.join("c-keys.png").is_file());
        std::fs::remove_dir(dir.join("a_ b-keys.png")).unwrap();
        preview(&cfg, &dir).unwrap();
        assert!(dir.join("a_ b-keys.png").metadata().unwrap().len() > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn sliders_dont_trail_behind_the_hand() {
        let text = "[[profiles]]\nname = \"First\"\n[[profiles]]\nname = \"Second\"\n";
        let mut b = bench("slides", text);
        for i in 0..20u8 {
            b.pad
                .send(Event::Sliders([i * 5, 101, 101, 101, 101]))
                .unwrap();
        }
        b.press(3, true);
        b.s.poll_input();
        assert!(b.s.fader_queue.waiting[0].is_some());
        assert!(b.s.mods[0].held[3], "every report that waited is read");
        // It was on its way for this profile, not for the next.
        b.s.switch_profile("Second");
        assert!(b.s.fader_queue.waiting[0].is_none());
    }

    #[cfg(windows)]
    #[test]
    fn a_picked_profile_stays_over_the_same_program() {
        let mut b = bench(
            "picked",
            "[[profiles]]\nname = \"First\"\n[[profiles]]\nname = \"Second\"\n",
        );
        let Some(front) = foreground::current().filter(|w| !w.is_passing() && !w.exe.is_empty())
        else {
            return;
        };
        b.s.last_window = None;
        b.s.switch_profile("Second");
        assert_eq!(b.s.held_for.as_deref(), Some(front.exe.as_str()));
        // Whatever makes it look afresh (a saved change, waking).
        b.s.last_window = None;
        b.s.follow_app();
        if b.s
            .last_window
            .as_ref()
            .is_some_and(|(exe, _)| *exe == front.exe)
        {
            assert!(b.s.held_for.is_some());
        }
    }

    #[cfg(windows)]
    #[test]
    fn whats_asked_while_dark_is_done_once_lit() {
        let mut b = bench("later", HELD);
        let (status, _told) = std::sync::mpsc::channel();
        b.s.go_dark("test");
        b.s.command(Command::FollowApps(false), &status);
        assert!(b.s.follow);
        let (tx, rx) = std::sync::mpsc::channel();
        b.s.command(Command::Api(Call::Status, tx), &status);
        assert!(rx.recv().unwrap().unwrap_err().contains("dark"));
        b.s.wake();
        for c in std::mem::take(&mut b.s.once_lit) {
            b.s.command(c, &status);
        }
        assert!(!b.s.follow);
    }

    #[cfg(windows)]
    #[test]
    fn a_control_without_that_action_isnt_left_as_the_one_acting() {
        let mut b = bench("acting", HELD);
        let call = Call::Press {
            control: Pressable::Key(9),
            how: How::Press,
        };
        assert!(b.s.answer(call).is_err());
        assert_eq!(b.s.acting, None);
    }
}
