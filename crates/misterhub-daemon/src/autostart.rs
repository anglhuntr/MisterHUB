//! "Start with Windows": a value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::{HSTRING, PCWSTR, w};

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE: PCWSTR = w!("MisterHUB");
/// The value used before the project was renamed from modhub.
const LEGACY_VALUE: PCWSTR = w!("modhub");

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn open(access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> anyhow::Result<Key> {
    let mut k = HKEY::default();
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, access, &mut k) };
    if rc != ERROR_SUCCESS {
        anyhow::bail!(
            "opening the Run key: {}",
            windows::core::Error::from(rc.to_hresult())
        );
    }
    Ok(Key(k))
}

/// The command line registered to start at sign-in, if any.
pub fn registered() -> Option<String> {
    query(VALUE)
}

fn query(name: PCWSTR) -> Option<String> {
    let key = open(KEY_QUERY_VALUE).ok()?;
    let mut kind = REG_VALUE_TYPE::default();
    let mut len = 0u32;
    unsafe {
        if RegQueryValueExW(key.0, name, None, Some(&mut kind), None, Some(&mut len))
            != ERROR_SUCCESS
            || kind != REG_SZ
        {
            return None;
        }
        let mut buf = vec![0u16; (len as usize).div_ceil(2)];
        if RegQueryValueExW(
            key.0,
            name,
            None,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        ) != ERROR_SUCCESS
        {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

/// Register `command` to run at sign-in, or remove the registration.
pub fn set(command: Option<&str>) -> anyhow::Result<()> {
    write(VALUE, command)
}

fn write(name: PCWSTR, command: Option<&str>) -> anyhow::Result<()> {
    let key = open(KEY_SET_VALUE)?;
    let rc = match command {
        Some(cmd) => {
            let wide = HSTRING::from(cmd);
            let bytes: &[u8] =
                unsafe { std::slice::from_raw_parts(wide.as_ptr().cast(), (wide.len() + 1) * 2) };
            unsafe { RegSetValueExW(key.0, name, None, REG_SZ, Some(bytes)) }
        }
        None => match unsafe { RegDeleteValueW(key.0, name) } {
            windows::Win32::Foundation::ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
            rc => rc,
        },
    };
    if rc != ERROR_SUCCESS {
        anyhow::bail!(
            "writing the Run key: {}",
            windows::core::Error::from(rc.to_hresult())
        );
    }
    Ok(())
}

/// The command line this process would register: its own executable, plus `--config` when
/// the config is not in the default place.
pub fn command_for(config: Option<&std::path::Path>) -> anyhow::Result<String> {
    let exe = std::env::current_exe()?;
    let mut cmd = format!("\"{}\"", exe.display());
    if let Some(c) = config {
        cmd.push_str(&format!(" --config \"{}\"", c.display()));
    }
    Ok(cmd)
}

/// Carry "Start with Windows" over from the old `modhub` entry: if it exists, remove it and
/// register `command` under the new name instead. Returns whether there was one.
pub fn migrate_legacy(command: &str) -> anyhow::Result<bool> {
    if query(LEGACY_VALUE).is_none() {
        return Ok(false);
    }
    set(Some(command))?;
    write(LEGACY_VALUE, None)?;
    Ok(true)
}
