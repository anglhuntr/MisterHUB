//! The notification-area icon (the menu bar on macOS) and its menu. Runs on the main thread,
//! which also pumps the messages the icon needs: Win32's on Windows, an event loop's elsewhere.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use anyhow::Context;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

use crate::autostart;
use crate::config::LightSwitch;
use crate::i18n::{tr, trf};
use crate::log;
use crate::service::{Command, Status};

pub struct TrayCtl {
    pub stop: Arc<AtomicBool>,
    pub status: Receiver<Status>,
    pub commands: Sender<Command>,
    pub config_path: PathBuf,
    pub log_path: Option<PathBuf>,
    /// Command line to register for "Start with Windows".
    pub autostart_command: String,
}

const PROFILE_ID_PREFIX: &str = "profile:";

pub fn run(ctl: TrayCtl) -> anyhow::Result<()> {
    // Running before the icon is made: macOS shows an icon only once the app has started.
    let mut pump = Pump::new();
    pump.pump();
    let menu = Menu::new();
    let title = MenuItem::new("MisterHUB", false, None);
    let state = MenuItem::new("Starting…", false, None);
    let settings = MenuItem::new("Settings…", true, None);
    let on_screen = MenuItem::new("Show the hub on screen", true, None);
    let profiles = Submenu::new("Profile", true);
    let follow = CheckMenuItem::new("Follow the app in front", true, true, None);
    let pin = CheckMenuItem::new(PIN, true, false, None);
    let lights = Submenu::new("Lights", true);
    let switch: Vec<(LightSwitch, CheckMenuItem)> =
        [LightSwitch::On, LightSwitch::Dim, LightSwitch::Off]
            .into_iter()
            .map(|s| {
                (
                    s,
                    CheckMenuItem::new(light_word(s), true, s == LightSwitch::On, None),
                )
            })
            .collect();
    for (_, item) in &switch {
        lights.append(item)?;
    }
    let mut lit = LightSwitch::On;
    let reload = MenuItem::new("Reload config", true, None);
    let edit = MenuItem::new("Edit config…", true, None);
    let open_log = MenuItem::new("Open log", ctl.log_path.is_some(), None);
    let autostart_item =
        CheckMenuItem::new(AUTOSTART, true, autostart::registered().is_some(), None);
    let quit = MenuItem::new("Quit", true, None);
    // Shown under the status line once a newer MisterHUB is out.
    let update = MenuItem::new("", true, None);
    let mut update_shown = false;
    let mut update_seen = usize::MAX;
    menu.append(&title)?;
    menu.append(&state)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&settings)?;
    menu.append(&on_screen)?;
    menu.append(&profiles)?;
    menu.append(&follow)?;
    menu.append(&pin)?;
    menu.append(&lights)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&autostart_item)?;
    // What hardly anyone needs, out of the way.
    let advanced = Submenu::new("Advanced", true);
    advanced.append(&reload)?;
    advanced.append(&edit)?;
    advanced.append(&open_log)?;
    menu.append(&advanced)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&quit)?;

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu.clone()))
        .with_tooltip("MisterHUB")
        .with_icon(icon())
        // Left click opens the settings window; right click shows the menu.
        .with_menu_on_left_click(false)
        .build()
        .context("creating the tray icon")?;

    let mut profile_items: Vec<(String, CheckMenuItem)> = Vec::new();
    let mut active = String::new();
    // The menu is made in English; it takes the configured language once the service has read
    // the config, and again whenever the language changes.
    let mut language = 0;
    let mut autostart_read = Instant::now();
    while !ctl.stop.load(Ordering::SeqCst) {
        pump.pump();

        if crate::update::changes() != update_seen || crate::i18n::changes() != language {
            update_seen = crate::update::changes();
            if let Some(r) = crate::update::found() {
                if crate::update::downloading() {
                    update.set_text(trf("Downloading MisterHUB {0}…", &[&r.version]));
                    update.set_enabled(false);
                } else {
                    update.set_text(trf("Update to MisterHUB {0}…", &[&r.version]));
                    update.set_enabled(true);
                }
                if !update_shown {
                    menu.insert(&update, 2)?;
                    update_shown = true;
                }
            }
        }
        // It can be changed in Settings too.
        if autostart_read.elapsed() >= Duration::from_secs(2) {
            autostart_read = Instant::now();
            let on = autostart::registered().is_some();
            if autostart_item.is_checked() != on {
                autostart_item.set_checked(on);
            }
        }

        if crate::i18n::changes() != language {
            language = crate::i18n::changes();
            settings.set_text(tr("Settings…"));
            on_screen.set_text(tr("Show the hub on screen"));
            profiles.set_text(tr("Profile"));
            follow.set_text(tr("Follow the app in front"));
            pin.set_text(tr(PIN));
            lights.set_text(tr("Lights"));
            for (s, item) in &switch {
                item.set_text(tr(light_word(*s)));
            }
            advanced.set_text(tr("Advanced"));
            reload.set_text(tr("Reload config"));
            edit.set_text(tr("Edit config…"));
            open_log.set_text(tr("Open log"));
            autostart_item.set_text(tr(AUTOSTART));
            quit.set_text(tr("Quit"));
        }

        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = ev
            {
                open_settings(&ctl, &active);
            }
        }

        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            let id = ev.id();
            if id == update.id() {
                if let Some(r) = crate::update::found() {
                    std::thread::spawn(move || {
                        if let Err(e) = crate::update::install(&r) {
                            log!("updating: {e:#}");
                            crate::update::open_page(&r);
                        }
                    });
                }
            } else if id == quit.id() {
                log!("quit from the tray");
                ctl.stop.store(true, Ordering::SeqCst);
            } else if id == settings.id() {
                open_settings(&ctl, &active);
            } else if id == on_screen.id() {
                if let Err(e) = crate::on_screen::window::open() {
                    log!("{e:#}");
                }
            } else if id == follow.id() {
                let _ = ctl.commands.send(Command::FollowApps(follow.is_checked()));
            } else if id == pin.id() {
                let _ = ctl.commands.send(Command::Pin(pin.is_checked()));
            } else if let Some((s, _)) = switch.iter().find(|(_, item)| item.id() == id) {
                let _ = ctl.commands.send(Command::Lights(*s));
                // One tick, on what was picked, until the service says otherwise.
                for (t, item) in &switch {
                    item.set_checked(t == s);
                }
            } else if id == reload.id() {
                let _ = ctl.commands.send(Command::Reload);
            } else if id == edit.id() {
                open_text(&ctl.config_path);
            } else if id == open_log.id() {
                if let Some(p) = &ctl.log_path {
                    open_text(p);
                }
            } else if id == autostart_item.id() {
                // The menu has already flipped the tick; make the registry match it.
                let want = autostart_item.is_checked();
                let cmd = want.then_some(ctl.autostart_command.as_str());
                match autostart::set(cmd) {
                    Ok(()) => log!("start with Windows: {}", if want { "on" } else { "off" }),
                    Err(e) => {
                        log!("start with Windows: {e:#}");
                        autostart_item.set_checked(!want);
                    }
                }
            } else if let Some(name) = id.as_ref().strip_prefix(PROFILE_ID_PREFIX) {
                let _ = ctl.commands.send(Command::SwitchProfile(name.to_owned()));
                // Keep exactly one tick until the service confirms.
                for (n, item) in &profile_items {
                    item.set_checked(*n == active);
                }
            }
        }

        while let Ok(st) = ctl.status.try_recv() {
            let names: Vec<&String> = profile_items.iter().map(|(n, _)| n).collect();
            if names.into_iter().ne(st.profiles.iter()) {
                for (_, item) in profile_items.drain(..) {
                    let _ = profiles.remove(&item);
                }
                for name in &st.profiles {
                    let item = CheckMenuItem::with_id(
                        format!("{PROFILE_ID_PREFIX}{name}"),
                        name,
                        true,
                        false,
                        None,
                    );
                    profiles.append(&item)?;
                    profile_items.push((name.clone(), item));
                }
            }
            active = st.active.clone();
            if pin.is_checked() != st.pinned {
                pin.set_checked(st.pinned);
            }
            if follow.is_checked() != st.follow {
                follow.set_checked(st.follow);
            }
            if st.lights != lit {
                lit = st.lights;
                for (t, item) in &switch {
                    item.set_checked(*t == lit);
                }
            }
            for (n, item) in &profile_items {
                item.set_checked(*n == active);
            }
            let modules = match st.modules {
                0 => tr("no modules").into_owned(),
                1 => tr("1 module").into_owned(),
                n => trf("{0} modules", &[&n]),
            };
            let shown = match &st.app {
                _ if st.pinned => trf("{0} (pinned)", &[&active]),
                Some(exe) => trf("{0} (for {1})", &[&active, exe]),
                None => active.clone(),
            };
            state.set_text(match (&st.error, st.warning) {
                (Some(_), _) => tr("Config error: see the log").into_owned(),
                (None, Some(_)) => tr("The base keeps the PC awake (see Settings)").into_owned(),
                (None, None) => format!("{modules} · {shown}"),
            });
            let _ = tray.set_tooltip(Some(match st.warning {
                Some(_) => trf("MisterHUB · {0}", &[&tr("the base keeps the PC awake")]),
                None => format!("MisterHUB · {shown} · {modules}"),
            }));
        }

        std::thread::sleep(Duration::from_millis(30));
    }
    Ok(())
}

