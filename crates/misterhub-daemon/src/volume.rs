//! Master and per-app volume of the default output device, the default microphone, and which
//! devices are the defaults, through Windows Core Audio.

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{CoTaskMemFree, STGM_READ};
use windows::Win32::System::Variant::VT_LPWSTR;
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
        self.endpoint_of(eRender)
    }

    fn endpoint_of(&self, flow: EDataFlow) -> windows::core::Result<IAudioEndpointVolume> {
        unsafe {
            let dev = self.devices.GetDefaultAudioEndpoint(flow, eConsole)?;
            dev.Activate(CLSCTX_ALL, None)
        }
    }

    /// The default microphone's level 0..=100 and mute state.
    pub fn mic_get(&self) -> windows::core::Result<(u8, bool)> {
        let ep = self.endpoint_of(eCapture)?;
        unsafe {
            let level = ep.GetMasterVolumeLevelScalar()?;
            Ok((
                (level * 100.0).round().clamp(0.0, 100.0) as u8,
                ep.GetMute()?.as_bool(),
            ))
        }
    }

    /// Change the default microphone's level by `delta` percent. Returns the new level.
    pub fn mic_change(&self, delta: i32) -> windows::core::Result<u8> {
        let ep = self.endpoint_of(eCapture)?;
        unsafe {
            let now = (ep.GetMasterVolumeLevelScalar()? * 100.0).round() as i32;
            let new = (now + delta).clamp(0, 100);
            ep.SetMasterVolumeLevelScalar(new as f32 / 100.0, std::ptr::null())?;
            Ok(new as u8)
        }
    }

    /// Set the default microphone's level, 0..=100.
    pub fn mic_set(&self, level: u8) -> windows::core::Result<()> {
        let ep = self.endpoint_of(eCapture)?;
        unsafe {
            ep.SetMasterVolumeLevelScalar(f32::from(level.min(100)) / 100.0, std::ptr::null())
        }
    }

    /// Mute the default microphone if it's on, unmute it if it's muted. Returns whether it's
    /// muted now.
    pub fn mic_toggle_mute(&self) -> windows::core::Result<bool> {
        let ep = self.endpoint_of(eCapture)?;
        unsafe {
            let muted = !ep.GetMute()?.as_bool();
            ep.SetMute(muted, std::ptr::null())?;
            Ok(muted)
        }
    }

    /// The playback (`input` false) or recording devices plugged in now, by name, with the
    /// default one marked.
    pub fn devices(&self, input: bool) -> windows::core::Result<Vec<Device>> {
        let flow = if input { eCapture } else { eRender };
        unsafe {
            let default = self
                .devices
                .GetDefaultAudioEndpoint(flow, eConsole)
                .ok()
                .and_then(|d| id_of(&d));
            let list = self.devices.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
            let mut out = Vec::new();
            for i in 0..list.GetCount()? {
                let Ok(dev) = list.Item(i) else { continue };
                let Some(id) = id_of(&dev) else { continue };
                let name = name_of(&dev).unwrap_or_else(|| id.clone());
                out.push(Device {
                    default: default.as_deref() == Some(id.as_str()),
                    id,
                    name,
                });
            }
            Ok(out)
        }
    }

    /// Make the device whose name has `want` in it (or the one after the default, for `next`)
    /// the default for everything: playback or recording, calls included. Returns its name.
    pub fn set_default(&self, input: bool, want: &str) -> anyhow::Result<String> {
        let all = self.devices(input)?;
        let kind = if input { "recording" } else { "playback" };
        let pick = if want.trim().eq_ignore_ascii_case("next") {
            let now = all
                .iter()
                .position(|d| d.default)
                .unwrap_or(all.len().saturating_sub(1));
            all.get((now + 1) % all.len().max(1))
        } else {
            let w = want.trim().to_lowercase();
            all.iter().find(|d| d.name.to_lowercase().contains(&w))
        };
        let Some(dev) = pick else {
            let names: Vec<&str> = all.iter().map(|d| d.name.as_str()).collect();
            anyhow::bail!(
                "no {kind} device called {want:?}; plugged in now: {}",
                names.join(", ")
            );
        };
        policy::make_default(&dev.id)?;
        Ok(dev.name.clone())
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

    /// Set the level, 0..=100; above 0 also unmutes.
    pub fn set(&self, level: u8) -> windows::core::Result<()> {
        let ep = self.endpoint()?;
        unsafe {
            ep.SetMasterVolumeLevelScalar(f32::from(level.min(100)) / 100.0, std::ptr::null())?;
            if level > 0 && ep.GetMute()?.as_bool() {
                ep.SetMute(false, std::ptr::null())?;
            }
        }
        Ok(())
    }

    /// The audio sessions of the programs `apps` (e.g. `chrome`), each with which of them it
    /// is, on every output: an app can play on another one than the default. Matching by program
    /// rather than process catches apps that play from a helper process.
    fn sessions<A: AsRef<str>>(
        &self,
        apps: &[A],
    ) -> windows::core::Result<Vec<(usize, ISimpleAudioVolume)>> {
        let want: Vec<String> = apps
            .iter()
            .map(|a| foreground::program(a.as_ref()))
            .collect();
        let mut out = Vec::new();
        let outputs = unsafe {
            self.devices
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?
        };
        for i in 0..unsafe { outputs.GetCount()? } {
            // One that's just being unplugged doesn't keep the others from being looked at.
            let _ =
                unsafe { outputs.Item(i) }.and_then(|dev| Self::sessions_on(&dev, &want, &mut out));
        }
        Ok(out)
    }

    /// Add those of the programs `want` that play on `dev` to `out`.
    fn sessions_on(
        dev: &IMMDevice,
        want: &[String],
        out: &mut Vec<(usize, ISimpleAudioVolume)>,
    ) -> windows::core::Result<()> {
        unsafe {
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
                    && let Some(name) = foreground::exe_name(pid)
                    && let Some(at) = want.iter().position(|w| foreground::program(&name) == *w)
                    && let Ok(v) = session.cast::<ISimpleAudioVolume>()
                {
                    out.push((at, v));
                }
            }
        }
        Ok(())
    }

    /// The level and mute state of program `exe`'s sound; `None` if it has none.
    pub fn app_get(&self, exe: &str) -> windows::core::Result<Option<(u8, bool)>> {
        let sessions = self.sessions(&[exe])?;
        state_of(sessions.iter().map(|(_, s)| s))
    }

    /// Change the level of each of the programs `apps` by `delta` percent from where it is;
    /// turning up also unmutes. False if none has sound to change.
    pub fn app_change(&self, apps: &[String], delta: i32) -> windows::core::Result<bool> {
        let sessions = self.sessions(apps)?;
        for at in 0..apps.len() {
            let own = || sessions.iter().filter(|(i, _)| *i == at).map(|(_, s)| s);
            let Some((now, muted)) = state_of(own())? else {
                continue;
            };
            let new = (i32::from(now) + delta).clamp(0, 100);
            for s in own() {
                unsafe {
                    s.SetMasterVolume(new as f32 / 100.0, std::ptr::null())?;
                    if delta > 0 && muted {
                        s.SetMute(false, std::ptr::null())?;
                    }
                }
            }
        }
        Ok(!sessions.is_empty())
    }

    /// Mute the programs `apps` if any of their sound is on, unmute them if it's all muted.
    /// Returns whether they're muted now; `None` if they have no sound.
    pub fn app_toggle_mute(&self, apps: &[String]) -> windows::core::Result<Option<bool>> {
        let sessions = self.sessions(apps)?;
        let Some((_, muted)) = state_of(sessions.iter().map(|(_, s)| s))? else {
            return Ok(None);
        };
        for (_, s) in &sessions {
            unsafe { s.SetMute(!muted, std::ptr::null())? };
        }
        Ok(Some(!muted))
    }

    /// Set the programs `apps` to `level`, 0..=100; above 0 also unmutes. False if none has
    /// sound.
    pub fn app_set(&self, apps: &[String], level: u8) -> windows::core::Result<bool> {
        let sessions = self.sessions(apps)?;
        for (_, s) in &sessions {
            unsafe {
                s.SetMasterVolume(f32::from(level.min(100)) / 100.0, std::ptr::null())?;
                if level > 0 && s.GetMute()?.as_bool() {
                    s.SetMute(false, std::ptr::null())?;
                }
            }
        }
        Ok(!sessions.is_empty())
    }
}

