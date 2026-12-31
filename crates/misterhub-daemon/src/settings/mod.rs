//! The settings window: a WebView2 page, embedded in the exe, that edits `config.toml`.
//!
//! It runs as its own process (`MisterHUB --settings`), started from the tray, so the hub
//! keeps working while it is open and a problem in the window can't take the service down. It
//! only ever writes the config file; the running service notices the change and applies it.
//!
//! The page talks to this side with small JSON messages (`{id, cmd, args}`), answered through
//! `MH.reply(id, ok, value)`.

pub(crate) mod backups;
mod base;
mod bundle;
mod catalog;
pub mod claude;
pub(crate) mod doc;
mod dropped;
mod gallery;
pub(crate) mod live;
pub(crate) mod page;
mod pictures;
pub(crate) mod place;
mod plugins;
mod services;

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use serde_json::{Value as Json, json};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
#[cfg(windows)]
use tao::platform::windows::WindowExtWindows;
use tao::window::{Icon, Theme, Window, WindowBuilder};
#[cfg(windows)]
use windows::Win32::Foundation::{COLORREF, CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND};
#[cfg(windows)]
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DwmSetWindowAttribute};
#[cfg(windows)]
use windows::Win32::System::Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
};
#[cfg(windows)]
use windows::core::w;
use wry::http::{Request, Response, header};
use wry::{WebContext, WebView, WebViewBuilder};
#[cfg(windows)]
use wry::{WebViewBuilderExtWindows, WebViewExtWindows};

use crate::config::{Config, Theme as ThemeChoice};
use crate::log;

const TITLE: &str = "MisterHUB";

/// Where the Donate button on the About page goes; no button while there's none.
const DONATE: Option<&str> = None;

/// The pages the page may open, by name. The page can't open any other address.
fn link(name: &str) -> Option<&'static str> {
    Some(match name {
        "project" => "https://github.com/anglhuntr/MisterHUB",
        "issues" => "https://github.com/anglhuntr/MisterHUB/issues",
        "license" => "https://github.com/anglhuntr/MisterHUB#license",
        "donate" => DONATE?,
        "twitch_apps" => "https://dev.twitch.tv/console/apps/create",
        "discord_apps" => "https://discord.com/developers/applications",
        _ => return None,
    })
}

/// The licences of the code MisterHUB is built from, beside the program in a release.
fn notices() -> Option<PathBuf> {
    let file = std::env::current_exe()
        .ok()?
        .parent()?
        .join("THIRD-PARTY-NOTICES.txt");
    file.is_file().then_some(file)
}

/// Where the page is served from. WebView2 (Windows) serves a custom protocol `x` as
/// `http://x.localhost`; WebKit (macOS, Linux) as `x://localhost`.
#[cfg(windows)]
pub const PAGE_ORIGIN: &str = "http://misterhub.localhost";
#[cfg(not(windows))]
pub const PAGE_ORIGIN: &str = "misterhub://localhost";

/// What a web view needs that this system may not have, for the error when it won't start.
#[cfg(windows)]
pub const WEBVIEW_MISSING: &str = "starting WebView2 (is the WebView2 Runtime installed?)";
#[cfg(target_os = "macos")]
pub const WEBVIEW_MISSING: &str = "starting the web view";
#[cfg(all(unix, not(target_os = "macos")))]
pub const WEBVIEW_MISSING: &str = "starting the web view (is WebKitGTK 4.1 installed?)";
/// Page background, dark and light, also used for the title bar and the window before the
/// page draws (`--bg` in app.css).
const DARK_BACKGROUND: [u8; 3] = [0x14, 0x14, 0x17];
const LIGHT_BACKGROUND: [u8; 3] = [0xf3, 0xf3, 0xf6];

const INDEX_HTML: &str = include_str!("ui/index.html");
const APP_CSS: &str = include_str!("ui/app.css");
const APP_JS: &str = include_str!("ui/app.js");

pub struct Options {
    pub config: PathBuf,
    /// Profile to show first (the tray passes the active one).
    pub profile: Option<String>,
    /// Open on the page the window was on last, as after an update.
    pub reopen: bool,
}

/// Where the page says it is (its profile, what's selected), for [`Options::reopen`].
const PAGE_FILE: &str = "settings-page.json";

enum UserEvent {
    Ipc(String),
    /// The answer to a slow request, finished on another thread.
    Reply(u64, bool, Json),
    /// Readings for the picture of the hub.
    Live(Json),
    /// A control pressed, released or turned on the hub.
    Input(Json),
    /// MisterHUB was asked to open Settings while this window is open.
    #[cfg(unix)]
    Focus,
}