/// The menu item that keeps the hub on its profile, whatever app is in front.
const PIN: &str = "Stay on this profile";

/// The menu item that starts MisterHUB when the user signs in.
#[cfg(windows)]
const AUTOSTART: &str = "Start with Windows";
#[cfg(not(windows))]
const AUTOSTART: &str = "Start at sign-in";

/// Hands the tray icon what the system sent it.
struct Pump {
    #[cfg(not(windows))]
    events: tao::event_loop::EventLoop<()>,
}

impl Pump {
    #[cfg(windows)]
    fn new() -> Self {
        Pump {}
    }

    #[cfg(not(windows))]
    fn new() -> Self {
        #[allow(unused_mut)]
        let mut events = tao::event_loop::EventLoop::new();
        // A menu-bar app: no Dock icon, no menu of its own while in front.
        #[cfg(target_os = "macos")]
        {
            use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
            events.set_activation_policy(ActivationPolicy::Accessory);
        }
        Pump { events }
    }

    /// Handle everything waiting, then come back.
    #[cfg(windows)]
    fn pump(&mut self) {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    /// Handle everything waiting, then come back.
    #[cfg(not(windows))]
    fn pump(&mut self) {
        use tao::event::Event;
        use tao::event_loop::ControlFlow;
        use tao::platform::run_return::EventLoopExtRunReturn;
        self.events.run_return(|event, _, flow| {
            *flow = match event {
                Event::MainEventsCleared => ControlFlow::Exit,
                _ => ControlFlow::Poll,
            };
        });
    }
}

/// The settings window runs as a second copy of this exe; if one is open already, that copy
/// brings it to the front and exits.
fn open_settings(ctl: &TrayCtl, active: &str) {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return log!("opening settings: {e}"),
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--settings").arg("--config").arg(&ctl.config_path);
    if !active.is_empty() {
        // Joined, so a profile named like an option ("-x") is still read as the name.
        cmd.arg(format!("--profile={active}"));
    }
    if let Err(e) = cmd.spawn() {
        log!("opening settings: {e}");
    }
}

/// Open a text file for reading or editing: in Notepad on Windows.
#[cfg(windows)]
fn open_text(path: &std::path::Path) {
    if let Err(e) = std::process::Command::new("notepad.exe").arg(path).spawn() {
        log!("opening {}: {e}", path.display());
    }
}

/// Open a text file for reading or editing: in TextEdit on macOS, the desktop's editor on Linux.
#[cfg(not(windows))]
fn open_text(path: &std::path::Path) {
    if let Err(e) = crate::unix::edit(path) {
        log!("opening {}: {e:#}", path.display());
    }
}

/// The Mac app's icon as an `.iconset` folder, which `iconutil` turns into an `.icns`: the
/// tray icon's tile with the margin macOS app icons have around them (824 of 1024 px).
pub fn write_iconset(dir: &std::path::Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    for (base, scale) in [
        (16, 1),
        (16, 2),
        (32, 1),
        (32, 2),
        (128, 1),
        (128, 2),
        (256, 1),
        (256, 2),
        (512, 1),
        (512, 2),
    ] {
        let size: u32 = base * scale;
        let tile = (size * 824).div_ceil(1024);
        let tile_img = image::RgbaImage::from_raw(tile, tile, icon_rgba(tile))
            .ok_or_else(|| anyhow::anyhow!("icon buffer"))?;
        let mut img = image::RgbaImage::new(size, size);
        let at = i64::from((size - tile) / 2);
        image::imageops::overlay(&mut img, &tile_img, at, at);
        let name = if scale == 1 {
            format!("icon_{base}x{base}.png")
        } else {
            format!("icon_{base}x{base}@2x.png")
        };
        img.save(dir.join(name))?;
    }
    Ok(())
}

/// The tray icon, drawn here so no image file has to ship: a dark rounded tile with a
/// 3 × 2 grid of keys, one of them lit.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let radius = s * 0.22;
    let mut px = vec![0u8; (size * size * 4) as usize];
    let cell = s * 0.22;
    let gap = s * 0.07;
    let grid_w = 3.0 * cell + 2.0 * gap;
    let grid_h = 2.0 * cell + gap;
    let (x0, y0) = ((s - grid_w) / 2.0, (s - grid_h) / 2.0);
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // Rounded-square coverage, anti-aliased over one pixel.
            let dx = (fx - s / 2.0).abs() - (s / 2.0 - radius);
            let dy = (fy - s / 2.0).abs() - (s / 2.0 - radius);
            let outside = dx.max(0.0).hypot(dy.max(0.0)) - radius;
            let cover = (0.5 - outside).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let mut rgb = [32u8, 36, 44];
            let (gx, gy) = (fx - x0, fy - y0);
            if (0.0..grid_w).contains(&gx) && (0.0..grid_h).contains(&gy) {
                let (cx, cy) = ((gx / (cell + gap)) as u32, (gy / (cell + gap)) as u32);
                let in_cell =
                    gx - cx as f32 * (cell + gap) < cell && gy - cy as f32 * (cell + gap) < cell;
                if in_cell {
                    rgb = if (cx, cy) == (0, 0) {
                        [30, 136, 229]
                    } else {
                        [150, 158, 170]
                    };
                }
            }
            let i = ((y * size + x) * 4) as usize;
            px[i..i + 3].copy_from_slice(&rgb);
            px[i + 3] = (cover * 255.0) as u8;
        }
    }
    px
}

