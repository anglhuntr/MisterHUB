//! MisterHUB.exe: the MisterHUB service, tray icon and Settings window.
//!
//! Owns the MasterHUB modules: puts screen modules under host control when they appear, draws
//! the active profile's key faces and screens, turns presses and turns into actions, and hands
//! the screens back to their stored content when it stops. Lives in the notification area.

// A tray app: no console window of its own. When started from a terminal it attaches to that
// terminal's console so its output still shows.
#![windows_subsystem = "windows"]
// On macOS and Linux some of what Windows uses has no counterpart yet, which leaves helpers
// shared with the Windows code unused there. Windows builds keep every warning.
#![cfg_attr(
    not(windows),
    allow(dead_code, unused_imports, unused_variables, unused_mut)
)]

mod actions;
mod api;
mod apps;
mod brightness;
mod claude;
mod config;
mod desktop;
mod dirs;
mod discord;
mod gestures;
mod guard;
mod home_assistant;
mod i18n;
mod icons;
mod inherit;
mod installed;
mod keystyle;
mod link;
mod live;
mod logging;
mod mcp;
mod mhz;
mod midi;
mod module_info;
mod notice;
mod oauth;
mod obs;
mod on_screen;
mod plugins;
mod render;
mod secrets;
mod service;
mod settings;
mod sound;
mod state;
mod streamdeck;
mod streamlabs;
mod temps;
mod tray;
mod trouble;
mod twitch;
mod update;
mod weather;
mod web;

// Windows' own versions, and their macOS and Linux counterparts in unix/.
#[cfg(windows)]
mod autostart;
#[cfg(windows)]
mod foreground;
#[cfg(windows)]
mod http;
#[cfg(windows)]
mod in_use;
#[cfg(windows)]
mod power;
#[cfg(windows)]
mod quit;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod volume;
#[cfg(unix)]
use unix::{autostart, foreground, http, in_use, power, quit, volume};

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use clap::Parser;
#[cfg(windows)]
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
#[cfg(windows)]
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
#[cfg(windows)]
use windows::Win32::System::Threading::CreateMutexW;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
#[cfg(windows)]
use windows::core::{HSTRING, w};

use config::Config;
use service::{Control, Service};

#[derive(Parser)]
#[command(
    version,
    about = "MisterHUB background service for Cooler Master MasterHUB modules"
)]
struct Args {
    /// Config file [default: %APPDATA%\MisterHUB\config.toml, created on first run]
    #[arg(long)]
    config: Option<PathBuf>,
    /// Log file [default: %LOCALAPPDATA%\MisterHUB\MisterHUB.log]
    #[arg(long)]
    log: Option<PathBuf>,
    /// Run without the tray icon (stop with Ctrl+C).
    #[arg(long)]
    no_tray: bool,
    /// Start without opening Settings, as at sign-in and after an update (unless Settings was open
    /// when the update began).
    #[arg(long)]
    background: bool,
    /// Render every profile's key faces and screens as PNG files into this folder, then exit.
    #[arg(long, value_name = "DIR")]
    preview: Option<PathBuf>,
    /// Stop cleanly after this many seconds (for testing).
    #[arg(long, value_name = "SECS")]
    exit_after: Option<u64>,
    /// Write the app icon as a macOS .iconset folder, then exit (for packaging the Mac app).
    #[arg(long, value_name = "DIR", hide = true)]
    write_iconset: Option<PathBuf>,
    /// Open the settings window instead of running the service.
    #[arg(long)]
    settings: bool,
    /// With --settings: the profile to show first.
    #[arg(long, requires = "settings")]
    profile: Option<String>,
    /// With --settings: open on the page it was on last, as after an update.
    #[arg(long, hide = true, requires = "settings")]
    reopen: bool,
    /// Serve MCP on stdin/stdout for AI assistants, passing calls to the running MisterHUB.
    #[arg(long, conflicts_with_all = ["settings", "preview"])]
    mcp: bool,
    /// Show the running MisterHUB's hub in a small window on this screen.
    #[arg(long, conflicts_with_all = ["settings", "preview", "mcp"])]
    on_screen: bool,
    /// Take this copy's hooks out of Claude Code's settings (as the uninstaller does).
    #[arg(long, hide = true, conflicts_with_all = ["settings", "preview", "mcp"])]
    claude_disconnect: bool,
    /// Ask the running MisterHUB to quit, and wait until it has (as the installer does).
    #[arg(long, conflicts_with_all = ["settings", "preview", "mcp"])]
    quit: bool,
}

