//! Master and per-app volume of the default output device, through Windows Core Audio.

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume,
    MMDeviceEnumerator, eConsole, eRender,
};
use windows::core::Interface;

use crate::foreground;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};

pub struct Volume {
    devices: IMMDeviceEnumerator,
}

impl Volume {
    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            // S_FALSE (already initialised) is fine; a different threading model is not.
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let devices = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            Ok(Self { devices })
        }
    }

    /// The endpoint is looked up on every call so a change of default device is followed.
    fn endpoint(&self) -> windows::core::Result<IAudioEndpointVolume> {
        unsafe {
            let dev = self.devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
            dev.Activate(CLSCTX_ALL, None)
        }
    }

    /// Current level 0..=100 and mute state.
    pub fn get(&self) -> windows::core::Result<(u8, bool)> {
        let ep = self.endpoint()?;
        unsafe {
            let level = ep.GetMasterVolumeLevelScalar()?;
            let muted = ep.GetMute()?.as_bool();
            Ok(((level * 100.0).round().clamp(0.0, 100.0) as u8, muted))
        }
    }

    /// Change the level by `delta` percent; turning up also unmutes. Returns the new level.
    pub fn change(&self, delta: i32) -> windows::core::Result<u8> {
        let ep = self.endpoint()?;
        unsafe {
            let now = (ep.GetMasterVolumeLevelScalar()? * 100.0).round() as i32;
            let new = (now + delta).clamp(0, 100);
            ep.SetMasterVolumeLevelScalar(new as f32 / 100.0, std::ptr::null())?;
            if delta > 0 && ep.GetMute()?.as_bool() {
                ep.SetMute(false, std::ptr::null())?;
            }
            Ok(new as u8)
        }
    }

    /// The audio sessions of program `exe` (e.g. `chrome`) on the default output. Matching by
    /// program rather than process catches apps that play from a helper process.
    fn sessions(&self, exe: &str) -> windows::core::Result<Vec<ISimpleAudioVolume>> {
        let want = foreground::program(exe);
        let mut out = Vec::new();
        unsafe {
            let dev = self.devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let manager: IAudioSessionManager2 = dev.Activate(CLSCTX_ALL, None)?;
            let list = manager.GetSessionEnumerator()?;
            for i in 0..list.GetCount()? {
                let Ok(session) = list.GetSession(i) else {
                    continue;
                };
                let Ok(pid) = session
                    .cast::<IAudioSessionControl2>()
                    .and_then(|s| s.GetProcessId())
                else {
                    continue;
                };
                // Process 0 is Windows' own sounds.
                if pid != 0
                    && foreground::exe_name(pid).is_some_and(|n| foreground::program(&n) == want)
                    && let Ok(v) = session.cast::<ISimpleAudioVolume>()
                {
                    out.push(v);
                }
            }
        }
        Ok(out)
    }

    /// The level and mute state of program `exe`'s sound; `None` if it has none.
    pub fn app_get(&self, exe: &str) -> windows::core::Result<Option<(u8, bool)>> {
        let sessions = self.sessions(exe)?;
        let mut level: Option<f32> = None;
        let mut muted = true;
        for s in &sessions {
            unsafe {
                let l = s.GetMasterVolume()?;
                level = Some(level.map_or(l, |m| m.max(l)));
                muted &= s.GetMute()?.as_bool();
            }
        }
        Ok(level.map(|l| ((l * 100.0).round().clamp(0.0, 100.0) as u8, muted)))
    }

    /// Change program `exe`'s level by `delta` percent; turning up also unmutes. `None` if it
    /// has no sound to change.
    pub fn app_change(&self, exe: &str, delta: i32) -> windows::core::Result<Option<u8>> {
        let Some((now, muted)) = self.app_get(exe)? else {
            return Ok(None);
        };
        let new = (now as i32 + delta).clamp(0, 100);
        for s in self.sessions(exe)? {
            unsafe {
                s.SetMasterVolume(new as f32 / 100.0, std::ptr::null())?;
                if delta > 0 && muted {
                    s.SetMute(false, std::ptr::null())?;
                }
            }
        }
        Ok(Some(new as u8))
    }
}
