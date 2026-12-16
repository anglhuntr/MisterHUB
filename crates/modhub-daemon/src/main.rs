//! modhubd: the modhub background service.
//!
//! Owns the MasterHUB modules: puts screen modules under host control when they appear, draws
//! the active profile's key faces and screens, turns presses and turns into actions, and hands
//! the screens back to their stored content on exit (Ctrl+C).

mod actions;
mod config;
mod render;
mod volume;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use clap::Parser;
use image::DynamicImage;
use modhub_device::{Module, imaging};
use modhub_proto::Model;
use modhub_proto::input::{Dir, Event};

use actions::{Effect, Runner};
use config::{Action, Color, Config, KnobPos, Profile, Screen, WheelSide};
use render::Renderer;

#[derive(Parser)]
#[command(
    version,
    about = "modhub background service for Cooler Master MasterHUB modules"
)]
struct Args {
    /// Config file [default: %APPDATA%\modhub\config.toml]
    #[arg(long)]
    config: Option<PathBuf>,
    /// Render every profile's key faces and screens as PNG files into this folder, then exit.
    #[arg(long, value_name = "DIR")]
    preview: Option<PathBuf>,
    /// Stop cleanly after this many seconds, as if Ctrl+C had been pressed (for testing).
    #[arg(long, value_name = "SECS")]
    exit_after: Option<u64>,
}

const DEFAULT_KEY_BG: Color = Color([0, 0, 0]);
const DEFAULT_FG: Color = Color([255, 255, 255]);
const JPEG_QUALITY: u8 = 90;

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let path = match args.config.or_else(Config::default_path) {
        Some(p) => p,
        None => bail!("no --config given and %APPDATA% is not set"),
    };
    let cfg = Config::load(&path)?;
    let renderer = Renderer::new(cfg.font.as_deref())?;
    if let Some(dir) = args.preview {
        return preview(&cfg, &renderer, &dir);
    }
    println!("modhubd: config {}", path.display());
    Service::new(cfg, renderer)?.run(args.exit_after.map(Duration::from_secs))
}

/// One opened module and what the service remembers about it.
struct Attached {
    module: Module,
    /// Keypad: key state from the previous report, to fire on press only.
    held: [bool; 15],
    /// Dial: the volume state currently drawn, if the screen shows volume.
    shown_volume: Option<(u8, bool)>,
}

impl Attached {
    fn label(&self) -> String {
        format!(
            "{} [{}]",
            self.module.model.name(),
            self.module.serial.as_deref().unwrap_or("-")
        )
    }
}

struct Service {
    cfg: Config,
    renderer: Renderer,
    runner: Runner,
    active: usize,
    mods: Vec<Attached>,
}

impl Service {
    fn new(cfg: Config, renderer: Renderer) -> anyhow::Result<Self> {
        let active = cfg.start_profile();
        Ok(Self {
            runner: Runner::new()?,
            cfg,
            renderer,
            active,
            mods: Vec::new(),
        })
    }

    fn profile(&self) -> &Profile {
        &self.cfg.profiles[self.active]
    }