/// Open the window, or bring the one already open to the front. Returns when it closes.
pub fn run(opts: Options) -> anyhow::Result<()> {
    if !first_instance()? {
        focus_existing();
        return Ok(());
    }
    log!("settings: open, config {}", opts.config.display());

    let choice = std::fs::read_to_string(&opts.config)
        .map(|t| ThemeChoice::in_text(&t))
        .unwrap_or_default();
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let builder = WindowBuilder::new()
        .with_title(TITLE)
        .with_inner_size(LogicalSize::new(1240.0, 800.0))
        .with_min_inner_size(LogicalSize::new(980.0, 640.0))
        .with_theme(window_theme(choice))
        .with_window_icon(Icon::from_rgba(crate::tray::icon_rgba(64), 64, 64).ok());
    let window = place::restore(place::SETTINGS, builder, &event_loop)
        .build(&event_loop)
        .context("creating the settings window")?;
    // Where the window was before it was maximized, to go back there next time.
    let mut last_place = place::normal(&window);
    tint_title_bar(&window);
    #[cfg(target_os = "macos")]
    let _menu = mac_menu();
    #[cfg(unix)]
    watch_for_focus(event_loop.create_proxy());

    let data_dir = crate::dirs::browser(Path::new("WebView2"));
    let mut context = WebContext::new(data_dir);
    let config_dir = opts
        .config
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let proxy = event_loop.create_proxy();
    let [r, g, b] = background(&window);
    let plugin_config = opts.config.clone();
    let builder =
        WebViewBuilder::new_with_web_context(&mut context).with_background_color((r, g, b, 255));
    // The page's colours follow `prefers-color-scheme`: on Windows as set here, elsewhere as
    // the window's own theme.
    #[cfg(windows)]
    let builder = builder.with_theme(page_theme(choice));
    // Only the settings page itself is given this key, and every message must carry it: on
    // Linux a message from a plugin's frame inside the page looks as if the page sent it.
    let key = crate::api::random_hex(16)?;
    let page_key = key.clone();
    let builder = builder
        .with_initialization_script_for_main_only(
            format!("Object.defineProperty(window,'__mhKey',{{value:'{key}'}});"),
            true,
        )
        .with_custom_protocol("misterhub".into(), move |_, req| serve(&config_dir, &req))
        .with_custom_protocol("mhplugin".into(), move |_, req| {
            plugins::serve(&plugin_config, &req)
        })
        .with_ipc_handler(move |req| {
            // Only the settings page itself; never a plugin's page inside it.
            let host = req.uri().host().unwrap_or("").to_ascii_lowercase();
            let from_page = host == "misterhub.localhost"
                || (req.uri().scheme_str() == Some("misterhub") && host == "localhost");
            let keyed = serde_json::from_str::<Json>(req.body())
                .ok()
                .and_then(|m| m["key"].as_str().map(|k| crate::api::same(k, &page_key)))
                .unwrap_or(false);
            if from_page && keyed {
                let _ = proxy.send_event(UserEvent::Ipc(req.into_body()));
            } else {
                log!("settings: ignored a message from {}", req.uri());
            }
        })
        // Links never take the window away from the settings page.
        .with_navigation_handler(|url| {
            url.starts_with(&format!("{PAGE_ORIGIN}/"))
                || url.starts_with(&format!("{}/", plugins::ORIGIN))
        })
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_devtools(cfg!(debug_assertions))
        .with_url("misterhub://localhost/index.html");
    let webview = build_webview(builder, &window).context(WEBVIEW_MISSING)?;

    live::start(&event_loop.create_proxy());
    let mut state = State::new(opts, event_loop.create_proxy());
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                // The page asks about unsaved changes, then sends `close`. If the window isn't
                // showing the page (something took it elsewhere), nothing would answer: close.
                let on_page = webview
                    .url()
                    .is_ok_and(|u| u.starts_with(&format!("{PAGE_ORIGIN}/")));
                if !on_page || webview.evaluate_script("MH.requestClose()").is_err() {
                    place::save(place::SETTINGS, &window, last_place);
                    *flow = ControlFlow::Exit;
                }
            }
            Event::WindowEvent {
                event: WindowEvent::Moved(_) | WindowEvent::Resized(_),
                ..
            } => {
                if let Some(p) = place::normal(&window) {
                    last_place = Some(p);
                }
            }
            Event::WindowEvent {
                event: WindowEvent::ThemeChanged(_),
                ..
            } => {
                // Windows went light or dark, and the window follows it.
                follow_theme(&window, &webview);
            }
            Event::UserEvent(UserEvent::Live(j)) => {
                let _ = webview.evaluate_script(&format!("MH.live&&MH.live({j})"));
            }
            Event::UserEvent(UserEvent::Input(j)) => {
                let _ = webview.evaluate_script(&format!("MH.input&&MH.input({j})"));
            }
            Event::UserEvent(UserEvent::Reply(id, ok, value)) => {
                let _ = webview.evaluate_script(&format!("MH.reply({id},{ok},{value})"));
            }
            #[cfg(unix)]
            Event::UserEvent(UserEvent::Focus) => {
                window.set_minimized(false);
                window.set_visible(true);
                window.set_focus();
            }
            Event::UserEvent(UserEvent::Ipc(body)) => {
                let close = state.handle(&body, &window, &webview);
                if close {
                    place::save(place::SETTINGS, &window, last_place);
                    log!("settings: closed");
                    *flow = ControlFlow::Exit;
                }
            }
            _ => {}
        }
    });
}

struct State {
    opts: Options,
    /// The file's text when last read or written, to notice edits made elsewhere meanwhile.
    on_disk: Option<String>,
    backed_up: bool,
    proxy: EventLoopProxy<UserEvent>,
}

impl State {
    fn new(opts: Options, proxy: EventLoopProxy<UserEvent>) -> Self {
        Self {
            opts,
            on_disk: None,
            backed_up: false,
            proxy,
        }
    }