/// The level of the loudest of `sessions`, and whether all are muted; `None` if there are none.
fn state_of<'a>(
    sessions: impl Iterator<Item = &'a ISimpleAudioVolume>,
) -> windows::core::Result<Option<(u8, bool)>> {
    let mut level: Option<f32> = None;
    let mut muted = true;
    for s in sessions {
        unsafe {
            let l = s.GetMasterVolume()?;
            level = Some(level.map_or(l, |m| m.max(l)));
            muted &= s.GetMute()?.as_bool();
        }
    }
    Ok(level.map(|l| ((l * 100.0).round().clamp(0.0, 100.0) as u8, muted)))
}

/// An audio device plugged in now.
#[derive(Debug, Clone)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub default: bool,
}

unsafe fn id_of(dev: &IMMDevice) -> Option<String> {
    unsafe {
        let p = dev.GetId().ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// A device's name as Windows shows it, e.g. "Speakers (Realtek(R) Audio)".
unsafe fn name_of(dev: &IMMDevice) -> Option<String> {
    unsafe {
        let store = dev.OpenPropertyStore(STGM_READ).ok()?;
        let mut v = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let inner = &v.Anonymous.Anonymous;
        let name = (inner.vt == VT_LPWSTR)
            .then(|| inner.Anonymous.pwszVal.to_string().ok())
            .flatten();
        let _ = PropVariantClear(&mut v);
        name
    }
}

/// Windows' own way of setting the default audio device, as its Sound settings do. It isn't
/// documented, but has stayed the same since Windows 7, and every tool that switches devices
/// uses it.
#[allow(non_snake_case)]
mod policy {
    use windows::Win32::Media::Audio::{eCommunications, eConsole, eMultimedia};
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
    use windows::core::{GUID, HRESULT, HSTRING, PCWSTR};
    #[allow(unused_imports)] // the `interface` macro refers to it by name
    use windows_core::{IUnknown, IUnknown_Vtbl, interface};

    const POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

    /// Make device `id` the default for every role: games and system sounds, music and
    /// video, and calls.
    pub fn make_default(id: &str) -> windows::core::Result<()> {
        let id = HSTRING::from(id);
        unsafe {
            let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)?;
            for role in [eConsole, eMultimedia, eCommunications] {
                policy
                    .SetDefaultEndpoint(PCWSTR(id.as_ptr()), role.0 as u32)
                    .ok()?;
            }
        }
        Ok(())
    }

    #[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: IUnknown {
        fn GetMixFormat(&self, id: PCWSTR, format: *mut *mut core::ffi::c_void) -> HRESULT;
        fn GetDeviceFormat(
            &self,
            id: PCWSTR,
            default: i32,
            format: *mut *mut core::ffi::c_void,
        ) -> HRESULT;
        fn ResetDeviceFormat(&self, id: PCWSTR) -> HRESULT;
        fn SetDeviceFormat(
            &self,
            id: PCWSTR,
            endpoint: *mut core::ffi::c_void,
            mix: *mut core::ffi::c_void,
        ) -> HRESULT;
        fn GetProcessingPeriod(
            &self,
            id: PCWSTR,
            default: i32,
            period: *mut i64,
            min: *mut i64,
        ) -> HRESULT;
        fn SetProcessingPeriod(&self, id: PCWSTR, period: *mut i64) -> HRESULT;
        fn GetShareMode(&self, id: PCWSTR, mode: *mut core::ffi::c_void) -> HRESULT;
        fn SetShareMode(&self, id: PCWSTR, mode: *mut core::ffi::c_void) -> HRESULT;
        fn GetPropertyValue(
            &self,
            id: PCWSTR,
            store: i32,
            key: *const core::ffi::c_void,
            value: *mut core::ffi::c_void,
        ) -> HRESULT;
        fn SetPropertyValue(
            &self,
            id: PCWSTR,
            store: i32,
            key: *const core::ffi::c_void,
            value: *mut core::ffi::c_void,
        ) -> HRESULT;
        fn SetDefaultEndpoint(&self, id: PCWSTR, role: u32) -> HRESULT;
        fn SetEndpointVisibility(&self, id: PCWSTR, visible: i32) -> HRESULT;
    }
}
