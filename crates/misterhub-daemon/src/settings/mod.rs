//! The settings window: a WebView2 page, embedded in the exe, that edits `config.toml`.
//!
//! It runs as its own process (`MisterHUB --settings`), started from the tray, so the hub
//! keeps working while it is open and a problem in the window can't take the service down. It
//! only ever writes the config file; the running service notices the change and applies it.
//!
//! The page talks to this side with small JSON messages (`{id, cmd, args}`), answered through
//! `MH.reply(id, ok, value)`.

mod backups;
mod base;
mod bundle;
pub(crate) mod doc;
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
use windows::Win32::Foundation::{COLORREF, ERROR_ALREADY_EXISTS, GetLastError, HWND};
#[cfg(windows)]
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DwmSetWindowAttribute};
#[cfg(windows)]
use windows::Win32::System::Threading::CreateMutexW;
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
        "license" => "https://github.com/anglhuntr/MisterHUB#licence",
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
}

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
    hid: Option<misterhub_device::HidApi>,
    proxy: EventLoopProxy<UserEvent>,
}

impl State {
    fn new(opts: Options, proxy: EventLoopProxy<UserEvent>) -> Self {
        Self {
            opts,
            on_disk: None,
            backed_up: false,
            hid: None,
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
        if cmd == "getIconPack" {
            // A download, like Node.js below.
            let proxy = self.proxy.clone();
            let dir = self.config_dir();
            std::thread::spawn(move || {
                let (ok, value) = match crate::icons::download_pack(&dir) {
                    Ok(()) => (true, icon_list(&dir)),
                    Err(e) => (false, Json::String(format!("{e:#}"))),
                };
                if !ok {
                    log!("settings: getting Tabler Icons failed: {}", value);
                }
                let _ = proxy.send_event(UserEvent::Reply(id, ok, value));
            });
            return false;
        }
        if let Some(job) = services::job(cmd, args) {
            // Asks a service or waits for someone to sign in: answered when it's done.
            let proxy = self.proxy.clone();
            std::thread::spawn(move || {
                let (ok, value) = match job() {
                    Ok(v) => (true, v),
                    Err(e) => (false, Json::String(format!("{e:#}"))),
                };
                let _ = proxy.send_event(UserEvent::Reply(id, ok, value));
            });
            return false;
        }
        if cmd == "pictures" {
            // Many at once when a profile comes on show: the window doesn't wait for them.
            let (proxy, dir, args) = (self.proxy.clone(), self.config_dir(), args.clone());
            std::thread::spawn(move || {
                let (ok, value) = match pictures::draw(&args, &dir) {
                    Ok(v) => (true, v),
                    Err(e) => (false, Json::String(format!("{e:#}"))),
                };
                let _ = proxy.send_event(UserEvent::Reply(id, ok, value));
            });
            return false;
        }
        if cmd == "getNode" {
            // A download: answered from another thread when it's done.
            let proxy = self.proxy.clone();
            std::thread::spawn(move || {
                let (ok, value) = match plugins::get_node() {
                    Ok(v) => (true, v),
                    Err(e) => (false, Json::String(format!("{e:#}"))),
                };
                log!(
                    "settings: getting Node.js: {}",
                    if ok { "done" } else { "failed" }
                );
                let _ = proxy.send_event(UserEvent::Reply(id, ok, value));
            });
            return false;
        }
        let result = match cmd {
            "load" => self.load(),
            "notice" => Ok(json!(live::notice())),
            "theme" => {
                let choice = ThemeChoice::in_text(&format!("theme = {}", args["theme"]));
                window.set_theme(window_theme(choice));
                #[cfg(windows)]
                let _ = webview.set_theme(page_theme(choice));
                follow_theme(window, webview);
                Ok(Json::Null)
            }
            "icons" => Ok(icon_list(&self.config_dir())),
            "baseProfile" => base::profile(),
            "galleryList" => gallery::list(),
            "galleryGet" => gallery::get(args["id"].as_str().unwrap_or("")),
            // Secrets go in and are asked about, but never come back out to the page.
            "secretSet" => secret_name(&args["name"]).and_then(|n| {
                crate::secrets::set(n, args["value"].as_str().map(str::trim))?;
                Ok(Json::Null)
            }),
            "secretHas" => {
                secret_name(&args["name"]).map(|n| json!(crate::secrets::get(n).is_some()))
            }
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
            "haTest" => (|| {
                let url = args["url"].as_str().unwrap_or("");
                let typed = args["token"].as_str().filter(|t| !t.trim().is_empty());
                if typed.is_none() {
                    self.saved_address("home_assistant", "url", url)?;
                }
                crate::home_assistant::test(url, typed)
            })()
            .map(Json::String),
            "haEntities" => self
                .saved_address("home_assistant", "url", args["url"].as_str().unwrap_or(""))
                .and_then(crate::home_assistant::entities)
                .map(|list| {
                    Json::Array(
                        list.into_iter()
                            .map(|(id, name)| json!({ "id": id, "name": name }))
                            .collect(),
                    )
                }),
            "obsTest" => self
                .saved_address("obs", "address", obs_address(&args["address"]))
                .and_then(|at| crate::obs::ask(at, "GetVersion", Json::Null))
                .map(|v| {
                    json!(format!(
                        "OBS {} answered",
                        v["obsVersion"].as_str().unwrap_or("")
                    ))
                }),
            "obsLists" => (|| -> anyhow::Result<Json> {
                let at = self.saved_address("obs", "address", obs_address(&args["address"]))?;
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
            })(),
            // What's in a scene, or the filters on a source.
            "obsInside" => (|| -> anyhow::Result<Json> {
                let at = self.saved_address("obs", "address", obs_address(&args["address"]))?;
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
            })(),
            // Phones that show the hub, and the hub on this screen.
            "phones" => Ok(crate::on_screen::for_settings()),
            "phoneInvite" => crate::on_screen::invite(args["address"].as_str().unwrap_or("")),
            "phoneCancel" => crate::on_screen::phones::Store::Secret
                .uninvite()
                .map(|()| Json::Null),
            "phoneRemove" => crate::on_screen::phones::Store::Secret
                .remove(args["id"].as_str().unwrap_or(""))
                .map(|()| Json::Null),
            "onScreen" => crate::on_screen::window::open().map(|()| Json::Null),
            "save" => self.save(args),
            "devices" => Ok(self.devices()),
            "getLights" => Ok(json!(crate::state::lights().name())),
            "installedApps" => Ok(json!(*crate::installed::list())),
            "setLights" => set_lights(&args["mode"]),
            "windows" => Ok(open_apps()),
            "audioDevices" => Ok(audio_devices(args["input"].as_bool().unwrap_or(false))),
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
            "importProfiles" => self.import_profiles(window, args),
            "showOnHub" => Ok(json!(live::request(
                &json!({ "t": "show", "profile": args["profile"], "page": args["page"] })
            ))),
            // Cooler Master's own app takes the hub back while it runs.
            "masterHubRuns" => Ok(json!(crate::foreground::is_running("MasterHUB.exe"))),
            "autostart" => self.autostart(args["on"].as_bool()),
            "masterHubApp" => Ok(json!(crate::mhz::app_folder().is_some())),
            "importMasterHubApp" => match crate::mhz::app_folder() {
                Some(dir) => {
                    crate::mhz::from_app(&dir, &self.config_dir(), &taken(args)).map(imported_json)
                }
                None => Ok(Json::Null),
            },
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
            "pluginProfiles" => plugins::profiles(
                &self.opts.config,
                args["uuid"].as_str().unwrap_or(""),
                &taken(args),
            )
            .map(imported_json),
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
            "openNotices" => match notices() {
                Some(file) => {
                    open_in_notepad(&file);
                    Ok(Json::Null)
                }
                None => Err(anyhow::anyhow!("this copy has no third-party notices")),
            },
            // force: ask GitHub now rather than use today's answer.
            "updateCheck" => {
                let age = if args["force"].as_bool() == Some(true) {
                    Duration::ZERO
                } else {
                    crate::update::DAY
                };
                crate::update::latest(age).map(|r| update_json(r.as_ref()))
            }
            "updatePage" => {
                if let Some(r) = crate::update::cached() {
                    crate::update::open_page(&r);
                }
                Ok(Json::Null)
            }
            "updateInstall" => match crate::update::cached().filter(|r| r.is_newer()) {
                Some(r) => {
                    // The setup replaces this exe too, so this window closes once it starts.
                    std::thread::spawn(move || match crate::update::install(&r) {
                        Ok(()) => {
                            std::thread::sleep(Duration::from_secs(1));
                            std::process::exit(0);
                        }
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
        Ok(json!({
            "path": path.display().to_string(),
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
        if !self.backed_up && !current.is_empty() {
            let bak = path.with_extension("toml.bak");
            match std::fs::write(&bak, &current) {
                Ok(()) => self.backed_up = true,
                Err(e) => log!("settings: backing up to {}: {e}", bak.display()),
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

    /// Modules plugged in now, one entry per module.
    fn devices(&mut self) -> Json {
        let found = match &mut self.hid {
            Some(api) => misterhub_device::rescan(api).ok(),
            None => match misterhub_device::api() {
                Ok(api) => {
                    let list = misterhub_device::enumerate(&api);
                    self.hid = Some(api);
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

    fn pick_folder(&self, window: &Window, title: &str) -> Json {
        rfd::FileDialog::new()
            .set_title(title)
            .set_parent(window)
            .pick_folder()
            .map_or(Json::Null, |p| Json::String(p.display().to_string()))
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
        plugins::keep_settings(&self.opts.config, &all.plugin_settings)?;
        log!("settings: imported {} profiles", all.profiles.len());
        Ok(imported_json(all))
    }

    fn export_profiles(&self, window: &Window, args: &Json) -> anyhow::Result<Json> {
        let profiles = args["profiles"].as_array().cloned().unwrap_or_default();
        let file: String = args["name"]
            .as_str()
            .unwrap_or("profiles")
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let Some(dest) = rfd::FileDialog::new()
            .set_title("Export profiles")
            .add_filter("MisterHUB profiles", &["misterhub"])
            .set_file_name(format!("{}.misterhub", file.trim()))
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

/// The icons for the icon picker: the common ones, and Tabler's when its pack is here.
fn icon_list(config_dir: &Path) -> Json {
    use crate::icons::{self, COMMON};
    let dir = icons::pack_dir(config_dir);
    let names = |css: &str| -> Json {
        std::fs::read_to_string(dir.join(css)).map_or(Json::Null, |text| {
            icons::names_in_css(&text)
                .into_iter()
                .map(|(n, c)| json!([n, format!("{:X}", c as u32)]))
                .collect()
        })
    };
    let installed = icons::pack_installed(config_dir);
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
        "installed": installed,
        "version": icons::TABLER_VERSION,
        "size": icons::pack_size(),
        "outline": if installed { names("tabler-icons.min.css") } else { Json::Null },
        "filled": if installed { names("tabler-icons-filled.min.css") } else { Json::Null },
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

/// Write beside the file, then swap it in, so the service never reads half a config.
/// Each writer (Settings, the local API) has its own file to write first, and it's on the disk
/// before it takes the config's place, so a crash or power cut leaves the old config or the new.
pub(crate) fn write_atomically(path: &Path, text: &str) -> anyhow::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension(format!("toml.{}.saving", std::process::id()));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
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
        "/icons/tabler-icons.ttf" | "/icons/tabler-icons-filled.ttf" => {
            let name = uri.path().trim_start_matches("/icons/");
            match std::fs::read(crate::icons::pack_dir(config_dir).join(name)) {
                Ok(bytes) => (bytes.into(), "font/ttf"),
                Err(_) => return status(404),
            }
        }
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
/// reviewed as a gallery profile is.
fn imported_json(i: crate::mhz::Imported) -> Json {
    let review = gallery::review(&i.profiles);
    json!({ "profiles": i.profiles, "notes": i.notes, "review": review })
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

impl State {
    /// `address`, if it's the one saved under `[table] key`: a saved password or token only
    /// ever goes there, whatever address the page names. The page saves before it asks.
    fn saved_address<'a>(
        &self,
        table: &str,
        key: &str,
        address: &'a str,
    ) -> anyhow::Result<&'a str> {
        let text = std::fs::read_to_string(&self.opts.config).unwrap_or_default();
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
    fn serves_only_images() {
        let dir = std::env::temp_dir();
        assert!(image_file(&dir, "config.toml").is_none());
        assert!(image_file(&dir, "nothing-here.png").is_none());
    }
}
