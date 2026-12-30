//! `MisterHUB --on-screen`: the hub in a small window that stays on top. Clicking it doesn't
//! take the keyboard from the program in front, so a key that types or presses a shortcut does
//! it there. (macOS brings the window's program forward all the same.)

use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde_json::json;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Icon, Theme, WindowBuilder};
use wry::{WebContext, WebViewBuilder};

use super::Notes;
use crate::log;
use crate::settings::{self, live, place};

const TITLE: &str = "MisterHUB on screen";
/// Where the window was last time.
const PLACE: &str = "on-screen-window.json";
const BACKGROUND: [u8; 3] = [18, 18, 21];

enum UserEvent {
    Close,
    /// The page can't find MisterHUB any more: ask it again.
    Lost,
    /// It's here now.
    Found(u16, String),
}

/// Open the window in a program of its own (or bring the open one back).
pub fn open() -> anyhow::Result<()> {
    std::process::Command::new(std::env::current_exe()?)
        .arg("--on-screen")
        .spawn()
        .context("opening the hub on screen")?;
    Ok(())
}

pub fn run() -> anyhow::Result<()> {
    if !first_instance()? {
        show_existing();
        return Ok(());
    }
    let (port, key) = ask()?;
    log!("on-screen hub: window open");

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let builder = WindowBuilder::new()
        .with_title(TITLE)
        .with_inner_size(LogicalSize::new(400.0, 640.0))
        .with_min_inner_size(LogicalSize::new(260.0, 220.0))
        .with_always_on_top(true)
        .with_theme(Some(Theme::Dark))
        .with_focused(false)
        .with_focusable(false)
        .with_window_icon(Icon::from_rgba(crate::tray::icon_rgba(64), 64, 64).ok());
    let window = place::restore(PLACE, builder, &event_loop)
        .build(&event_loop)
        .context("creating the window")?;
    let mut last_place = place::normal(&window);

    let mut context = WebContext::new(crate::dirs::browser(std::path::Path::new("OnScreen")));
    let proxy = event_loop.create_proxy();
    let [r, g, b] = BACKGROUND;
    let builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_background_color((r, g, b, 255))
        .with_focused(false)
        // All the page ever asks of its window.
        .with_ipc_handler(move |req| {
            let _ = match req.body().as_str() {
                "close" => proxy.send_event(UserEvent::Close),
                "lost" => proxy.send_event(UserEvent::Lost),
                _ => Ok(()),
            };
        })
        .with_navigation_handler(|url| url.starts_with("http://127.0.0.1:"))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_devtools(cfg!(debug_assertions))
        .with_url(address(port, &key));
    let webview = settings::build_webview(builder, &window).context(settings::WEBVIEW_MISSING)?;

    let proxy = event_loop.create_proxy();
    let mut asking = false;

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            }
            | Event::UserEvent(UserEvent::Close) => {
                place::save(PLACE, &window, last_place);
                log!("on-screen hub: window closed");
                *flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::Lost) if !asking => {
                asking = true;
                let proxy = proxy.clone();
                std::thread::spawn(move || {
                    let _ = match ask() {
                        Ok((port, key)) => proxy.send_event(UserEvent::Found(port, key)),
                        // MisterHUB is gone, and the hub on screen with it.
                        Err(e) => {
                            log!("on-screen hub: {e:#}");
                            proxy.send_event(UserEvent::Close)
                        }
                    };
                });
            }
            Event::UserEvent(UserEvent::Found(port, key)) => {
                asking = false;
                let _ = webview.load_url(&address(port, &key));
            }
            Event::WindowEvent {
                event: WindowEvent::Moved(_) | WindowEvent::Resized(_),
                ..
            } => {
                if let Some(p) = place::normal(&window) {
                    last_place = Some(p);
                }
            }
            _ => {}
        }
    });
}

/// The page, with its key. The address differs each time, as a new `#` alone wouldn't load the
/// page again.
fn address(port: u16, key: &str) -> String {
    let short: String = key.chars().take(6).collect();
    let each = crate::api::random_hex(4).unwrap_or(short);
    format!("http://127.0.0.1:{port}/?{each}#{key}")
}

/// Ask the running MisterHUB to listen, and for the key it leaves.
fn ask() -> anyhow::Result<(u16, String)> {
    let number = crate::api::random_hex(8)?;
    let started = Instant::now();
    // Just started, it may take a moment to hear.
    while !live::request(&json!({ "t": "on_screen", "ask": number })) {
        if started.elapsed() > Duration::from_secs(5) {
            bail!("MisterHUB isn't running: start it first");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    while started.elapsed() < Duration::from_secs(15) {
        if let Some(found) = Notes::read().answer_to(&number) {
            return Ok(found);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    bail!("MisterHUB didn't answer: the log says why")
}

/// One such window at a time. The lock is kept until the process ends.
#[cfg(unix)]
fn first_instance() -> anyhow::Result<bool> {
    static HELD: std::sync::OnceLock<crate::unix::Lock> = std::sync::OnceLock::new();
    match crate::unix::Lock::take("on-screen.lock") {
        Some(lock) => {
            let _ = HELD.set(lock);
            Ok(true)
        }
        None => Ok(false),
    }
}

/// It's always on top, so there's nothing to bring forward.
#[cfg(unix)]
fn show_existing() {
    log!("the on-screen hub is open already");
}

/// One such window at a time. The mutex handle is never closed, so it lasts until the process
/// ends.
#[cfg(windows)]
fn first_instance() -> anyhow::Result<bool> {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::w;
    unsafe { CreateMutexW(None, true, w!(r"Local\misterhub-on-screen")) }?;
    Ok(unsafe { GetLastError() } != ERROR_ALREADY_EXISTS)
}

/// Bring the window that's open back if it was minimized, without giving it the keyboard.
#[cfg(windows)]
fn show_existing() {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_SHOWNOACTIVATE, ShowWindow};
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "MisterHUB.exe".into());
    if let Some(hwnd) = crate::foreground::find(&exe, TITLE) {
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }
}