    /// Answer one message from the page. Returns true when the window should close.
    fn handle(&mut self, body: &str, window: &Window, webview: &WebView) -> bool {
        let msg: Json = match serde_json::from_str(body) {
            Ok(m) => m,
            Err(e) => {
                log!("settings: bad message from the page: {e}");
                return false;
            }
        };
        let id = msg["id"].as_u64().unwrap_or(0);
        let args = &msg["args"];
        let cmd = msg["cmd"].as_str().unwrap_or("");
        if cmd == "close" {
            return true;
        }
        if let Some(job) = self.job(cmd, args) {
            // Answered from a thread of its own when it's done: the window carries on.
            let (proxy, name) = (self.proxy.clone(), cmd.to_owned());
            std::thread::spawn(move || {
                // Whatever happens to it, the page gets an answer.
                let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                let (ok, value) = match done {
                    Ok(Ok(v)) => (true, v),
                    Ok(Err(e)) => (false, Json::String(format!("{e:#}"))),
                    Err(_) => (false, json!(format!("{name} failed"))),
                };
                let _ = proxy.send_event(UserEvent::Reply(id, ok, value));
            });
            return false;
        }
        let result = match cmd {
            "load" => self.load(),
            "said" => Ok(json!(live::said())),
            "at" => {
                if let Some(f) = crate::dirs::local().map(|d| d.join(PAGE_FILE))
                    && let Err(e) = std::fs::write(&f, args.to_string())
                {
                    log!("settings: remembering the page in {}: {e}", f.display());
                }
                Ok(Json::Null)
            }
            "theme" => {
                let choice = ThemeChoice::in_text(&format!("theme = {}", args["theme"]));
                window.set_theme(window_theme(choice));
                #[cfg(windows)]
                let _ = webview.set_theme(page_theme(choice));
                follow_theme(window, webview);
                Ok(Json::Null)
            }
            "icons" => Ok(icon_list()),
            "baseProfile" => base::profile(),
            // Secrets go in and are asked about, but never come back out to the page.
            "secretSet" => secret_name(&args["name"]).and_then(|n| {
                crate::secrets::set(n, args["value"].as_str().map(str::trim))?;
                Ok(Json::Null)
            }),
            "secretHas" => {
                secret_name(&args["name"]).map(|n| json!(crate::secrets::get(n).is_some()))
            }
            "claude" => claude::status(&self.opts.config),
            "claudeConnect" => claude::connect(&self.opts.config),
            "claudeDisconnect" => claude::disconnect(&self.opts.config),
            "midiOutputs" => Ok(json!(crate::midi::outputs())),
            "midiTest" => {
                let device = args["device"]
                    .as_str()
                    .filter(|d| !d.is_empty())
                    .map(str::to_owned);
                crate::midi::send(&crate::config::Midi {
                    device,
                    channel: 1,
                    note: Some(60),
                    velocity: 100,
                    cc: None,
                    value: None,
                    program: None,
                });
                Ok(Json::Null)
            }
            // Phones that show the hub, and the hub on this screen.
            "phoneInvite" => crate::on_screen::invite(args["address"].as_str().unwrap_or("")),
            "phoneCancel" => crate::on_screen::phones::Store::Secret
                .uninvite()
                .map(|()| Json::Null),
            "phoneRemove" => crate::on_screen::phones::Store::Secret
                .remove(args["id"].as_str().unwrap_or(""))
                .map(|()| Json::Null),
            "onScreen" => crate::on_screen::window::open().map(|()| Json::Null),
            "save" => self.save(args),
            "devices" => Ok(devices()),
            "getLights" => Ok(json!(crate::state::lights().name())),
            "setLights" => set_lights(&args["mode"]),
            "pin" => pin(args["on"] == true),
            "timeZones" => Ok(Json::Array(
                crate::live::zones()
                    .into_iter()
                    .map(|(key, name)| json!({ "key": key, "name": name }))
                    .collect(),
            )),
            "zoneTimes" => Ok(zone_times(&args["zones"])),
            "weather" => Ok(args["place"]
                .as_str()
                .filter(|p| !p.trim().is_empty())
                .and_then(|p| crate::weather::now(p, args["fahrenheit"].as_bool() == Some(true)))
                .map_or(Json::Null, |n| {
                    json!({
                        "temp": n.temp.round(), "sky": n.sky(), "code": n.code, "night": n.night,
                    })
                })),
            "temps" => {
                let t = crate::temps::now();
                Ok(json!({ "cpu": t.cpu.map(f32::round), "gpu": t.gpu.map(f32::round) }))
            }
            "pickImage" => Ok(self.pick(window, "Choose an image", &["png", "jpg", "jpeg", "gif"])),
            "pickFont" => Ok(self.pick(window, "Choose a font", &["ttf", "otf", "ttc"])),
            "pickProgram" => Ok(self.pick_program(window)),
            "pickSound" => Ok(self.pick(window, "Choose a sound", crate::sound::TYPES)),
            "pickSoundFolder" => Ok(self.pick_folder(window, "Choose a folder of sounds")),
            "pickSounds" => Ok(self.pick_sounds(window)),
            "soundsInFolder" => self.sounds_in_folder(window),
            "hearSound" => {
                dropped::hear(&self.config_dir(), args["file"].as_str().map(Path::new));
                Ok(Json::Null)
            }
            "heard" => Ok(dropped::heard(
                &self.config_dir(),
                Path::new(args["file"].as_str().unwrap_or("")),
            )),
            "importProfiles" => self.import_profiles(window, args),
            "importDone" => self.import_done(args),
            "showOnHub" => Ok(json!(live::request(
                &json!({ "t": "show", "profile": args["profile"], "page": args["page"] })
            ))),
            // Cooler Master's own app takes the hub back while it runs.
            "masterHubRuns" => Ok(json!(crate::foreground::is_running("MasterHUB.exe"))),
            "autostart" => self.autostart(args["on"].as_bool()),
            "masterHubApp" => Ok(json!(crate::mhz::app_folder().is_some())),
            "exportProfiles" => self.export_profiles(window, args),
            "backups" => Ok(backups::list(&self.opts.config)),
            "backupNow" => std::fs::read_to_string(&self.opts.config)
                .map_err(anyhow::Error::from)
                .and_then(|text| backups::make(&self.opts.config, &text))
                .map(|_| backups::list(&self.opts.config)),
            "restoreBackup" => self.restore_backup(args),
            "openBackups" => {
                backups::open_folder(&self.opts.config);
                Ok(Json::Null)
            }
            "plugins" => Ok(plugins::list(&self.opts.config)),
            "addPlugin" => match rfd::FileDialog::new()
                .set_title("Add a Stream Deck plugin")
                .add_filter("Stream Deck plugins", &["streamDeckPlugin"])
                .set_parent(window)
                .pick_file()
            {
                Some(f) => plugins::add(&self.opts.config, &f),
                None => Ok(Json::Null),
            },
            "removePlugin" => {
                plugins::remove(&self.opts.config, args["uuid"].as_str().unwrap_or(""))
            }
            "copyPluginSettings" => {
                let pairs: Vec<(String, String)> =
                    serde_json::from_value(args["pairs"].clone()).unwrap_or_default();
                plugins::copy_settings(&self.opts.config, &pairs).map(|()| Json::Null)
            }
            "inspector" => plugins::inspector(
                &self.opts.config,
                args["action"].as_str().unwrap_or(""),
                args["id"].as_str().unwrap_or(""),
                args["step"].as_bool().unwrap_or(false),
            ),
            "openConfig" => {
                open_in_notepad(&self.opts.config);
                Ok(Json::Null)
            }
            "openLink" => match link(args["name"].as_str().unwrap_or("")) {
                Some(url) => {
                    crate::desktop::open(url);
                    Ok(Json::Null)
                }
                None => Err(anyhow::anyhow!("no link called {}", args["name"])),
            },
            "catalogPage" => catalog::page(args["uuid"].as_str().unwrap_or("")).map(|url| {
                crate::desktop::open(&url);
                Json::Null
            }),
            "openNotices" => match notices() {
                Some(file) => {
                    open_in_notepad(&file);
                    Ok(Json::Null)
                }
                None => Err(anyhow::anyhow!("this copy has no third-party notices")),
            },
            "updatePage" => {
                if let Some(r) = crate::update::cached() {
                    crate::update::open_page(&r);
                }
                Ok(Json::Null)
            }
            "catalogCancel" => {
                catalog::cancel();
                Ok(Json::Null)
            }
            "updateInstall" => match crate::update::cached().filter(|r| r.is_newer()) {
                Some(r) => {
                    // The setup replaces this exe too, so this window closes once it starts.
                    std::thread::spawn(move || match crate::update::install(&r) {
                        Ok(true) => {
                            std::thread::sleep(Duration::from_secs(1));
                            std::process::exit(0);
                        }
                        // Its page is open instead, to download it by hand.
                        Ok(false) => {}
                        Err(e) => {
                            log!("updating: {e:#}");
                            crate::update::open_page(&r);
                        }
                    });
                    Ok(Json::Null)
                }
                None => Err(anyhow::anyhow!("there's no newer MisterHUB to install")),
            },
            other => Err(anyhow::anyhow!("unknown command {other:?}")),
        };
        let (ok, value) = match result {
            Ok(v) => (true, v),
            Err(e) => (false, Json::String(format!("{e:#}"))),
        };
        let script = format!("MH.reply({id},{ok},{value})");
        if let Err(e) = webview.evaluate_script(&script) {
            log!("settings: replying to the page: {e}");
        }
        false
    }

