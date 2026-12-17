//! What the keypad and dial say about themselves (firmware, keys, screen size), asked once
//! when MisterHUB takes each one over, logged, and kept in `%LOCALAPPDATA%\MisterHUB\
//! modules.json` for Settings, which never talks to the modules itself.

use std::path::PathBuf;
use std::sync::Mutex;

use misterhub_device::Module;
use misterhub_proto::Model;
use misterhub_proto::packet::fw_at_least;
use serde_json::{Map, Value as Json, json};

use crate::log;

/// The dial firmware that first draws pictures cleanly; 01.00.03.00 shows a garbled band.
const DIAL_FIRMWARE_OK: [u8; 4] = [1, 0, 4, 0];

static LOCK: Mutex<()> = Mutex::new(());

fn path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|d| PathBuf::from(d).join("MisterHUB").join("modules.json"))
}

/// What's known of each module, by serial.
pub fn read() -> Map<String, Json> {
    path()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// A word about a module's firmware worth showing, if any.
fn warning(model: Model, firmware: Option<&str>) -> Option<&'static str> {
    match (model, firmware) {
        (Model::DialEncoder, Some(fw)) if !fw_at_least(fw, DIAL_FIRMWARE_OK) => Some(
            "This firmware shows a garbled band across the dial's pictures. Cooler Master's MasterHUB app can update it to 01.00.04.00 or later.",
        ),
        _ => None,
    }
}

/// Ask `m` about itself. Only once MisterHUB has the module in host mode: see
/// [`Module::lcd_info`].
pub fn note(m: &Module) {
    let firmware = m.firmware_version().ok().filter(|f| !f.is_empty());
    let info = m.lcd_info().ok();
    let mut words = Vec::new();
    if let Some(fw) = &firmware {
        words.push(format!("firmware {fw}"));
    }
    if let Some(i) = info {
        if i.keys > 0 {
            words.push(format!(
                "{} x {} keys of {} x {} px",
                i.rows, i.cols, i.key.0, i.key.1
            ));
        }
        words.push(format!("screen {} x {}", i.screen.0, i.screen.1));
    }
    let serial = m.serial.as_deref().unwrap_or("-");
    if !words.is_empty() {
        log!("{} [{serial}]: {}", m.model.name(), words.join(", "));
    }
    let warn = warning(m.model, firmware.as_deref());
    if let Some(w) = warn {
        log!("{}: {w}", m.model.name());
    }
    let Some(p) = path() else { return };
    let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = read();
    all.insert(
        serial.to_owned(),
        json!({
            "firmware": firmware,
            "about": words.iter().skip(usize::from(firmware.is_some())).cloned().collect::<Vec<_>>().join(", "),
            "warning": warn,
        }),
    );
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_vec_pretty(&all) {
        let _ = std::fs::write(&p, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_dial_firmware_is_flagged() {
        assert!(warning(Model::DialEncoder, Some("01.00.03.00")).is_some());
        assert!(warning(Model::DialEncoder, Some("01.00.04.00")).is_none());
        assert!(warning(Model::DialEncoder, None).is_none());
        assert!(warning(Model::Keypad15, Some("01.00.03.00")).is_none());
    }
}
