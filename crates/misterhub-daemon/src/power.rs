//! Lights out with the computer: when Windows goes to sleep, shuts down, restarts or signs out,
//! the hub's screens and lights go dark (the hub keeps its USB power in all of those, so it
//! would otherwise stay lit); when Windows wakes, they come back. The same when Windows turns
//! the monitors off and on again, as its power settings say.
//!
//! Windows tells top-level windows about both, so a hidden one listens on a thread of its own
//! and passes them to the service, waiting (briefly) for the lights to be out before letting
//! Windows go on.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{POWERBROADCAST_SETTING, RegisterPowerSettingNotification};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTS_CURRENT_SESSION, WTSFreeMemory, WTSINFOEXW,
    WTSQuerySessionInformationW, WTSRegisterSessionNotification, WTSSessionInfoEx,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DispatchMessageW,
    ENDSESSION_LOGOFF, GetMessageW, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND,
    PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE, RegisterClassW, WINDOW_EX_STYLE, WM_ENDSESSION,
    WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_WTSSESSION_CHANGE, WNDCLASSW, WS_OVERLAPPED,
    WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows::core::{GUID, PWSTR, w};

use crate::log;
use crate::service::Command;

/// How long Windows is held up while the lights go out.
const WAIT: Duration = Duration::from_secs(3);

static SERVICE: OnceLock<Sender<Command>> = OnceLock::new();

/// Whether the monitors are on (or dimmed), as Windows last said. The hub lights up again only
/// while they are.
static DISPLAY_ON: AtomicBool = AtomicBool::new(true);

/// Whether the PC is locked, as Windows last said.
static LOCKED: AtomicBool = AtomicBool::new(false);

/// Whether the PC is locked: whoever is at the hub then may not be who it belongs to.
pub fn locked() -> bool {
    LOCKED.load(Ordering::SeqCst)
}

/// Whether the PC is locked now, for when MisterHUB starts on one that is. `None` when Windows
/// doesn't say.
fn locked_now() -> Option<bool> {
    unsafe {
        let mut info = PWSTR::null();
        let mut size = 0;
        WTSQuerySessionInformationW(
            None,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut info,
            &mut size,
        )
        .ok()?;
        let got = info.0.cast::<WTSINFOEXW>();
        let flags = (size as usize >= size_of::<WTSINFOEXW>() && (*got).Level == 1)
            .then(|| (*got).Data.WTSInfoExLevel1.SessionFlags);
        WTSFreeMemory(info.0.cast());
        // WTS_SESSIONSTATE_LOCK and WTS_SESSIONSTATE_UNLOCK.
        match flags? {
            0 => Some(true),
            1 => Some(false),
            _ => None,
        }
    }
}

/// `GUID_CONSOLE_DISPLAY_STATE`: the monitors went off, on or dim (0, 1, 2).
const DISPLAY_STATE: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);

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
        let hwnd = CreateWindowExW(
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
        // Told at once of the monitors' state, then of each change. The handle lasts as long
        // as MisterHUB.
        if let Err(e) = RegisterPowerSettingNotification(
            HANDLE(hwnd.0),
            &DISPLAY_STATE,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        ) {
            log!("can't tell when the monitors turn off: {e}");
        }
        if let Err(e) = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
            log!("can't tell when the PC is locked: {e}");
        }
        // Changes are told from here on, but not how it is.
        if let Some(on) = locked_now() {
            LOCKED.store(on, Ordering::SeqCst);
        }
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
                PBT_APMSUSPEND => lights_out(crate::service::GOING_TO_SLEEP),
                // Lit when the monitors come on too, if they're off still.
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                    if DISPLAY_ON.load(Ordering::SeqCst) {
                        lights_on();
                    }
                }
                PBT_POWERSETTINGCHANGE => {
                    let setting = l.0 as *const POWERBROADCAST_SETTING;
                    if let Some(s) = unsafe { setting.as_ref() }
                        && s.PowerSetting == DISPLAY_STATE
                        && s.DataLength >= 4
                    {
                        let on = s.Data[0] != 0;
                        if DISPLAY_ON.swap(on, Ordering::SeqCst) != on {
                            if on {
                                lights_on();
                            } else {
                                lights_out("the monitors turned off");
                            }
                        }
                    }
                }
                _ => {}
            }
            LRESULT(1)
        }
        WM_WTSSESSION_CHANGE => {
            match w.0 as u32 {
                WTS_SESSION_LOCK => LOCKED.store(true, Ordering::SeqCst),
                WTS_SESSION_UNLOCK => LOCKED.store(false, Ordering::SeqCst),
                _ => {}
            }
            LRESULT(0)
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
                crate::api::gone();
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

#[cfg(test)]
mod tests {
    #[test]
    fn windows_says_whether_the_pc_is_locked() {
        // Not which: someone may lock it meanwhile. A service has no screen to lock.
        if std::env::var_os("CI").is_none() {
            assert!(super::locked_now().is_some());
        }
    }
}