    /// What `cmd` does, when it's something that may take a while: a download, or asking
    /// another program or computer. What it needs of the settings is looked up here and now, so
    /// it can run on a thread of its own.
    fn job(&self, cmd: &str, args: &Json) -> Option<services::Job> {
        let text = |name: &str| args[name].as_str().unwrap_or("").to_owned();
        let dir = self.config_dir();
        Some(match cmd {
            "getNode" => Box::new(|| {
                let got = plugins::get_node();
                log!(
                    "settings: getting Node.js: {}",
                    if got.is_ok() { "done" } else { "failed" }
                );
                got
            }),
            // Many at once when a profile comes on show.
            "pictures" => {
                let args = args.clone();
                Box::new(move || pictures::draw(&args, &dir))
            }
            "catalogList" => {
                let config = self.opts.config.clone();
                Box::new(move || catalog::list(&config))
            }
            "catalogAdd" => {
                let config = self.opts.config.clone();
                let (uuid, sha256) = (text("uuid"), text("sha256"));
                Box::new(move || catalog::add(&config, &uuid, &sha256))
            }
            "galleryList" => Box::new(gallery::list),
            "galleryGet" => {
                let id = text("id");
                Box::new(move || gallery::get(&id))
            }
            "gallerySounds" => {
                let id = text("id");
                Box::new(move || gallery::get_sounds(&id, &dir))
            }
            "keepFile" => {
                let (name, data) = (text("name"), text("data"));
                Box::new(move || dropped::keep(&dir, &name, &data))
            }
            "forgetFiles" => {
                let files: Vec<PathBuf> =
                    serde_json::from_value(args["files"].clone()).unwrap_or_default();
                Box::new(move || {
                    dropped::forget(&dir, &files);
                    Ok(Json::Null)
                })
            }
            "galleryLogo" => {
                let id = text("id");
                let folder = crate::dirs::local().map(|d| d.join("logos"));
                Box::new(move || gallery::logo(&id, folder.as_deref()))
            }
            // A Mac lists them for the thread that asked first, so there the window's own asks.
            "devices" if !cfg!(target_os = "macos") => Box::new(|| Ok(devices())),
            "importMasterHubApp" => {
                let taken = taken(args);
                Box::new(move || match crate::mhz::app_folder() {
                    Some(app) => crate::mhz::from_app(&app, &dir, &taken).map(imported_json),
                    None => Ok(Json::Null),
                })
            }
            "pluginProfiles" => {
                let (config, uuid, taken) = (self.opts.config.clone(), text("uuid"), taken(args));
                Box::new(move || plugins::profiles(&config, &uuid, &taken).map(imported_json))
            }
            "installedApps" => Box::new(|| Ok(json!(*crate::installed::list()))),
            "windows" => Box::new(|| Ok(open_apps())),
            "audioDevices" => {
                let input = args["input"].as_bool().unwrap_or(false);
                Box::new(move || Ok(audio_devices(input)))
            }
            "phones" => Box::new(|| Ok(crate::on_screen::for_settings())),
            // force: ask GitHub now rather than use today's answer.
            "updateCheck" => {
                let age = if args["force"].as_bool() == Some(true) {
                    Duration::ZERO
                } else {
                    crate::update::DAY
                };
                Box::new(move || crate::update::latest(age).map(|r| update_json(r.as_ref())))
            }
            _ => {
                return connection_job(cmd, args, &self.opts.config)
                    .or_else(|| services::job(cmd, args));
            }
        })
    }

    fn load(&mut self) -> anyhow::Result<Json> {
        let path = &self.opts.config;
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        self.on_disk = Some(text.clone());
        // Show what's wrong with the file, but still open it if it is valid TOML.
        let problem = Config::parse(&text).err().map(|e| format!("{e:#}"));
        let (config, syntax) = match doc::to_json(&text) {
            Ok(j) => (j, None),
            Err(e) => (Json::Null, Some(format!("{e:#}"))),
        };
        // Once: "Try again" and the like stay where the page is by then.
        let at = std::mem::take(&mut self.opts.reopen)
            .then(|| crate::dirs::local().map(|d| d.join(PAGE_FILE)))
            .flatten()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|t| serde_json::from_str::<Json>(&t).ok());
        Ok(json!({
            "path": path.display().to_string(),
            "at": at,
            "config": config,
            "syntaxError": syntax,
            "problem": problem,
            "startProfile": self.opts.profile.take(),
            "version": env!("CARGO_PKG_VERSION"),
            "donate": DONATE.is_some(),
            "os": std::env::consts::OS,
            "notices": notices().is_some(),
            // A newer MisterHUB found earlier, without asking GitHub now.
            "update": update_json(crate::update::cached().as_ref())["newer"],
            // A portable copy is updated by hand, from the release's zip.
            "portable": crate::dirs::portable().is_some(),
            // What "Like Windows" means for the language, and the languages there are.
            "systemLanguage": crate::i18n::system(),
            "languages": crate::i18n::LANGUAGES.iter().map(|(c, n, _)| json!([c, n])).collect::<Vec<_>>(),
            "exe": std::env::current_exe().ok().map(|p| p.display().to_string()),
            "defaultConfig": Config::default_path().is_some_and(|d| d == *path),
        }))
    }

    /// Whether MisterHUB starts at sign-in, after turning that on or off if asked to. The tray
    /// menu's tick follows.
    fn autostart(&self, on: Option<bool>) -> anyhow::Result<Json> {
        if let Some(on) = on {
            let path = &self.opts.config;
            let own = Config::default_path().is_none_or(|d| d != *path);
            let command = crate::autostart::command_for(own.then_some(path.as_path()))?;
            crate::autostart::set(on.then_some(command.as_str()))?;
            log!(
                "settings: start at sign-in: {}",
                if on { "on" } else { "off" }
            );
        }
        Ok(json!(crate::autostart::registered().is_some()))
    }

    fn save(&mut self, args: &Json) -> anyhow::Result<Json> {
        let path = self.opts.config.clone();
        let edit = &args["config"];
        let force = args["force"].as_bool().unwrap_or(false);
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        if !force && self.on_disk.as_deref().is_some_and(|t| t != current) {
            return Ok(json!({ "conflict": true }));
        }
        let (text, kept_comments) = doc::apply(&current, edit)?;
        if let Err(e) = Config::parse(&text) {
            return Ok(json!({ "invalid": format!("{e:#}") }));
        }
        backups::daily(&path, &current);
        // Text that can't be read is someone's work in progress: never written over unkept.
        if !current.is_empty() && (!self.backed_up || Config::parse(&current).is_err()) {
            match backups::keep_last(&path, &current) {
                Ok(()) => self.backed_up = true,
                Err(e) => log!("settings: {e:#}"),
            }
        }
        write_atomically(&path, &text)?;
        self.on_disk = Some(text);
        if !kept_comments {
            log!("settings: rewrote {} without its comments", path.display());
        }
        log!("settings: saved {}", path.display());
        Ok(json!({ "saved": true, "keptComments": kept_comments }))
    }

    fn pick_folder(&self, window: &Window, title: &str) -> Json {
        rfd::FileDialog::new()
            .set_title(title)
            .set_parent(window)
            .pick_folder()
            .map_or(Json::Null, |p| Json::String(p.display().to_string()))
    }

    /// Have any number of sounds picked, for a soundboard. Those in the config's folder go by
    /// their place in it, so that folder can move.
    fn pick_sounds(&self, window: &Window) -> Json {
        let dir = self.config_dir();
        let picked = rfd::FileDialog::new()
            .set_title("Choose sounds")
            .add_filter("Sounds", crate::sound::TYPES)
            .set_parent(window)
            .pick_files();
        json!(picked.map(|files| {
            (files.iter())
                .map(|p| p.strip_prefix(&dir).unwrap_or(p).display().to_string())
                .collect::<Vec<_>>()
        }))
    }

    /// Have a folder of sounds picked, for a soundboard: its name, and the sounds in it. Those in
    /// the config's folder go by their place in it, so that folder can move.
    fn sounds_in_folder(&self, window: &Window) -> anyhow::Result<Json> {
        let folder = self.pick_folder(window, "Choose a folder of sounds");
        let Some(at) = folder.as_str().map(Path::new) else {
            return Ok(Json::Null);
        };
        let dir = self.config_dir();
        let files: Vec<String> = crate::sound::sounds_in(at)?
            .iter()
            .map(|p| p.strip_prefix(&dir).unwrap_or(p).display().to_string())
            .collect();
        Ok(json!({ "name": at.file_name().map(|n| n.to_string_lossy()), "files": files }))
    }

    fn pick(&self, window: &Window, title: &str, exts: &[&str]) -> Json {
        let dir = self.config_dir();
        let picked = rfd::FileDialog::new()
            .set_title(title)
            .add_filter(
                title
                    .trim_start_matches("Choose an ")
                    .trim_start_matches("Choose a "),
                exts,
            )
            .set_directory(&dir)
            .set_parent(window)
            .pick_file();
        match picked {
            // Inside the config folder, store it relative so the folder can move.
            Some(p) => Json::String(match p.strip_prefix(&dir) {
                Ok(rel) => rel.display().to_string(),
                Err(_) => p.display().to_string(),
            }),
            None => Json::Null,
        }
    }

    /// Profiles from `.mhz` (MasterHUB) and `.misterhub` files the user picks.
    /// The page added the profiles it was given, or didn't.
    fn import_done(&self, args: &Json) -> anyhow::Result<Json> {
        if args["keep"] == true {
            let settings: Vec<(String, Json)> = serde_json::from_value(args["settings"].clone())
                .context("the plugins' settings don't read")?;
            plugins::keep_settings(&self.opts.config, &settings)?;
            crate::mhz::settle_import(true);
        } else {
            crate::mhz::settle_import(false);
        }
        Ok(Json::Null)
    }

    fn import_profiles(&self, window: &Window, args: &Json) -> anyhow::Result<Json> {
        let Some(files) = rfd::FileDialog::new()
            .set_title("Import profiles")
            .add_filter(
                "Profiles (MasterHUB .mhz, MisterHUB .misterhub, Stream Deck .streamDeckProfile)",
                &["mhz", "misterhub", "streamDeckProfile"],
            )
            .set_parent(window)
            .pick_files()
        else {
            return Ok(Json::Null);
        };
        let mut taken = taken(args);
        crate::mhz::settle_import(true);
        let mut all = crate::mhz::Imported::default();
        let plugin_actions = plugins::action_ids(&self.opts.config);
        for f in files {
            let name = f
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let lower = name.to_lowercase();
            let got = if lower.ends_with(".mhz") {
                crate::mhz::from_mhz(&f, &self.config_dir(), &taken)
            } else if lower.ends_with(".streamdeckprofile") {
                crate::streamdeck::from_file(&f, &self.config_dir(), &taken, None, &plugin_actions)
                    .map(crate::streamdeck::tidy)
            } else {
                bundle::import(&f, &self.config_dir(), &taken)
            };
            match got {
                Ok(got) => {
                    taken.extend(
                        got.profiles
                            .iter()
                            .filter_map(|p| p["name"].as_str().map(str::to_owned)),
                    );
                    all.profiles.extend(got.profiles);
                    all.notes.extend(got.notes);
                    all.ids.extend(got.ids);
                    all.plugin_settings.extend(got.plugin_settings);
                }
                Err(e) => all.notes.push(format!("{name}: {e:#}")),
            }
        }
        crate::streamdeck::link(&mut all);
        log!("settings: read {} profiles to import", all.profiles.len());
        Ok(imported_json(all))
    }

    fn export_profiles(&self, window: &Window, args: &Json) -> anyhow::Result<Json> {
        let profiles = args["profiles"].as_array().cloned().unwrap_or_default();
        let file = file_name(args["name"].as_str().unwrap_or("profiles"));
        let Some(dest) = rfd::FileDialog::new()
            .set_title("Export profiles")
            .add_filter("MisterHUB profiles", &["misterhub"])
            .set_file_name(format!("{file}.misterhub"))
            .set_parent(window)
            .save_file()
        else {
            return Ok(Json::Null);
        };
        let notes = bundle::export(&profiles, &self.config_dir(), &dest)?;
        log!(
            "settings: exported {} profiles to {}",
            profiles.len(),
            dest.display()
        );
        Ok(json!({ "saved": dest.display().to_string(), "notes": notes }))
    }

    /// Put a backup back, keeping a backup of the config as it was.
    fn restore_backup(&mut self, args: &Json) -> anyhow::Result<Json> {
        let name = args["file"].as_str().unwrap_or("");
        let text = backups::read(&self.opts.config, name)?;
        let current = std::fs::read_to_string(&self.opts.config).unwrap_or_default();
        if !current.trim().is_empty() {
            backups::make(&self.opts.config, &current)?;
        }
        write_atomically(&self.opts.config, &text)?;
        self.on_disk = Some(text);
        log!("settings: put back {name}");
        Ok(json!({ "restored": true }))
    }

    fn pick_program(&self, window: &Window) -> Json {
        rfd::FileDialog::new()
            .set_title("Choose a program")
            .add_filter("Programs", &["exe", "bat", "cmd", "lnk"])
            .add_filter("Any file", &["*"])
            .set_parent(window)
            .pick_file()
            .map_or(Json::Null, |p| Json::String(p.display().to_string()))
    }

    fn config_dir(&self) -> PathBuf {
        self.opts
            .config
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    }
}