fn icon() -> Icon {
    const SIZE: u32 = 32;
    Icon::from_rgba(icon_rgba(SIZE), SIZE, SIZE).expect("icon buffer matches its size")
}

/// The lights menu's word for s, in English.
fn light_word(s: LightSwitch) -> &'static str {
    match s {
        LightSwitch::On => "On",
        LightSwitch::Dim => "Dim",
        LightSwitch::Off => "Off",
    }
}

#[cfg(test)]
mod tests {
    /// The program's icon (`assets/misterhub.ico`, built into the exe by build.rs and used by
    /// the installer): the tray icon at the sizes Windows asks for, each stored as a PNG.
    fn app_icon() -> Vec<u8> {
        const SIZES: [u32; 7] = [16, 20, 24, 32, 48, 64, 256];
        let pngs: Vec<Vec<u8>> = SIZES
            .iter()
            .map(|&s| {
                let mut out = std::io::Cursor::new(Vec::new());
                image::RgbaImage::from_raw(s, s, super::icon_rgba(s))
                    .unwrap()
                    .write_to(&mut out, image::ImageFormat::Png)
                    .unwrap();
                out.into_inner()
            })
            .collect();
        let mut ico = vec![0, 0, 1, 0];
        ico.extend((SIZES.len() as u16).to_le_bytes());
        let mut offset = 6 + 16 * SIZES.len() as u32;
        for (s, png) in SIZES.iter().zip(&pngs) {
            let side = if *s >= 256 { 0 } else { *s as u8 }; // 0 means 256
            ico.extend([side, side, 0, 0]);
            ico.extend(1u16.to_le_bytes()); // colour planes
            ico.extend(32u16.to_le_bytes()); // bits per pixel
            ico.extend((png.len() as u32).to_le_bytes());
            ico.extend(offset.to_le_bytes());
            offset += png.len() as u32;
        }
        for png in pngs {
            ico.extend(png);
        }
        ico
    }

    #[test]
    fn the_app_icon_matches_the_tray_icon() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/misterhub.ico");
        let made = app_icon();
        // MISTERHUB_WRITE_ICON=1 cargo test the_app_icon writes it after the drawing changes.
        if std::env::var_os("MISTERHUB_WRITE_ICON").is_some() {
            std::fs::write(path, &made).unwrap();
        }
        let kept = std::fs::read(path).expect("assets/misterhub.ico is missing");
        assert!(
            kept == made,
            "assets/misterhub.ico is out of date: see this test"
        );
    }

    #[test]
    fn icon_is_a_rounded_tile() {
        let size = 32;
        let px = super::icon_rgba(size);
        assert_eq!(px.len(), (size * size * 4) as usize);
        let alpha = |x: u32, y: u32| px[((y * size + x) * 4 + 3) as usize];
        assert_eq!(alpha(0, 0), 0, "corners are transparent");
        assert_eq!(alpha(16, 16), 255, "the middle is opaque");
        assert_eq!(alpha(16, 0), 255, "edges reach the border");
    }
}