/// Whether a console is attached, i.e. whether errors can be printed instead of shown in a box.
static HAS_CONSOLE: AtomicBool = AtomicBool::new(false);

const STARTER_CONFIG: &str = include_str!("../../../examples/config.toml");

fn main() {
    // Run by Claude Code each time something happens in it: quickly, and without a word.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == claude::FLAG)
    {
        logging::quiet();
        let given = std::env::args_os().nth(3).map(PathBuf::from);
        if let Some(config) = given.or_else(Config::default_path) {
            claude::report(&config);
        }
        return;
    }
    // Under --mcp, stdin and stdout are the assistant's pipes and carry only the protocol.
    let mcp = std::env::args_os().any(|a| a == "--mcp");
    if mcp {
        logging::quiet();
    } else if has_console() {
        HAS_CONSOLE.store(true, Ordering::SeqCst);
    }
    let raw: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if raw.get(1).is_some_and(|a| a == guard::FLAG) {
        if let Some(p) = logging::default_path() {
            let _ = logging::init(&p, false);
        }
        guard::run();
        return;
    }
    // Whatever panics says why in the log, not only on a console nobody sees.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log!("crashed: {info}");
        default_hook(info);
    }));
    // A plugin that runs as a web page: its arguments are Stream Deck's, not ours.
    if raw.get(1).is_some_and(|a| a == settings::page::FLAG) {
        if let Some(p) = logging::default_path() {
            let _ = logging::init(&p, false);
        }
        if let Err(e) = settings::page::run(&raw[2..]) {
            log!("plugin page: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    let args = Args::parse();
    if let Err(e) = run(args) {
        let msg = format!("{e:#}");
        log!("error: {msg}");
        if !HAS_CONSOLE.load(Ordering::SeqCst) {
            show_error(&msg);
        }
        std::process::exit(1);
    }
}

/// Whether there is a terminal to print to: attach to the one that started this tray app, if
/// any (Windows gives a GUI program none of its own).
#[cfg(windows)]
fn has_console() -> bool {
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_ok()
}

#[cfg(unix)]
fn has_console() -> bool {
    use std::io::IsTerminal;
    std::io::stderr().is_terminal()
}

/// Say what went wrong in a box, for a start without a terminal.
#[cfg(windows)]
fn show_error(msg: &str) {
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(msg),
            w!("MisterHUB"),
            MB_ICONERROR | MB_OK,
        );
    }
}

#[cfg(unix)]
fn show_error(msg: &str) {
    let _ = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("MisterHUB")
        .set_description(msg)
        .show();
}