/// Modules plugged in now, one entry per module.
fn devices() -> Json {
    static HID: std::sync::Mutex<Option<misterhub_device::HidApi>> = std::sync::Mutex::new(None);
    let mut hid = HID.lock().unwrap_or_else(|e| e.into_inner());
    let found = match hid.as_mut() {
        Some(api) => misterhub_device::rescan(api).ok(),
        None => match misterhub_device::api() {
            Ok(api) => {
                let list = misterhub_device::enumerate(&api);
                *hid = Some(api);
                Some(list)
            }
            Err(e) => {
                log!("settings: listing modules: {e}");
                None
            }
        },
    };
    let mut seen = Vec::new();
    let mut out = Vec::new();
    // What the service learned from each module (Settings never asks them itself).
    let known = crate::module_info::read();
    for f in found.unwrap_or_default() {
        let id = (f.model, f.serial.clone());
        // A misread serial would show the same module twice on the board.
        if !f.has_serial() || seen.contains(&id) {
            continue;
        }
        seen.push(id);
        // Not whether the base lies flat: its tilt sensor says so in every position, so how
        // the hub sits is the user's choice on the board.
        out.push(json!({
            "kind": kind_name(f.model),
            "name": f.model.name(),
            "serial": f.serial,
            "slot": misterhub_device::placement::slot(&f.path),
            "info": f.serial.as_deref().and_then(|s| known.get(s)),
        }));
    }
    Json::Array(out)
}

/// The icons for the icon picker: the common ones, and Tabler's.
fn icon_list() -> Json {
    use crate::icons::{self, COMMON, Pack};
    let names = |pack: &Pack| -> Json {
        pack.list
            .iter()
            .map(|(n, c)| json!([n, format!("{:X}", *c as u32)]))
            .collect()
    };
    json!({
        "common": COMMON
            .iter()
            .map(|c| {
                let solid = icons::Solid::named(c.name);
                json!({
                    "name": c.name, "windows": format!("{:X}", c.windows), "tabler": c.tabler,
                    "solid": solid.map(|s| [&s.fill, &s.stroke, &s.cut, &s.slash]),
                })
            })
            .collect::<Vec<_>>(),
        // What a style draws in place of Tabler's own, by name.
        "drawn": icons::Solid::tabler_ones(),
        "outline": names(Pack::outline()),
        "filled": names(Pack::filled()),
    })
}

fn kind_name(m: misterhub_proto::Model) -> &'static str {
    use misterhub_proto::Model;
    match m {
        Model::Base => "base",
        Model::Keypad15 => "keypad",
        Model::DialEncoder => "dial",
        Model::Knob3 => "knobs",
        Model::Roller => "roller",
        Model::Slider5 => "sliders",
    }
}