    fn run(mut self, exit_after: Option<Duration>) -> anyhow::Result<()> {
        let stop = Arc::new(AtomicBool::new(false));
        {
            let stop = stop.clone();
            ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst))
                .context("installing the Ctrl+C handler")?;
        }
        let mut api = modhub_device::api()?;
        println!("profile: {}", self.profile().name);
        println!("running; press Ctrl+C to stop");

        let mut last_scan: Option<Instant> = None;
        let mut last_volume_poll = Instant::now();
        let started = Instant::now();
        while !stop.load(Ordering::SeqCst) && exit_after.is_none_or(|d| started.elapsed() < d) {
            if last_scan.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                last_scan = Some(Instant::now());
                self.attach_new(&mut api);
            }
            self.poll_input();
            if last_volume_poll.elapsed() >= Duration::from_millis(400) {
                last_volume_poll = Instant::now();
                self.refresh_volume_screens(false);
            }
            if self.mods.is_empty() {
                std::thread::sleep(Duration::from_millis(50));
            }
        }

        println!("stopping: handing the screens back");
        for a in &self.mods {
            if a.module.model.family() != modhub_proto::Family::M0 {
                let _ = a.module.set_host_mode(false);
            }
        }
        Ok(())
    }

    /// Open modules that appeared since the last scan and set them up for the active profile.
    fn attach_new(&mut self, api: &mut modhub_device::HidApi) {
        let found = match modhub_device::rescan(api) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("scanning for modules: {e}");
                return;
            }
        };
        for f in found {
            // A module still being enumerated reports an empty serial; wait for the next scan.
            if f.serial.as_deref().is_none_or(str::is_empty) {
                continue;
            }
            if self
                .mods
                .iter()
                .any(|a| a.module.model == f.model && a.module.serial == f.serial)
            {
                continue;
            }
            let Ok(module) = Module::open(api, &f) else {
                continue;
            };
            let mut a = Attached {
                module,
                held: [false; 15],
                shown_volume: None,
            };
            println!("connected: {}", a.label());
            if let Err(e) = self.setup(&mut a) {
                eprintln!("setting up {}: {e:#}", a.label());
            }
            self.mods.push(a);
        }
    }

    /// Put a module into the state the active profile describes.
    fn setup(&self, a: &mut Attached) -> anyhow::Result<()> {
        let p = self.profile();
        let m = &a.module;
        match m.model {
            Model::Keypad15 => {
                m.set_host_mode(true)?;
                m.set_backlight(p.keypad.backlight.unwrap_or(100))?;
                let screen = match &p.keypad.screen {
                    Some(path) => imaging::load(path)
                        .with_context(|| format!("loading {}", path.display()))?,
                    None => DynamicImage::ImageRgb8(image::RgbImage::new(
                        imaging::KEYPAD_SCREEN.0,
                        imaging::KEYPAD_SCREEN.1,
                    )),
                };
                m.show_screen_jpeg(&imaging::to_jpeg(
                    &screen,
                    imaging::KEYPAD_SCREEN,
                    JPEG_QUALITY,
                )?)?;
                for key in 0..15u8 {
                    let face = self.key_face(p, key)?;
                    m.show_key_jpeg(key, &imaging::to_jpeg(&face, imaging::KEY, JPEG_QUALITY)?)?;
                }
            }
            Model::DialEncoder => {
                m.set_host_mode(true)?;
                m.set_backlight(p.dial.backlight.unwrap_or(100))?;
                a.shown_volume = None;
                match &p.dial.screen {
                    Some(Screen::Volume) => {
                        let state = self.current_volume();
                        self.draw_volume(a, state)?;
                    }
                    Some(Screen::Image(path)) => {
                        let img = imaging::load(path)
                            .with_context(|| format!("loading {}", path.display()))?;
                        a.module.show_screen_jpeg(&imaging::to_jpeg(
                            &img,
                            imaging::DIAL_SCREEN,
                            JPEG_QUALITY,
                        )?)?;
                    }
                    None => {
                        let black = DynamicImage::ImageRgb8(image::RgbImage::new(240, 240));
                        a.module.show_screen_jpeg(&imaging::to_jpeg(
                            &black,
                            imaging::DIAL_SCREEN,
                            JPEG_QUALITY,
                        )?)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn key_face(&self, p: &Profile, key: u8) -> anyhow::Result<DynamicImage> {
        let b = p.key(key);
        let bg = b
            .and_then(|b| b.color)
            .or(p.keypad.key_color)
            .unwrap_or(DEFAULT_KEY_BG);
        let fg = b
            .and_then(|b| b.text_color)
            .or(p.keypad.text_color)
            .unwrap_or(DEFAULT_FG);
        let image = match b.and_then(|b| b.image.as_ref()) {
            Some(path) => {
                Some(imaging::load(path).with_context(|| format!("loading {}", path.display()))?)
            }
            None => None,
        };
        let label = b.and_then(|b| b.label.as_deref());
        Ok(DynamicImage::ImageRgb8(self.renderer.key_face(
            imaging::KEY,
            bg,
            image.as_ref(),
            label,
            fg,
        )))
    }

    fn current_volume(&self) -> Option<(u8, bool)> {
        self.runner.volume().and_then(|v| v.get().ok())
    }

    fn draw_volume(&self, a: &mut Attached, state: Option<(u8, bool)>) -> anyhow::Result<()> {
        let (level, muted) = state.unwrap_or((0, true));
        let img = DynamicImage::ImageRgb8(self.renderer.volume_screen(
            imaging::DIAL_SCREEN,
            level,
            muted,
        ));
        a.module
            .show_screen_jpeg(&imaging::to_jpeg(&img, imaging::DIAL_SCREEN, JPEG_QUALITY)?)?;
        a.shown_volume = Some((level, muted));
        Ok(())
    }

    /// Redraw dial screens that show the volume, if it changed (or always, with `force`).
    fn refresh_volume_screens(&mut self, force: bool) {
        if self.profile().dial.screen != Some(Screen::Volume) {
            return;
        }
        let Some(state) = self.current_volume() else {
            return;
        };
        let mut mods = std::mem::take(&mut self.mods);
        for a in mods
            .iter_mut()
            .filter(|a| a.module.model == Model::DialEncoder)
        {
            if (force || a.shown_volume != Some(state))
                && let Err(e) = self.draw_volume(a, Some(state))
            {
                eprintln!("drawing volume on {}: {e:#}", a.label());
            }
        }
        self.mods = mods;
    }

    /// Read whatever input is waiting on each module and act on it.
    fn poll_input(&mut self) {
        let mut lost = Vec::new();
        let mut todo: Vec<Action> = Vec::new();
        for (i, a) in self.mods.iter_mut().enumerate() {
            match a.module.read_events(5) {
                Ok(Some((_, events))) => {
                    for e in events {
                        todo.extend(bindings(&self.cfg.profiles[self.active], a, &e));
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    println!("disconnected: {} ({e})", a.label());
                    lost.push(i);
                }
            }
        }
        for i in lost.into_iter().rev() {
            self.mods.remove(i);
        }
        for action in todo {
            self.act(&action);
        }
    }

    fn act(&mut self, action: &Action) {
        match self.runner.run(action) {
            Ok(Effect::None) => {}
            Ok(Effect::VolumeChanged) => self.refresh_volume_screens(false),
            Ok(Effect::SwitchProfile(name)) => self.switch_profile(&name),
            Err(e) => eprintln!("{action:?}: {e:#}"),
        }
    }

    fn switch_profile(&mut self, name: &str) {
        let Some(i) = self.cfg.index_of(name) else {
            return;
        };
        self.active = i;
        println!("profile: {name}");
        let mut mods = std::mem::take(&mut self.mods);
        for a in &mut mods {
            if let Err(e) = self.setup(a) {
                eprintln!("setting up {}: {e:#}", a.label());
            }
        }
        self.mods = mods;
    }
}

/// The actions one input event triggers under profile `p`.
fn bindings(p: &Profile, a: &mut Attached, e: &Event) -> Vec<Action> {
    let mut out = Vec::new();
    match e {
        Event::Keys(state) => {
            for (i, (&now, was)) in state.iter().zip(a.held.iter_mut()).enumerate() {
                if now
                    && !*was
                    && let Some(action) = p.key(i as u8).and_then(|k| k.action.clone())
                {
                    out.push(action);
                }
                *was = now;
            }
        }
        Event::DialTurn(dir) => {
            out.extend(p.dial.turn.as_ref().map(|t| t.action(*dir == Dir::Right)))
        }
        Event::DialPress => out.extend(p.dial.press.clone()),
        Event::KnobTurn { index, dir } => {
            let knob = KnobPos::from_index(*index).and_then(|pos| p.knobs.get(&pos));
            out.extend(
                knob.and_then(|k| k.turn.as_ref())
                    .map(|t| t.action(*dir == Dir::Right)),
            );
        }
        Event::KnobPress { index } => {
            let knob = KnobPos::from_index(*index).and_then(|pos| p.knobs.get(&pos));
            out.extend(knob.and_then(|k| k.press.clone()));
        }
        Event::Wheel { index, down } => {
            let wheel = WheelSide::from_index(*index).and_then(|s| p.wheels.get(&s));
            out.extend(wheel.and_then(|w| w.turn.as_ref()).map(|t| t.action(*down)));
        }
        _ => {}
    }
    out
}

/// `--preview`: write every profile's faces and screens as PNGs.
fn preview(cfg: &Config, renderer: &Renderer, dir: &std::path::Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    for p in &cfg.profiles {
        // One sheet per profile: the 3 × 5 keys as they sit on the pad, 8 px apart.
        let (kw, kh) = imaging::KEY;
        let gap = 8;
        let mut sheet = image::RgbImage::from_pixel(
            5 * kw + 6 * gap,
            3 * kh + 4 * gap,
            image::Rgb([90, 90, 90]),
        );
        for key in 0..15u8 {
            let bg = p
                .key(key)
                .and_then(|b| b.color)
                .or(p.keypad.key_color)
                .unwrap_or(DEFAULT_KEY_BG);
            let fg = p
                .key(key)
                .and_then(|b| b.text_color)
                .or(p.keypad.text_color)
                .unwrap_or(DEFAULT_FG);
            let image = match p.key(key).and_then(|b| b.image.as_ref()) {
                Some(path) => Some(imaging::load(path)?),
                None => None,
            };
            let face = renderer.key_face(
                imaging::KEY,
                bg,
                image.as_ref(),
                p.key(key).and_then(|b| b.label.as_deref()),
                fg,
            );
            let (col, row) = (key as u32 % 5, key as u32 / 5);
            image::imageops::overlay(
                &mut sheet,
                &face,
                (gap + col * (kw + gap)) as i64,
                (gap + row * (kh + gap)) as i64,
            );
        }
        let out = dir.join(format!("{}-keys.png", p.name));
        sheet.save(&out)?;
        println!("wrote {}", out.display());
        if p.dial.screen == Some(Screen::Volume) {
            for (level, muted) in [(42, false), (42, true)] {
                let out = dir.join(format!(
                    "{}-dial-{level}{}.png",
                    p.name,
                    if muted { "-muted" } else { "" }
                ));
                renderer
                    .volume_screen(imaging::DIAL_SCREEN, level, muted)
                    .save(&out)?;
                println!("wrote {}", out.display());
            }
        }
    }
    Ok(())
}