fn run(args: Args) -> anyhow::Result<()> {
    if let Some(dir) = &args.write_iconset {
        return tray::write_iconset(dir);
    }
    if args.quit {
        // The exit code is the answer (for the installer): no message box either way.
        let gone = quit::ask(Duration::from_secs(20));
        std::process::exit(if gone { 0 } else { 1 });
    }
    if args.claude_disconnect {
        // Nobody's there to read what went wrong.
        if let Err(e) = settings::claude::forget_this_copy() {
            log!("disconnecting Claude Code: {e:#}");
        }
        return Ok(());
    }
    if args.mcp {
        let path = match &args.config {
            Some(p) => std::path::absolute(p)?,
            None => Config::default_path().context("no --config given and %APPDATA% is not set")?,
        };
        if let Some(p) = &args.log {
            logging::init(p, false)?;
        }
        return mcp::run(&path);
    }
    let log_path = args.log.clone().or_else(logging::default_path);
    let service = !args.settings && !args.on_screen && args.preview.is_none();
    if let Some(p) = &log_path
        && let Err(e) = logging::init(p, service)
    {
        log!("cannot write the log file {}: {e}", p.display());
    }

    if args.on_screen {
        return on_screen::window::run();
    }
    let explicit = match &args.config {
        Some(p) => Some(std::path::absolute(p)?),
        None => None,
    };
    let path = match explicit.clone().or_else(Config::default_path) {
        Some(p) => p,
        None => bail!("no --config given and %APPDATA% is not set"),
    };
    if explicit.is_none() && !path.exists() {
        move_legacy_settings(&path);
    }
    if explicit.is_none() && !path.exists() {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, STARTER_CONFIG)
            .with_context(|| format!("writing a starter config to {}", path.display()))?;
        log!("wrote a starter config to {}", path.display());
    }
    if args.settings {
        // Opens even when the config has mistakes, so they can be fixed there.
        return settings::run(settings::Options {
            config: path,
            profile: args.profile,
            reopen: args.reopen,
        });
    }
    let changed = service::mtime(&path);
    // Settings shows what's wrong with the config, when there's nothing better to start on.
    let mut needs_settings = false;
    let (cfg, problem) = match Config::load(&path) {
        Ok(cfg) => (cfg, None),
        // A file named on the command line is that one or none.
        Err(e) if args.preview.is_some() || explicit.is_some() => return Err(e),
        // Otherwise the hub keeps working: on a backup of it, until it's put right.
        Err(e) => {
            let (cfg, backup) = stand_in(&path)?;
            needs_settings = !backup;
            (cfg, Some(format!("{e:#}")))
        }
    };
    if let Some(dir) = &args.preview {
        let drawn = service::preview(&cfg, dir);
        for size in [32, 128] {
            let out = dir.join(format!("tray-icon-{size}.png"));
            image::RgbaImage::from_raw(size, size, tray::icon_rgba(size))
                .context("icon buffer")?
                .save(&out)?;
            log!("wrote {}", out.display());
        }
        return drawn;
    }

    let autostart_command = autostart::command_for(explicit.as_deref())?;
    match autostart::migrate_legacy(&autostart_command) {
        Ok(true) => log!("moved Start with Windows over from the old modhub entry"),
        Ok(false) => {}
        Err(e) => log!("moving the old Start with Windows entry: {e:#}"),
    }
    match autostart::follow_rename(&autostart_command) {
        Ok(true) => log!("Start with Windows now starts {autostart_command}"),
        Ok(false) => {}
        Err(e) => log!("updating the Start with Windows entry: {e:#}"),
    }
    match autostart::add_background(&autostart_command) {
        Ok(true) => log!("Start with Windows now starts {autostart_command}"),
        Ok(false) => {}
        Err(e) => log!("updating the Start with Windows entry: {e:#}"),
    }
    let _instance = match single_instance()? {
        Some(i) => i,
        // Started again from the Start menu or a shortcut: show Settings instead.
        None if !HAS_CONSOLE.load(Ordering::SeqCst) => {
            open_settings(&path, false)?;
            return Ok(());
        }
        None => bail!("MisterHUB is already running: look for its icon in the notification area"),
    };
    guard::start();
    log!(
        "MisterHUB {} starting; config {}",
        env!("CARGO_PKG_VERSION"),
        path.display()
    );
    if let Some(problem) = &problem {
        log!("the config can't be used, and is left as it is: {problem}");
    }

    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        // Only reachable with a console attached; harmless otherwise.
        let _ = ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst));
    }
    if let Err(e) = quit::listen(stop.clone()) {
        log!("MisterHUB --quit won't reach this copy: {e:#}");
    }
    update::watch(stop.clone());
    let (cmd_tx, cmd_rx) = mpsc::channel::<service::Command>();
    let api_commands = cmd_tx.clone();
    power::watch(cmd_tx.clone());
    let (status_tx, status_rx) = mpsc::channel();
    let watchers = {
        let commands = cmd_tx.clone();
        settings::live::Watchers::new(move |m| {
            if m["t"] == "show"
                && let Some(name) = m["profile"].as_str()
            {
                let to = match m["page"].as_u64() {
                    Some(n) => service::Command::ShowPage(name.to_owned(), n as usize),
                    None => service::Command::SwitchProfile(name.to_owned()),
                };
                let _ = commands.send(to);
            }
            if m["t"] == "lights"
                && let Some(s) = m["mode"].as_str().and_then(config::LightSwitch::from_name)
            {
                let _ = commands.send(service::Command::Lights(s));
            }
            if m["t"] == "pin"
                && let Some(on) = m["on"].as_bool()
            {
                let _ = commands.send(service::Command::Pin(on));
            }
            if m["t"] == "on_screen"
                && let Some(ask) = m["ask"].as_str()
            {
                let _ = commands.send(service::Command::OnScreen(ask.to_owned()));
            }
        })
    };
    let worker = {
        let stop = stop.clone();
        let start = service::Start {
            cfg,
            config_path: path.clone(),
            changed,
            problem,
        };
        let exit_after = args.exit_after.map(Duration::from_secs);
        std::thread::Builder::new()
            .name("service".into())
            .spawn(move || {
                // Whatever ends the service ends the tray too, a crash included.
                let _stop_tray = StopOnDrop(stop.clone());
                Service::new(start).and_then(|s| {
                    s.run(Control {
                        stop: stop.clone(),
                        commands: cmd_rx,
                        status: status_tx,
                        exit_after,
                        api_commands,
                        watchers,
                    })
                })
            })?
    };

    let tray_result = if args.no_tray {
        Ok(())
    } else {
        // Started by hand, MisterHUB shows Settings; at sign-in it stays in the tray, unless
        // there's no config to use. After an update Settings is as it was.
        let reopen = update::take_reopen();
        if (!args.background || needs_settings || reopen)
            && args.exit_after.is_none()
            && let Err(e) = open_settings(&path, reopen)
        {
            log!("{e:#}");
        }
        let r = tray::run(tray::TrayCtl {
            stop: stop.clone(),
            status: status_rx,
            commands: cmd_tx,
            config_path: path.clone(),
            log_path,
            autostart_command,
        });
        // Leaving the tray (Quit, or an error) stops the service, which hands the screens back.
        stop.store(true, Ordering::SeqCst);
        r
    };
    let service_result = worker
        .join()
        .map_err(|_| anyhow!("the service thread panicked"))?;
    // A clean stop: the service has handed the hub back (or left it dark) itself.
    guard::tell("done");
    log!("stopped");
    service_result.and(tray_result)
}