/// `name` (a profile's) as a file can be called: any system takes it, and it stays in its folder.
pub(crate) fn file_name(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| match c {
            c if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') => c,
            _ => '_',
        })
        .take(100)
        .collect();
    match safe.trim() {
        "" => "profile".into(),
        s => s.to_owned(),
    }
}

/// Write beside the file, then swap it in, so the service never reads half a config.
/// Each writer (Settings, the local API) has its own file to write first, and it's on the disk
/// before it takes the config's place, so a crash or power cut leaves the old config or the new.
pub(crate) fn write_atomically(path: &Path, text: &str) -> anyhow::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension(format!("toml.{}.saving", std::process::id()));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        // Whoever couldn't read the old one can't read the new one.
        #[cfg(unix)]
        if let Ok(old) = std::fs::metadata(path) {
            f.set_permissions(old.permissions())?;
        }
        f.write_all(text.as_bytes())?;
        f.sync_all()
    };
    write().with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

/// The page, its script and style, and the user's images (for previews).
fn serve(config_dir: &Path, req: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let uri = req.uri();
    let (body, mime): (Cow<'static, [u8]>, &str) = match uri.path() {
        "/" | "/index.html" => (INDEX_HTML.as_bytes().into(), "text/html; charset=utf-8"),
        "/app.css" => (APP_CSS.as_bytes().into(), "text/css; charset=utf-8"),
        "/app.js" => (APP_JS.as_bytes().into(), "text/javascript; charset=utf-8"),
        // A language's words, for the page to speak it.
        path if path.starts_with("/i18n/") => {
            let code = path.trim_start_matches("/i18n/").trim_end_matches(".json");
            match crate::i18n::file(code) {
                Some(f) => (f.as_bytes().into(), "application/json; charset=utf-8"),
                None => return status(404),
            }
        }
        "/file" => match uri
            .query()
            .and_then(|q| q.strip_prefix("p="))
            .map(percent_decode)
        {
            Some(p) => match image_file(config_dir, &p) {
                Some((bytes, mime)) => (bytes.into(), mime),
                None => return status(404),
            },
            None => return status(400),
        },
        // The Tabler fonts, for drawing their icons in the page.
        "/icons/tabler-icons.ttf" => (crate::icons::OUTLINE_TTF.into(), "font/ttf"),
        "/icons/tabler-icons-filled.ttf" => (crate::icons::FILLED_TTF.into(), "font/ttf"),
        // An installed app's icon, read from Windows (by its Start menu id, or by the name a
        // key gives).
        "/appicon" => {
            let query = uri.query().unwrap_or("");
            let png = if let Some(id) = query.strip_prefix("id=") {
                crate::installed::icon_png(&percent_decode(id), 64)
            } else if let Some(name) = query.strip_prefix("name=") {
                crate::installed::named_icon_png(&percent_decode(name), 128)
            } else {
                return status(400);
            };
            match png {
                Some(bytes) => (bytes.into(), "image/png"),
                None => return status(404),
            }
        }
        "/cover" => match live::cover() {
            Some(jpeg) => (jpeg.into(), "image/jpeg"),
            None => return status(404),
        },
        _ => return status(404),
    };
    Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(
            header::CONTENT_SECURITY_POLICY,
            format!(
                "default-src 'self'; img-src 'self' data: {plugins}; \
                 style-src 'self' 'unsafe-inline'; font-src 'self'; \
                 frame-src {plugins}",
                plugins = plugins::ORIGIN
            ),
        )
        .header(header::CACHE_CONTROL, "no-store")
        .body(body)
        .unwrap_or_else(|_| status(500))
}

fn status(code: u16) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(code)
        .body(Cow::Borrowed(&[][..]))
        .expect("a bare status response is valid")
}

/// Only image files are served, so a page can't read anything else from the disk.
fn image_file(config_dir: &Path, p: &str) -> Option<(Vec<u8>, &'static str)> {
    // Not from another computer: opening one would make Windows sign in there.
    if crate::config::is_network_path(p) {
        return None;
    }
    let path = config_dir.join(p);
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        _ => return None,
    };
    std::fs::read(&path).ok().map(|b| (b, mime))
}

/// What Settings is told about the newest release: `newer` is it when it's newer than this copy.
fn update_json(r: Option<&crate::update::Release>) -> Json {
    json!({
        "current": crate::update::CURRENT,
        "latest": r.map(|r| r.version.clone()),
        "newer": r.filter(|r| r.is_newer()).map(|r| json!({ "version": r.version, "page": r.page })),
    })
}
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(windows)]
fn open_in_notepad(path: &Path) {
    if let Err(e) = std::process::Command::new("notepad.exe").arg(path).spawn() {
        log!("settings: opening {}: {e}", path.display());
    }
}

/// On macOS and Linux: in TextEdit, or the desktop's editor.
#[cfg(unix)]
fn open_in_notepad(path: &Path) {
    if let Err(e) = crate::unix::edit(path) {
        log!("settings: opening {}: {e:#}", path.display());
    }
}

/// Put the page in the window: WebView2 and macOS's WebKit take the window itself.
#[cfg(any(windows, target_os = "macos"))]
pub fn build_webview(builder: WebViewBuilder<'_>, window: &Window) -> wry::Result<WebView> {
    builder.build(window)
}

/// Put the page in the window: WebKitGTK goes into the window's GTK box, which also works
/// under Wayland.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn build_webview(builder: WebViewBuilder<'_>, window: &Window) -> wry::Result<WebView> {
    use tao::platform::unix::WindowExtUnix;
    use wry::WebViewBuilderExtUnix;
    match window.default_vbox() {
        Some(vbox) => builder.build_gtk(vbox),
        None => builder.build(window),
    }
}

/// macOS's menu bar for the window: copy and paste reach the page only through an Edit menu.
#[cfg(target_os = "macos")]
fn mac_menu() -> Option<tray_icon::menu::Menu> {
    use tray_icon::menu::{Menu, PredefinedMenuItem as Item, Submenu};
    let menu = Menu::new();
    let app = Submenu::new("MisterHUB", true);
    app.append_items(&[
        &Item::hide(None),
        &Item::hide_others(None),
        &Item::show_all(None),
    ])
    .ok()?;
    let edit = Submenu::new("Edit", true);
    edit.append_items(&[
        &Item::undo(None),
        &Item::redo(None),
        &Item::separator(),
        &Item::cut(None),
        &Item::copy(None),
        &Item::paste(None),
        &Item::select_all(None),
    ])
    .ok()?;
    menu.append_items(&[&app, &edit]).ok()?;
    menu.init_for_nsapp();
    Some(menu)
}

/// The file another MisterHUB leaves to have this window come forward.
#[cfg(unix)]
fn focus_file() -> PathBuf {
    crate::unix::runtime_dir().join("settings-focus")
}

/// Come forward when [`focus_existing`] asks.
#[cfg(unix)]
fn watch_for_focus(proxy: EventLoopProxy<UserEvent>) {
    let file = focus_file();
    let _ = std::fs::remove_file(&file);
    let _ = std::thread::Builder::new()
        .name("settings-focus".into())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(300));
                if std::fs::remove_file(&file).is_ok()
                    && proxy.send_event(UserEvent::Focus).is_err()
                {
                    return;
                }
            }
        });
}

