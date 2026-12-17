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

/// The command line this process would register: its own executable started with
/// `--background` (so Settings doesn't open at every sign-in), plus `--config` when the config
/// is not in the default place.
pub fn command_for(config: Option<&std::path::Path>) -> anyhow::Result<String> {
    let exe = std::env::current_exe()?;
    let mut cmd = format!("\"{}\" --background", exe.display());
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

/// The program was misterhubd.exe before it was renamed MisterHUB.exe. If "Start with Windows"
/// points at the old name in this program's own folder, or at a program that is gone, point it
/// at `command` instead. Returns whether it did.
pub fn follow_rename(command: &str) -> anyhow::Result<bool> {
    let Some(old) = registered() else {
        return Ok(false);
    };
    let Some(old_exe) = exe_of(&old) else {
        return Ok(false);
    };
    let Some(new_exe) = exe_of(command) else {
        return Ok(false);
    };
    if old_exe.eq_ignore_ascii_case(&new_exe) {
        return Ok(false);
    }
    let old_path = std::path::Path::new(&old_exe);
    let renamed = old_path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("misterhubd.exe"))
        && old_path.parent() == std::path::Path::new(&new_exe).parent();
    if !renamed && old_path.exists() {
        return Ok(false);
    }
    set(Some(command))?;
    Ok(true)
}

/// Entries made before `--background` start MisterHUB as if by hand, which now opens Settings.
/// If the entry starts this program without it, register `command` instead. Returns whether it
/// did.
pub fn add_background(command: &str) -> anyhow::Result<bool> {
    let Some(old) = registered() else {
        return Ok(false);
    };
    let same = exe_of(&old)
        .zip(exe_of(command))
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(&b));
    if !same || old.contains("--background") {
        return Ok(false);
    }
    set(Some(command))?;
    Ok(true)
}

/// The program a command line starts: the quoted part at its start, or up to the first space.
fn exe_of(command: &str) -> Option<String> {
    let c = command.trim();
    let exe = match c.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => c.split(' ').next()?,
    };
    (!exe.is_empty()).then(|| exe.to_owned())
}

#[cfg(test)]
mod tests {
    use super::exe_of;

    #[test]
    fn the_program_is_read_from_a_command_line() {
        assert_eq!(
            exe_of(r#""C:\Program Files\MisterHUB\MisterHUB.exe" --config "C:\x.toml""#).as_deref(),
            Some(r"C:\Program Files\MisterHUB\MisterHUB.exe")
        );
        assert_eq!(
            exe_of(r"C:\m\misterhubd.exe --x").as_deref(),
            Some(r"C:\m\misterhubd.exe")
        );
        assert_eq!(exe_of("  "), None);
    }
}
