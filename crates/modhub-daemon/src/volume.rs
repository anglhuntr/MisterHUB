//! Master volume of the default output device, through Windows Core Audio.

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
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
}
