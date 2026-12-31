//! A small note near the bottom of the screen that says what the hub just did: the level a knob
//! went to, or the profile that came up. Clicks go through it, it never takes the keyboard, and
//! it stays away while a game or a talk has the whole screen. Only on Windows.

use std::path::PathBuf;

/// What a note says: `title` on the left, `value` on the right, and a bar for a `level`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub value: String,
    pub level: Option<u8>,
    /// Greyed out: muted.
    pub dim: bool,
}

impl Notice {
    /// `title` at `level` percent, or muted.
    pub fn level(title: impl Into<String>, level: u8, muted: bool) -> Self {
        Self {
            title: title.into(),
            value: if muted {
                crate::i18n::tr("Muted").into_owned()
            } else {
                format!("{level}%")
            },
            level: Some(level.min(100)),
            dim: muted,
        }
    }
}

/// Take whether levels are to be shown, and the font, from a newly loaded config.
pub fn set_up(cfg: &crate::config::Config) {
    // Tests put nothing on the screen of whoever runs them.
    if !cfg!(test) {
        imp::set_up(cfg.notices != crate::config::Notices::Off, cfg.font.clone());
    }
}

/// Show `n`, over the one before. Returns at once.
pub fn show(n: Notice) {
    imp::show(n);
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn set_up(_on: bool, _font: Option<PathBuf>) {}

    pub fn show(_n: Notice) {}
}

