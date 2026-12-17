//! Lights out with the computer: when Windows goes to sleep, shuts down, restarts or signs out,
//! the hub's screens and lights go dark (the hub keeps its USB power in all of those, so it
//! would otherwise stay lit); when Windows wakes, they come back.
//!
//! Windows tells top-level windows about both, so a hidden one listens on a thread of its own
//! and passes them to the service, waiting (briefly) for the lights to be out before letting
//! Windows go on.

use std::sync::OnceLock;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, ENDSESSION_LOGOFF, GetMessageW, MSG,
    PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, RegisterClassW, WINDOW_EX_STYLE,
    WM_ENDSESSION, WM_POWERBROADCAST, WM_QUERYENDSESSION, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::w;

use crate::log;
use crate::service::Command;

/// How long Windows is held up while the lights go out.
const WAIT: Duration = Duration::from_secs(3);

static SERVICE: OnceLock<Sender<Command>> = OnceLock::new();

/// Start listening, passing what happens to the service through `commands`.
pub fn watch(commands: Sender<Command>) {
    if SERVICE.set(commands).is_err() {
        return;
    }
    let _ = std::thread::Builder::new().name("power".into()).spawn(|| {
        if let Err(e) = listen() {
            log!("can't tell when the computer sleeps or shuts down: {e}");
        }
    });
}

fn listen() -> windows::core::Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = w!("MisterHUBPower");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        // A top-level window that is never shown: a message-only one wouldn't hear these.
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            w!("MisterHUB"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

unsafe extern "system" fn on_message(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_POWERBROADCAST => {
            match w.0 as u32 {
                PBT_APMSUSPEND => lights_out("the computer is going to sleep"),
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => lights_on(),
                _ => {}
            }
            LRESULT(1)
        }
        // Never stand in the way of shutting down.
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            if w.0 != 0 {
                lights_out(if l.0 as u32 & ENDSESSION_LOGOFF != 0 {
                    "signing out"
                } else {
                    "Windows is shutting down"
                });
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

/// Have the service put the hub's screens and lights out, and wait until it has.
fn lights_out(why: &'static str) {
    let Some(service) = SERVICE.get() else { return };
    let (done, wait) = mpsc::channel();
    if service.send(Command::Sleep(why, done)).is_ok() {
        let _ = wait.recv_timeout(WAIT);
    }
}

fn lights_on() {
    if let Some(service) = SERVICE.get() {
        let _ = service.send(Command::Wake);
    }
}
