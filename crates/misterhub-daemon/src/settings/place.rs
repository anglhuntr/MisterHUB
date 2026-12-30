//! Where a window (Settings, the hub on screen) was and how big, so it opens there next time. Kept in the local
//! data folder (it belongs to this PC's screens), not in the config.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tao::dpi::{PhysicalPosition, PhysicalSize};
use tao::event_loop::EventLoopWindowTarget;
use tao::monitor::MonitorHandle;
use tao::window::{Window, WindowBuilder};

use crate::log;

/// The window's outer top-left corner and inner size, in screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
}

/// How much of the title bar must be on a screen for the window to go back there.
const GRAB: i32 = 120;

/// The file for the Settings window's place.
pub const SETTINGS: &str = "settings-window.json";

fn file(name: &str) -> Option<PathBuf> {
    crate::dirs::local().map(|d| d.join(name))
}

/// Open where the window was last time, if that's still on one of the screens.
pub fn restore<T: 'static>(
    name: &str,
    builder: WindowBuilder,
    target: &EventLoopWindowTarget<T>,
) -> WindowBuilder {
    let Some(p) = file(name)
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str::<Place>(&t).ok())
    else {
        return builder;
    };
    let screens: Vec<_> = target.available_monitors().map(|m| rect(&m)).collect();
    if !reachable(&p, &screens) {
        return builder;
    }
    builder
        .with_position(PhysicalPosition::new(p.x, p.y))
        .with_inner_size(PhysicalSize::new(p.width, p.height))
        .with_maximized(p.maximized)
}

/// Whether the window is maximized or minimized. On Windows this asks Windows itself: while
/// the window is being maximized, tao's own answer still says it isn't.
#[cfg(windows)]
fn not_normal(window: &Window) -> bool {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsZoomed};
    let hwnd = HWND(window.hwnd() as _);
    unsafe { IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() }
}

#[cfg(not(windows))]
fn not_normal(window: &Window) -> bool {
    window.is_maximized() || window.is_minimized()
}

/// The window's place now, while it is neither maximized nor minimized.
pub fn normal(window: &Window) -> Option<Place> {
    if not_normal(window) {
        return None;
    }
    let at = window.outer_position().ok()?;
    let size = window.inner_size();
    // Windows parks a minimized window far off screen.
    (at.x > -30_000 && at.y > -30_000 && size.width > 0 && size.height > 0).then_some(Place {
        x: at.x,
        y: at.y,
        width: size.width,
        height: size.height,
        maximized: false,
    })
}

/// Remember the window's place as it closes: `last` is where it was before it was maximized.
pub fn save(name: &str, window: &Window, last: Option<Place>) {
    let Some(mut p) = normal(window).or(last) else {
        return;
    };
    p.maximized = window.is_maximized();
    let Some(f) = file(name) else { return };
    let text = serde_json::to_string(&p).unwrap_or_default();
    if let Err(e) = std::fs::write(&f, text) {
        log!(
            "settings: remembering the window's place in {}: {e}",
            f.display()
        );
    }
}

fn rect(m: &MonitorHandle) -> (i32, i32, i32, i32) {
    let at = m.position();
    let size = m.size();
    let w = i32::try_from(size.width).unwrap_or(i32::MAX);
    let h = i32::try_from(size.height).unwrap_or(i32::MAX);
    (at.x, at.y, at.x.saturating_add(w), at.y.saturating_add(h))
}

/// Whether enough of the window's top edge lies on a screen to drag it by.
fn reachable(p: &Place, screens: &[(i32, i32, i32, i32)]) -> bool {
    let right =
        p.x.saturating_add(i32::try_from(p.width).unwrap_or(i32::MAX));
    screens.iter().any(|&(l, t, r, b)| {
        let across = right.min(r) - p.x.max(l);
        across >= GRAB && p.y >= t && p.y + 20 <= b
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: (i32, i32, i32, i32) = (0, 0, 1920, 1080);
    const LEFT: (i32, i32, i32, i32) = (-2560, -200, 0, 1240);

    fn at(x: i32, y: i32) -> Place {
        Place {
            x,
            y,
            width: 1240,
            height: 800,
            maximized: false,
        }
    }

    #[test]
    fn goes_back_only_where_it_can_be_grabbed() {
        assert!(reachable(&at(100, 100), &[ONE]));
        assert!(
            reachable(&at(-1000, 100), &[ONE]),
            "partly off the left edge"
        );
        assert!(!reachable(&at(-1200, 100), &[ONE]), "only a sliver left");
        assert!(
            !reachable(&at(100, -50), &[ONE]),
            "title bar above the screen"
        );
        assert!(!reachable(&at(100, 1070), &[ONE]), "below the screen");
        assert!(!reachable(&at(-2000, 0), &[ONE]), "on a screen that's gone");
        assert!(reachable(&at(-2000, 0), &[ONE, LEFT]));
    }

    #[test]
    fn reads_back_what_it_wrote() {
        let p = Place {
            maximized: true,
            ..at(-5, 7)
        };
        let back: Place = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
        let old: Place = serde_json::from_str(r#"{"x":1,"y":2,"width":3,"height":4}"#).unwrap();
        assert!(!old.maximized);
    }
}
