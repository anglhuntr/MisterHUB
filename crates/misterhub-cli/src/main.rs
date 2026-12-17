use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand, ValueEnum};
use misterhub_device::{Found, Module, imaging};
use misterhub_proto::{Family, Model};

#[derive(Parser)]
#[command(
    name = "misterhub",
    about = "Open-source control for modular USB control hubs"
)]
struct Cli {
    /// Pick a module by USB serial number (default: first module of the needed type).
    #[arg(long, global = true)]
    serial: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    Keypad,
    Dial,
    Knobs,
    Sliders,
    Base,
    Roller,
}

impl From<Kind> for Model {
    fn from(k: Kind) -> Model {
        match k {
            Kind::Keypad => Model::Keypad15,
            Kind::Dial => Model::DialEncoder,
            Kind::Knobs => Model::Knob3,
            Kind::Sliders => Model::Slider5,
            Kind::Base => Model::Base,
            Kind::Roller => Model::Roller,
        }
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// List attached modules (read-only).
    List,
    /// Show report sizes and firmware version of every module (read-only).
    Info,
    /// Print input events as you press/turn things (read-only). Ctrl+C to stop.
    Watch {
        /// Also print raw reports in hex.
        #[arg(long)]
        raw: bool,
        /// Stop after this many seconds (default: run until Ctrl+C).
        #[arg(long)]
        secs: Option<u64>,
    },
    /// Show an orientation test card full-screen (keypad/dial), or on one key with --key.
    Pattern {
        kind: Kind,
        #[arg(long)]
        key: Option<u8>,
    },
    /// Diagnostic: in ONE session, set host mode, wait, re-query, set backlight, re-query.
    Probe { kind: Kind },
    /// Read every GET_FEATURE report a module declares and print it in hex (read-only).
    Dump { kind: Kind },
    /// Put an LCD module under host control (the vendor app does this on connect).
    HostMode {
        kind: Kind,
        #[arg(action = clap::ArgAction::Set)]
        on: bool,
    },
    /// LCD backlight 0-100.
    Backlight { kind: Kind, level: u8 },
    /// Show an image on one key of the 15-key pad (resized to 72x72).
    KeyImage { key: u8, image: PathBuf },
    /// Fill one key of the 15-key pad with a colour (RRGGBB).
    KeyColor { key: u8, color: String },
    /// Show an image full-screen on the keypad (480x272) or dial (240x240).
    ScreenImage { kind: Kind, image: PathBuf },
    /// Set an LED colour on base/knobs/sliders. Index 255 = all LEDs (knobs/sliders).
    LedColor {
        kind: Kind,
        index: u8,
        color: String,
    },
    /// Set LED brightness on base/knobs/sliders. Index 255 = all LEDs (knobs/sliders).
    LedBrightness { kind: Kind, index: u8, level: u8 },
    /// Set LED effect mode on base/knobs/sliders: 0 off, 1 static, 2 breathing, 3 strobe,
    /// 4 spring, 5 cycling, 6 random, 7 wave, 8 water, 9 rainbow. Index 255 = all LEDs
    /// (knobs/sliders); knob LEDs are 0 left, 1 right, 2 middle.
    LedMode { kind: Kind, index: u8, mode: u8 },
}

fn parse_rgb(s: &str) -> anyhow::Result<[u8; 3]> {
    let s = s.trim_start_matches('#');
    if s.len() != 6 {
        bail!("colour must be RRGGBB");
    }
    let v = u32::from_str_radix(s, 16).context("colour must be hex RRGGBB")?;
    Ok([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

fn pick<'a>(found: &'a [Found], model: Model, serial: Option<&str>) -> anyhow::Result<&'a Found> {
    found
        .iter()
        .find(|f| f.model == model && serial.is_none_or(|s| f.serial.as_deref() == Some(s)))
        .with_context(|| format!("no {} found (try `misterhub list`)", model.name()))
}

fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let mut api = misterhub_device::api()?;
    let found = misterhub_device::enumerate(&api);
    let serial = cli.serial.as_deref();
    let open = |kind: Kind| -> anyhow::Result<Module> {
        Ok(Module::open(&api, pick(&found, kind.into(), serial)?)?)
    };

    match cli.cmd {
        Cmd::List => {
            if found.is_empty() {
                println!("No modules found (VID 0x2516). Is the hub plugged in?");
            }
            for f in &found {
                println!(
                    "{:<16} {:04X}:{:04X}  serial={:<20} if={} usage={:04X}:{:04X}  slot={:<4} {}",
                    f.model.name(),
                    f.vid,
                    f.pid,
                    f.serial.as_deref().unwrap_or("-"),
                    f.interface,
                    f.usage_page,
                    f.usage,
                    misterhub_device::placement::slot(&f.path).unwrap_or_else(|| "-".into()),
                    f.product.as_deref().unwrap_or(""),
                );
            }
        }
        Cmd::Info => {
            for f in &found {
                println!(
                    "{} (serial {})",
                    f.model.name(),
                    f.serial.as_deref().unwrap_or("-")
                );
                match Module::open(&api, f) {
                    Err(e) => println!("  open failed: {e}"),
                    Ok(m) => {
                        for (id, r) in &m.reports {
                            println!(
                                "  report {id:#04x}: in={} out={} feature={}",
                                r.input, r.output, r.feature
                            );
                        }
                        println!("  using output length {}", m.out_len());
                        // Not asked of the keypad or dial: in their own mode a read locks them
                        // up, and turning host mode on here would take them from MisterHUB.
                        if m.model.family() == Family::M0 {
                            match m.firmware_version() {
                                Ok(v) => println!("  firmware {v}"),
                                Err(e) => println!("  firmware query failed: {e}"),
                            }
                        }
                    }
                }
            }
        }
        Cmd::Watch { raw, secs } => {
            use std::time::{Duration, Instant};
            let label =
                |m: &Module| format!("{}[{}]", m.model.name(), m.serial.as_deref().unwrap_or("-"));
            let mut mods: Vec<Module> = found
                .iter()
                .filter_map(|f| Module::open(&api, f).ok())
                .collect();
            if mods.is_empty() {
                bail!("no modules to watch");
            }
            println!("Watching {} module(s). Ctrl+C to stop.", mods.len());
            let deadline = secs.map(|s| Instant::now() + Duration::from_secs(s));
            let mut last_scan = Instant::now();
            while deadline.is_none_or(|d| Instant::now() < d) {
                // A module that is unplugged makes its reads fail: report it and stop reading it.
                let mut lost = Vec::new();
                for (i, m) in mods.iter().enumerate() {
                    match m.read_events(5) {
                        Ok(Some((rep, events))) => {
                            let who = label(m);
                            if raw || events.is_empty() {
                                println!("{who} raw: {}", hex(&rep));
                            }
                            for e in events {
                                println!("{who} {e:?}");
                            }
                        }
                        Ok(None) => {}
                        Err(e) => {
                            println!("{} disconnected ({e})", label(m));
                            lost.push(i);
                        }
                    }
                }
                for i in lost.into_iter().rev() {
                    mods.remove(i);
                }
                // Once a second, pick up modules that were plugged (back) in.
                if last_scan.elapsed() >= Duration::from_secs(1) {
                    last_scan = Instant::now();
                    for f in misterhub_device::rescan(&mut api)? {
                        // While Windows is still enumerating a module its serial reads as
                        // empty (or now and then as its product name); opening it then would
                        // duplicate the module. Wait a scan.
                        if !f.has_serial() {
                            continue;
                        }
                        let open_already = mods.iter().any(|m| {
                            m.path == f.path || (m.model == f.model && m.serial == f.serial)
                        });
                        if open_already {
                            continue;
                        }
                        if let Ok(m) = Module::open(&api, &f) {
                            print!("{} connected", label(&m));
                            if m.model.family() != Family::M0 {
                                print!(" (screen module: run host-mode to receive its input)");
                            }
                            println!();
                            mods.push(m);
                        }
                    }
                }
                if mods.is_empty() {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        Cmd::Pattern { kind, key } => {
            let m = open(kind)?;
            match (kind, key) {
                (Kind::Keypad, Some(k)) => {
                    let jpeg =
                        imaging::to_jpeg(&imaging::test_pattern(imaging::KEY), imaging::KEY, 90)?;
                    m.show_key_jpeg(k, &jpeg)?;
                }
                (Kind::Keypad | Kind::Dial, None) => {
                    let size = if matches!(kind, Kind::Keypad) {
                        imaging::KEYPAD_SCREEN
                    } else {
                        imaging::DIAL_SCREEN
                    };
                    let jpeg = imaging::to_jpeg(&imaging::test_pattern(size), size, 90)?;
                    println!(
                        "sending {} byte JPEG in {}-byte reports",
                        jpeg.len(),
                        m.out_len()
                    );
                    m.show_screen_jpeg(&jpeg)?;
                }
                _ => bail!("pattern needs keypad or dial (--key only for keypad)"),
            }
        }
        Cmd::Probe { kind } => {
            let m = open(kind)?;
            let ids: Vec<u8> = m
                .reports
                .iter()
                .filter(|(id, r)| r.feature > 0 && **id != 0x03)
                .map(|(id, _)| *id)
                .collect();
            let show = |label: &str| {
                println!("-- {label}");
                for &id in &ids {
                    match m.get_feature(id) {
                        Ok(b) => println!(
                            "   {id:#04x} ({:2}): {}",
                            b.len(),
                            hex(&b[..b.len().min(20)])
                        ),
                        Err(e) => println!("   {id:#04x}: error {e}"),
                    }
                }
            };
            let pause = |ms| std::thread::sleep(std::time::Duration::from_millis(ms));
            // Nothing is read before host mode: the keypad and dial lock up if it is.
            m.set_host_mode(true)?;
            pause(300);
            show("after host mode 1 + 300 ms");
            m.set_backlight(5)?;
            pause(300);
            show("after backlight 5");
            // drain any input the device queued
            for _ in 0..20 {
                if let Some((raw, _)) = m.read_events(50)? {
                    println!("   input: {}", hex(&raw[..raw.len().min(16)]));
                }
            }
            m.set_backlight(100)?;
            println!("-- restored backlight 100; keeping host mode on");
        }
        Cmd::Dump { kind } => {
            let m = open(kind)?;
            // The keypad and dial are read only in host mode: they lock up otherwise.
            if m.model.family() != Family::M0 {
                m.set_host_mode(true)?;
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            // Report 0x03 is the SET-command channel; reading it means nothing.
            for (&id, r) in m
                .reports
                .iter()
                .filter(|(id, r)| r.feature > 0 && **id != 0x03)
            {
                match m.get_feature(id) {
                    Ok(b) => println!("{id:#04x} ({} of {}): {}", b.len(), r.feature, hex(&b)),
                    Err(e) => println!("{id:#04x}: error {e}"),
                }
            }
        }
        Cmd::HostMode { kind, on } => open(kind)?.set_host_mode(on)?,
        Cmd::Backlight { kind, level } => open(kind)?.set_backlight(level)?,
        Cmd::KeyImage { key, image } => {
            let jpeg = imaging::to_jpeg(&imaging::load(&image)?, imaging::KEY, 85)?;
            open(Kind::Keypad)?.show_key_jpeg(key, &jpeg)?;
        }
        Cmd::KeyColor { key, color } => {
            open(Kind::Keypad)?.set_key_color(key, parse_rgb(&color)?)?
        }
        Cmd::ScreenImage { kind, image } => {
            let size = match kind {
                Kind::Keypad => imaging::KEYPAD_SCREEN,
                Kind::Dial => imaging::DIAL_SCREEN,
                _ => bail!("only keypad and dial have screens"),
            };
            let jpeg = imaging::to_jpeg(&imaging::load(&image)?, size, 85)?;
            open(kind)?.show_screen_jpeg(&jpeg)?;
        }
        Cmd::LedColor { kind, index, color } => {
            open(kind)?.set_led_color(index, parse_rgb(&color)?)?
        }
        Cmd::LedBrightness { kind, index, level } => {
            open(kind)?.set_led_brightness(index, level)?
        }
        Cmd::LedMode { kind, index, mode } => open(kind)?.set_led_mode(index, mode)?,
    }
    Ok(())
}