/// What to start on while the config at `path` can't be used: its newest backup that can be, or
/// the one MisterHUB comes with. Whether it's a backup, too. The file itself stays as it is.
fn stand_in(path: &std::path::Path) -> anyhow::Result<(Config, bool)> {
    if let Some((cfg, from)) = settings::backups::newest_usable(path) {
        log!("starting on the backup {}", from.display());
        return Ok((cfg, true));
    }
    log!("starting on MisterHUB's own config: there's no backup to use");
    Ok((Config::parse(STARTER_CONFIG)?, false))
}

/// Open the Settings window in its own process (or bring the open one to the front); with
/// `reopen`, on the page it was on last.
fn open_settings(config: &std::path::Path, reopen: bool) -> anyhow::Result<()> {
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    cmd.arg("--settings").arg("--config").arg(config);
    if reopen {
        cmd.arg("--reopen");
    }
    cmd.spawn().context("opening Settings")?;
    Ok(())
}

/// Sets the flag when dropped, also while unwinding from a panic.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Held for the life of the process; a second MisterHUB finds it and gives up.
#[cfg(windows)]
struct Instance(#[allow(dead_code)] [HANDLE; 2]);
#[cfg(unix)]
struct Instance(#[allow(dead_code)] unix::Lock);

/// None when MisterHUB is running already.
#[cfg(unix)]
fn single_instance() -> anyhow::Result<Option<Instance>> {
    Ok(unix::Lock::take(unix::SERVICE_LOCK).map(Instance))
}

/// None when MisterHUB is running already.
#[cfg(windows)]
fn single_instance() -> anyhow::Result<Option<Instance>> {
    let h = unsafe { CreateMutexW(None, true, w!(r"Local\misterhubd-single-instance")) }?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(h);
        }
        return Ok(None);
    }
    // The same name the service used before the rename, so an old copy and this one never
    // both drive the screens.
    let legacy = unsafe { CreateMutexW(None, true, w!(r"Local\modhubd-single-instance")) }?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        bail!(
            "an older copy (modhubd) is running: quit it from its notification-area icon, \
             then start MisterHUB again"
        );
    }
    Ok(Some(Instance([h, legacy])))
}

/// Settings from before the rename lived in `%APPDATA%\modhub`. Move that folder to the new
/// place (so images beside the config keep working), or copy just the config if the new
/// folder already exists.
fn move_legacy_settings(config: &std::path::Path) {
    let Some(new_dir) = config.parent() else {
        return;
    };
    let legacy_dir = new_dir.with_file_name("modhub");
    let legacy_config = legacy_dir.join("config.toml");
    if !legacy_config.is_file() {
        return;
    }
    let result = if new_dir.exists() {
        std::fs::copy(&legacy_config, config).map(|_| "copied")
    } else {
        std::fs::rename(&legacy_dir, new_dir).map(|_| "moved")
    };
    match result {
        Ok(how) => log!(
            "{how} settings from {} to {}",
            legacy_dir.display(),
            new_dir.display()
        ),
        Err(e) => log!("moving settings from {}: {e}", legacy_dir.display()),
    }
}
