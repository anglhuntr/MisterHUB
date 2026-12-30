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
/// The phones that may show the hub: a [`crate::on_screen::phones::Book`].
pub const PHONES: &str = "phones";

/// One writer at a time, so two saves can't lose each other's change.
static LOCK: Mutex<()> = Mutex::new(());

fn path() -> Option<PathBuf> {
    crate::dirs::local().map(|d| d.join("secrets.bin"))
}

/// Everything saved. An error is a file that's there but can't be read just now; one this account
/// can't decrypt (from another PC, say) counts as empty.
fn all() -> std::io::Result<BTreeMap<String, String>> {
    let Some(p) = path() else {
        return Ok(BTreeMap::new());
    };
    let read = match retrying(|| std::fs::read(&p)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        r => r?,
    };
    let open = unprotect(&read)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    Ok(open.unwrap_or_else(|| {
        // The next save would replace it. It may be good again: back on the PC it's from.
        let kept = p.with_extension("old");
        if !kept.exists() {
            let _ = crate::desktop::write_private(&kept, &read);
        }
        BTreeMap::new()
    }))
}

/// Try a few times: on Windows another program (a virus scanner, or MisterHUB's other window) may
/// have the file open for a moment.
fn retrying<T>(mut what: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    for _ in 0..5 {
        match what() {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            r => return r,
        }
    }
    what()
}

/// `text` for a file only this account may read, even in a folder others can: encrypted on
/// Windows, as the secrets are.
pub fn seal(text: &str) -> anyhow::Result<String> {
    Ok(protect(text.as_bytes())?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// What [`seal`] was given.
pub fn unseal(sealed: &str) -> Option<String> {
    let bytes = sealed.as_bytes();
    let bytes: Option<Vec<u8>> = bytes
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
        .collect();
    String::from_utf8(unprotect(&bytes?).ok()?).ok()
}

/// The secret saved under `name`, if any.
pub fn get(name: &str) -> Option<String> {
    read(name).ok()?
}

/// As [`get`], telling none saved from not being able to read them just now.
pub fn read(name: &str) -> anyhow::Result<Option<String>> {
    let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = all().context("reading the saved passwords")?;
    Ok(all.remove(name).filter(|s| !s.is_empty()))
}

/// Save `value` under `name`, or forget it (`None` or empty).
pub fn set(name: &str, value: Option<&str>) -> anyhow::Result<()> {
    let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // The Settings window and the tray program both save here.
    let _turn = crate::dirs::hold("secrets.lock");
    let mut map = all().context("reading the saved passwords")?;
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
    // Put in place whole, so nobody reads half of it.
    let part = p.with_extension("part");
    crate::desktop::write_private(&part, &protect(&serde_json::to_vec(&map)?)?)?;
    retrying(|| std::fs::rename(&part, &p))?;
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

    #[test]
    fn what_is_sealed_can_be_unsealed() {
        let sealed = seal("0123 ✓").unwrap();
        assert!(sealed.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(unseal(&sealed).as_deref(), Some("0123 ✓"));
        assert_eq!(unseal("not hex"), None);
    }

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