/// Programs with a window open now, one entry each (`exe` without `.exe`, and a window title),
/// for the profile panel's app suggestions.
fn open_apps() -> Json {
    let mut out: Vec<Json> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for w in crate::foreground::open_windows() {
        let exe = w.exe.to_lowercase();
        let exe = exe.strip_suffix(".exe").unwrap_or(&exe).to_owned();
        if exe.is_empty() || seen.contains(&exe) {
            continue;
        }
        seen.push(exe.clone());
        out.push(json!({ "exe": exe, "title": w.title }));
    }
    out.sort_by_key(|v| v["exe"].as_str().unwrap_or_default().to_owned());
    Json::Array(out)
}

/// The profile names the page already has, so imports don't clash with them.
fn taken(args: &Json) -> Vec<String> {
    args["taken"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}

/// Imported profiles, with what they'd do besides pressing keys: a file from someone else is
/// reviewed as a gallery profile is. The page gives the plugins' settings back (`importDone`) if
/// the profiles are added.
fn imported_json(i: crate::mhz::Imported) -> Json {
    let mut review = gallery::review(&i.profiles);
    review.extend(gallery::review_settings(&i.profiles, &i.plugin_settings));
    review.sort_by_key(|x| x["level"] != "danger");
    json!({
        "profiles": i.profiles,
        "notes": i.notes,
        "review": review,
        "pluginSettings": i.plugin_settings,
    })
}

/// The time now in each of `zones` (Windows time zone names), as clocks show it.
fn zone_times(zones: &Json) -> Json {
    let mut out = serde_json::Map::new();
    for z in zones
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Json::as_str)
    {
        if let Some((time, weekday, day, month_day)) = crate::live::clock_in(z) {
            out.insert(
                z.to_owned(),
                json!({ "time": time, "key": format!("{weekday} {day}"), "dial": format!("{weekday}, {month_day}") }),
            );
        }
    }
    Json::Object(out)
}

/// The playback (or recording) devices plugged in now, for the device-switching actions.
/// Read on a thread of its own, which can join the kind of COM apartment Core Audio wants
/// whatever this window's thread has joined.
fn audio_devices(input: bool) -> Json {
    let list = std::thread::spawn(move || {
        crate::volume::Volume::new()
            .and_then(|v| v.devices(input))
            .unwrap_or_default()
    })
    .join()
    .unwrap_or_default();
    Json::Array(
        list.into_iter()
            .map(|d| json!({ "name": d.name, "default": d.default }))
            .collect(),
    )
}

/// The window's own theme for the setting: none follows Windows.
fn window_theme(choice: ThemeChoice) -> Option<Theme> {
    match choice {
        ThemeChoice::System => None,
        ThemeChoice::Light => Some(Theme::Light),
        ThemeChoice::Dark => Some(Theme::Dark),
    }
}

/// The page's colour scheme for the setting: auto follows Windows.
fn page_theme(choice: ThemeChoice) -> wry::Theme {
    match choice {
        ThemeChoice::System => wry::Theme::Auto,
        ThemeChoice::Light => wry::Theme::Light,
        ThemeChoice::Dark => wry::Theme::Dark,
    }
}

/// The page's background for the theme the window has now.
fn background(window: &Window) -> [u8; 3] {
    if window.theme() == Theme::Light {
        LIGHT_BACKGROUND
    } else {
        DARK_BACKGROUND
    }
}

/// After the theme changed: the title bar and what shows before the page draws.
fn follow_theme(window: &Window, webview: &WebView) {
    tint_title_bar(window);
    let [r, g, b] = background(window);
    let _ = webview.set_background_color((r, g, b, 255));
}

/// macOS and Linux draw the title bar in the window's theme already.
#[cfg(unix)]
fn tint_title_bar(_window: &Window) {}

/// Colour the title bar like the page (Windows 11; ignored by older versions).
#[cfg(windows)]
fn tint_title_bar(window: &Window) {
    let [r, g, b] = background(window);
    let color = COLORREF(u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16);
    let hwnd = HWND(window.hwnd() as _);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            (&color as *const COLORREF).cast(),
            size_of::<COLORREF>() as u32,
        );
    }
}

/// One settings window at a time. The lock is kept until the process ends.
#[cfg(unix)]
fn first_instance() -> anyhow::Result<bool> {
    static HELD: std::sync::OnceLock<crate::unix::Lock> = std::sync::OnceLock::new();
    match crate::unix::Lock::take(crate::unix::SETTINGS_LOCK) {
        Some(lock) => {
            let _ = HELD.set(lock);
            Ok(true)
        }
        None => Ok(false),
    }
}

/// Whether a settings window is open, this program's own included.
#[cfg(unix)]
pub fn is_open() -> bool {
    crate::unix::Lock::take(crate::unix::SETTINGS_LOCK).is_none()
}

#[cfg(unix)]
fn focus_existing() {
    let _ = std::fs::write(focus_file(), b"");
}

/// One settings window at a time. The mutex handle is never closed, so it lasts until the
/// process ends.
#[cfg(windows)]
fn first_instance() -> anyhow::Result<bool> {
    unsafe { CreateMutexW(None, true, w!(r"Local\misterhub-settings")) }?;
    Ok(unsafe { GetLastError() } != ERROR_ALREADY_EXISTS)
}