#[cfg(windows)]
mod imp {
    use std::sync::Mutex;
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
        CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
        GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow, SelectObject,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
        SetThreadDpiAwarenessContext,
    };
    use windows::Win32::UI::Shell::{
        QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
        SHQueryUserNotificationState,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow, MSG,
        PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE, ShowWindow, ULW_ALPHA,
        UpdateLayeredWindow, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };
    use windows::core::w;

    use super::*;
    use crate::log;
    use crate::render::Renderer;

    /// How long a note stays.
    const STAYS: Duration = Duration::from_millis(1400);
    /// How long it takes to fade out after that.
    const FADES: Duration = Duration::from_millis(180);
    /// Its size, and how far above the bottom of the screen it is, at 100 %.
    const SIZE_AT_1: (f32, f32) = (300.0, 58.0);
    const ABOVE: f32 = 72.0;

    struct Told {
        on: bool,
        font: Option<PathBuf>,
        to: Option<Sender<(Notice, Option<PathBuf>)>>,
    }

    static TOLD: Mutex<Told> = Mutex::new(Told {
        on: false,
        font: None,
        to: None,
    });

    fn told() -> std::sync::MutexGuard<'static, Told> {
        TOLD.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_up(on: bool, font: Option<PathBuf>) {
        let mut t = told();
        t.on = on;
        t.font = font;
    }

    pub fn show(n: Notice) {
        let mut t = told();
        if !t.on {
            return;
        }
        let font = t.font.clone();
        let to = t.to.get_or_insert_with(|| {
            let (to, from) = channel();
            let _ = std::thread::Builder::new()
                .name("notice".into())
                .spawn(move || work(from));
            to
        });
        let _ = to.send((n, font));
    }

    fn work(from: Receiver<(Notice, Option<PathBuf>)>) {
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let mut drawn: Option<(Option<PathBuf>, Renderer)> = None;
        // Nothing runs, and there's no window, until there's something to say.
        while let Ok(first) = from.recv() {
            let mut next = Some(first);
            let mut window = None;
            let mut since = Instant::now();
            loop {
                // Of those that piled up, the last.
                while let Ok(n) = from.try_recv() {
                    next = Some(n);
                }
                if let Some((n, font)) = next.take() {
                    if drawn.as_ref().is_none_or(|(f, _)| *f != font) {
                        drawn = Renderer::new(font.as_deref()).ok().map(|r| (font, r));
                    }
                    since = Instant::now();
                    if let Some((_, r)) = &drawn
                        && !taken()
                    {
                        match Window::over(window.take(), r, &n) {
                            Ok(w) => window = Some(w),
                            Err(e) => log!("showing a note on the screen: {e}"),
                        }
                    }
                }
                let Some(w) = &window else { break };
                pump();
                let gone = since.elapsed();
                let wait = if gone < STAYS {
                    (STAYS - gone).min(Duration::from_millis(100))
                } else if gone < STAYS + FADES {
                    let left = 1.0 - (gone - STAYS).as_secs_f32() / FADES.as_secs_f32();
                    w.fade((left * 255.0) as u8);
                    Duration::from_millis(16)
                } else {
                    break;
                };
                match from.recv_timeout(wait) {
                    Ok(n) => next = Some(n),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    }

    /// Whether something has the whole screen to itself: a game, a film or a talk.
    fn taken() -> bool {
        unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| {
            [
                QUNS_BUSY,
                QUNS_RUNNING_D3D_FULL_SCREEN,
                QUNS_PRESENTATION_MODE,
            ]
            .contains(&s)
        })
    }

    fn pump() {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe { DispatchMessageW(&msg) };
        }
    }

    struct Window(HWND);

    impl Drop for Window {
        fn drop(&mut self) {
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    impl Window {
        /// Show `n` on the screen that's in use, in window `was` if there is one.
        fn over(was: Option<Window>, r: &Renderer, n: &Notice) -> windows::core::Result<Window> {
            unsafe {
                let screen = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                GetMonitorInfoW(screen, &mut info).ok()?;
                let (mut dpi, mut same) = (96, 96);
                let _ = GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
                let scale = dpi as f32 / 96.0;
                let img = r.notice(SIZE_AT_1, scale, n);
                let (wide, tall) = (img.width() as i32, img.height() as i32);
                let work = info.rcWork;
                let at = POINT {
                    x: (work.left + work.right - wide) / 2,
                    y: work.bottom - tall - (ABOVE * scale) as i32,
                };
                let w = match was {
                    Some(w) => w,
                    None => Self::new()?,
                };
                w.draw(&img, at)?;
                let _ = ShowWindow(w.0, SW_SHOWNOACTIVATE);
                Ok(w)
            }
        }

        fn new() -> windows::core::Result<Window> {
            unsafe {
                let instance = GetModuleHandleW(None)?;
                let class = w!("MisterHUBNotice");
                // Known already after the first time.
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(proc),
                    hInstance: instance.into(),
                    lpszClassName: class,
                    ..Default::default()
                });
                CreateWindowExW(
                    WS_EX_LAYERED
                        | WS_EX_TRANSPARENT
                        | WS_EX_TOPMOST
                        | WS_EX_TOOLWINDOW
                        | WS_EX_NOACTIVATE,
                    class,
                    w!("MisterHUB"),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(instance.into()),
                    None,
                )
                .map(Window)
            }
        }

        fn draw(&self, img: &image::RgbaImage, at: POINT) -> windows::core::Result<()> {
            let (wide, tall) = (img.width() as i32, img.height() as i32);
            unsafe {
                let dc = CreateCompatibleDC(None);
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: wide,
                        // From the top down.
                        biHeight: -tall,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bits = std::ptr::null_mut();
                let made = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0);
                let Ok(bitmap) = made else {
                    let _ = DeleteDC(dc);
                    return Err(windows::core::Error::from_thread());
                };
                let to = std::slice::from_raw_parts_mut(
                    bits.cast::<u8>(),
                    wide as usize * tall as usize * 4,
                );
                for (to, p) in to.as_chunks_mut::<4>().0.iter_mut().zip(img.pixels()) {
                    let [r, g, b, a] = p.0;
                    // Windows wants each color multiplied by how solid it is.
                    let by = |c: u8| (u16::from(c) * u16::from(a) / 255) as u8;
                    to.copy_from_slice(&[by(b), by(g), by(r), a]);
                }
                let was = SelectObject(dc, bitmap.into());
                let done = UpdateLayeredWindow(
                    self.0,
                    None,
                    Some(&at),
                    Some(&SIZE { cx: wide, cy: tall }),
                    Some(dc),
                    Some(&POINT::default()),
                    COLORREF(0),
                    Some(&solid(255)),
                    ULW_ALPHA,
                );
                SelectObject(dc, was);
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(dc);
                done
            }
        }

        fn fade(&self, to: u8) {
            let _ = unsafe {
                UpdateLayeredWindow(
                    self.0,
                    None,
                    None,
                    None,
                    None,
                    None,
                    COLORREF(0),
                    Some(&solid(to)),
                    ULW_ALPHA,
                )
            };
        }
    }

    unsafe extern "system" fn proc(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(w, msg, wp, lp) }
    }

    fn solid(alpha: u8) -> BLENDFUNCTION {
        BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_says_how_much_or_that_its_muted() {
        let n = Notice::level("Volume", 45, false);
        assert_eq!((n.value.as_str(), n.level, n.dim), ("45%", Some(45), false));
        let n = Notice::level("Volume", 45, true);
        assert_eq!((n.level, n.dim), (Some(45), true));
        assert!(!n.value.contains('%'));
    }

    /// Look at it: `cargo test -p misterhubd a_note_on_the_screen -- --ignored`
    #[test]
    #[ignore = "shows on the screen"]
    fn a_note_on_the_screen() {
        imp::set_up(true, None);
        for i in 0..20 {
            show(Notice::level("Volume", 40 + i, false));
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        std::thread::sleep(std::time::Duration::from_millis(2500));
    }
}
