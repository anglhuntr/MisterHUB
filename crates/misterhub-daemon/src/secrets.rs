//! Passwords and tokens for other programs and services (OBS, Home Assistant,
//! Twitch, Discord), kept out of the config
//! file so a shared or backed-up config never carries them. They live in
//! `%LOCALAPPDATA%\MisterHUB\secrets.bin`, encrypted by Windows (DPAPI) so only this Windows
//! account on this PC can read them. On macOS and Linux the file is readable by this account
//! only, but not encrypted.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context, anyhow};
#[cfg(windows)]
use windows::Win32::Foundation::{HLOCAL, LocalFree};
#[cfg(windows)]
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
#[cfg(windows)]
use windows::core::PCWSTR;

/// The OBS WebSocket server's password.
pub const OBS: &str = "obs";
/// A Home Assistant long-lived access token.
pub const HOME_ASSISTANT: &str = "home_assistant";
/// Who is signed in to Twitch and to Discord: an [`crate::oauth::Login`] each.
pub const TWITCH: &str = "twitch";
pub const DISCORD: &str = "discord";

/// One writer at a time, so two saves can't lose each other's change.
static LOCK: Mutex<()> = Mutex::new(());

fn path() -> Option<PathBuf> {
    crate::dirs::local().map(|d| d.join("secrets.bin"))
}

fn all() -> BTreeMap<String, String> {
    path()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| unprotect(&b).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// The secret saved under `name`, if any.
pub fn get(name: &str) -> Option<String> {
    let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    all().remove(name).filter(|s| !s.is_empty())
}

/// Save `value` under `name`, or forget it (`None` or empty).
pub fn set(name: &str, value: Option<&str>) -> anyhow::Result<()> {
    let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // The Settings window and the tray program both save here.
    let _turn = crate::dirs::hold("secrets.lock");
    let mut map = all();
    match value.filter(|v| !v.is_empty()) {
        Some(v) => map.insert(name.to_owned(), v.to_owned()),
        None => map.remove(name),
    };
    let p = path().context("%LOCALAPPDATA% is not set")?;
    if map.is_empty() {
        let _ = std::fs::remove_file(&p);
        return Ok(());
    }
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    crate::desktop::write_private(&p, &protect(&serde_json::to_vec(&map)?)?)?;
    Ok(())
}

#[cfg(windows)]
fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    }
}

/// Copy out what DPAPI handed back, and free it.
#[cfg(windows)]
fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    unsafe {
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData.cast())));
        v
    }
}

#[cfg(windows)]
fn protect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
    let input = blob(data);
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(
            &input,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    }
    .map_err(|e| anyhow!("encrypting: {e}"))?;
    Ok(take(out))
}

#[cfg(windows)]
fn unprotect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
    let input = blob(data);
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    }
    .map_err(|e| anyhow!("decrypting: {e}"))?;
    Ok(take(out))
}

/// Not encrypted on macOS and Linux: see the top of this file.
#[cfg(unix)]
fn protect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
    Ok(data.to_vec())
}

#[cfg(unix)]
fn unprotect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
    Ok(data.to_vec())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_encrypts_and_decrypts() {
        let secret = b"hunter2 \xe2\x9c\x93";
        let sealed = protect(secret).unwrap();
        assert!(!sealed.windows(7).any(|w| w == b"hunter2"));
        assert_eq!(unprotect(&sealed).unwrap(), secret);
        assert!(unprotect(b"not sealed").is_err());
    }
}