/// Whether a settings window is open, this program's own included.
#[cfg(windows)]
pub fn is_open() -> bool {
    // SAFETY: plain Win32 calls; the handle is closed right away.
    unsafe {
        match OpenMutexW(
            SYNCHRONIZATION_SYNCHRONIZE,
            false,
            w!(r"Local\misterhub-settings"),
        ) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

#[cfg(windows)]
fn focus_existing() {
    // Only a window of this program: another may share the title, such as a folder called
    // MisterHUB open in File Explorer, or the service's hidden window.
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "MisterHUB.exe".into());
    unsafe {
        if let Some(hwnd) = crate::foreground::find(&exe, TITLE) {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// `address`, if it's the one saved in `config` under `[table] key`: a saved password or token
/// only ever goes there, whatever address the page names. The page saves before it asks.
fn saved_address<'a>(
    config: &Path,
    table: &str,
    key: &str,
    address: &'a str,
) -> anyhow::Result<&'a str> {
    let text = std::fs::read_to_string(config).unwrap_or_default();
    let doc: toml::Table = toml::from_str(&text).unwrap_or_default();
    let saved = doc
        .get(table)
        .and_then(|t| t.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or(if table == "obs" {
            crate::obs::DEFAULT_ADDRESS
        } else {
            ""
        });
    let norm = |s: &str| s.trim().trim_end_matches('/').to_ascii_lowercase();
    if norm(saved).is_empty() || norm(saved) != norm(address) {
        anyhow::bail!(
            "the saved password or token only goes to the address in your settings: \
             wait for it to save, then try again"
        );
    }
    Ok(address)
}

/// What `cmd` asks of Home Assistant or OBS, when it's one of those. A password or token that's
/// typed goes where the page says; a saved one only to the address saved in `config`, which is
/// checked now.
fn connection_job(cmd: &str, args: &Json, config: &Path) -> Option<services::Job> {
    let ha = args["url"].as_str().unwrap_or("");
    let obs = obs_address(&args["address"]);
    let typed = |name: &str| {
        let t = args[name].as_str().map(str::trim);
        t.filter(|t| !t.is_empty()).map(str::to_owned)
    };
    let secret = if cmd == "haTest" { "token" } else { "password" };
    let typed = typed(secret).filter(|_| matches!(cmd, "haTest" | "obsTest"));
    let at = match cmd {
        "haTest" | "haEntities" if typed.is_some() => Ok(ha),
        "haTest" | "haEntities" => saved_address(config, "home_assistant", "url", ha),
        "obsTest" if typed.is_some() => Ok(obs),
        "obsTest" | "obsLists" | "obsInside" => saved_address(config, "obs", "address", obs),
        _ => return None,
    };
    let at = match at {
        Ok(at) => at.to_owned(),
        Err(e) => return Some(Box::new(move || Err(e))),
    };
    Some(match cmd {
        "haTest" => {
            Box::new(move || crate::home_assistant::test(&at, typed.as_deref()).map(Json::String))
        }
        "haEntities" => Box::new(move || {
            Ok(crate::home_assistant::entities(&at)?
                .into_iter()
                .map(|(id, n)| {
                    json!({ "id": id, "name": n.name, "value": n.value, "level": n.level, "on": n.is_on() })
                })
                .collect())
        }),
        "obsTest" => Box::new(move || {
            let v = match typed {
                Some(password) => crate::obs::ask_with(&at, &password, "GetVersion")?,
                None => crate::obs::ask(&at, "GetVersion", Json::Null)?,
            };
            let version = v["obsVersion"].as_str().unwrap_or("");
            Ok(json!(format!("OBS {version} answered")))
        }),
        "obsLists" => Box::new(move || obs_lists(&at)),
        _ => {
            let args = args.clone();
            Box::new(move || obs_inside(&at, &args))
        }
    })
}

/// OBS's scenes, inputs and transitions, by name.
fn obs_lists(at: &str) -> anyhow::Result<Json> {
    let names = |v: &Json, list: &str, field: &str| -> Vec<String> {
        v[list]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s[field].as_str().map(str::to_owned))
            .collect()
    };
    let scenes = crate::obs::ask(at, "GetSceneList", Json::Null)?;
    let inputs = crate::obs::ask(at, "GetInputList", Json::Null)?;
    let transitions = crate::obs::ask(at, "GetSceneTransitionList", Json::Null)?;
    let mut scenes = names(&scenes, "scenes", "sceneName");
    // OBS lists scenes bottom first.
    scenes.reverse();
    Ok(json!({
        "scenes": scenes,
        "inputs": names(&inputs, "inputs", "inputName"),
        "transitions": names(&transitions, "transitions", "transitionName"),
    }))
}

/// What's in a scene, or the filters on a source.
fn obs_inside(at: &str, args: &Json) -> anyhow::Result<Json> {
    let (request, asked, list, field) = if args["scene"].is_string() {
        let q = json!({ "sceneName": args["scene"] });
        ("GetSceneItemList", q, "sceneItems", "sourceName")
    } else {
        let q = json!({ "sourceName": args["source"] });
        ("GetSourceFilterList", q, "filters", "filterName")
    };
    let got = crate::obs::ask(at, request, asked)?;
    let names = got[list].as_array().into_iter().flatten();
    Ok(names.map(|n| n[field].clone()).collect())
}

/// The secrets the page may set or ask about; nothing else.
fn secret_name(name: &Json) -> anyhow::Result<&'static str> {
    match name.as_str() {
        Some("obs") => Ok(crate::secrets::OBS),
        Some("home_assistant") => Ok(crate::secrets::HOME_ASSISTANT),
        other => Err(anyhow::anyhow!("no secret called {other:?}")),
    }
}

/// OBS's address as the page gives it, or the usual one.
fn obs_address(address: &Json) -> &str {
    address
        .as_str()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .unwrap_or(crate::obs::DEFAULT_ADDRESS)
}

/// Keep the hub on its profile, or let it follow apps again: only a running MisterHUB can.
fn pin(on: bool) -> anyhow::Result<Json> {
    let heard = live::request(&json!({ "t": "pin", "on": on }));
    anyhow::ensure!(heard, "MisterHUB isn’t running");
    Ok(Json::Null)
}

/// Flip the lights switch: kept in the state file, and told to a running MisterHUB at once
/// (one started later reads the file).
fn set_lights(mode: &Json) -> anyhow::Result<Json> {
    let s = mode
        .as_str()
        .and_then(crate::config::LightSwitch::from_name)
        .context("lights: on, dim or off")?;
    crate::state::set_lights(s)?;
    live::request(&json!({ "t": "lights", "mode": s.name() }));
    Ok(Json::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_query_paths() {
        assert_eq!(percent_decode("img%5Cplay%20key.png"), r"img\play key.png");
        assert_eq!(percent_decode("C%3A%2Fx.png"), "C:/x.png");
        assert_eq!(percent_decode("50%"), "50%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }

    #[test]
    fn a_profiles_name_makes_a_file_name() {
        assert_eq!(file_name("chrome: YouTube"), "chrome_ YouTube");
        assert_eq!(file_name("..\\a/b"), "___a_b");
        assert_eq!(
            file_name(" \u{41f}\u{440}\u{43e} "),
            "\u{41f}\u{440}\u{43e}"
        );
        assert_eq!(file_name("  "), "profile");
    }

    #[test]
    fn saved_secrets_only_go_to_the_saved_address() {
        let config =
            std::env::temp_dir().join(format!("misterhub-secrets-{}.toml", std::process::id()));
        std::fs::write(&config, "[obs]\naddress = \"ws://127.0.0.1:1\"\n").unwrap();
        // Nothing listens here either, so what's let through fails to connect.
        let ask = |cmd: &str, args: Json| {
            let job = connection_job(cmd, &args, &config).unwrap();
            format!("{:#}", job().unwrap_err())
        };
        let refused = "only goes to the address in your settings";
        for cmd in ["obsTest", "obsLists", "obsInside"] {
            let e = ask(cmd, json!({ "address": "ws://127.0.0.1:2" }));
            assert!(e.contains(refused), "{cmd}: {e}");
        }
        // One that's typed may go to an address that isn't saved yet; a blank one isn't one.
        let typed = json!({ "address": "ws://127.0.0.1:2", "password": "typed" });
        let e = ask("obsTest", typed);
        assert!(!e.contains(refused), "{e}");
        let blank = json!({ "address": "ws://127.0.0.1:2", "password": " " });
        assert!(ask("obsTest", blank).contains(refused));
        // The lists take no typed password.
        let typed = json!({ "address": "ws://127.0.0.1:2", "password": "typed" });
        assert!(ask("obsLists", typed).contains(refused));
        for cmd in ["haTest", "haEntities"] {
            let e = ask(cmd, json!({ "url": "http://127.0.0.1:2" }));
            assert!(e.contains(refused), "{cmd}: {e}");
        }
        assert!(connection_job("save", &json!({}), &config).is_none());
        let _ = std::fs::remove_file(&config);
    }

    #[test]
    fn serves_only_images() {
        let dir = std::env::temp_dir();
        assert!(image_file(&dir, "config.toml").is_none());
        assert!(image_file(&dir, "nothing-here.png").is_none());
    }
}
