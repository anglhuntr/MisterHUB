//! Wire-format encoders and decoders. See `docs/protocol.md`.
//!
//! Deliberately NOT implemented: firmware update, serial-number writes, factory/test
//! commands and animation uploads. Those can brick or permanently alter a module.

use crate::model::Family;

/// Input reports (device -> host).
pub const REPORT_IN: u8 = 0x01;
/// Bulk/command output reports (host -> device).
pub const REPORT_OUT: u8 = 0x02;
/// Small "set" commands on LCD modules go out as SET_FEATURE with this report ID.
pub const REPORT_FEATURE_SET: u8 = 0x03;
/// Every feature report, in either direction, is 32 bytes including the report ID.
pub const FEATURE_LEN: usize = 32;

/// Image packets carry an 8-byte header before the data.
pub const IMAGE_HEADER: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PacketError {
    #[error("image must be a baseline JFIF JPEG (FF D8 FF E0 ...)")]
    NotJfif,
    #[error("image is empty")]
    Empty,
    #[error("output report length {0} is too small")]
    ReportTooSmall(usize),
    #[error("value {0} out of range")]
    Range(u32),
}

/// Zero-filled output report of `len` bytes with report ID and opcode set.
/// (The vendor SDK reuses a dirty buffer; we always send zeros in unused bytes.)
fn out_report(len: usize, opcode: u8) -> Vec<u8> {
    let mut v = vec![0u8; len];
    v[0] = REPORT_OUT;
    v[1] = opcode;
    v
}

fn feature_set(opcode: u8, args: &[u8]) -> [u8; FEATURE_LEN] {
    let mut v = [0u8; FEATURE_LEN];
    v[0] = REPORT_FEATURE_SET;
    v[1] = opcode;
    v[2..2 + args.len()].copy_from_slice(args);
    v
}

// ---------------------------------------------------------------- M0 family (base, knobs, roller, sliders)

pub mod m0 {
    use super::*;

    /// Input stream tags (raw byte 1 of an input report).
    pub const TAG_MODULE: u8 = 0x2A;
    pub const TAG_BASE: u8 = 0x2B;

    /// GET_FEATURE report IDs.
    pub const GET_SERIAL: u8 = 0x30;
    pub const GET_DEVICE_INFO: u8 = 0x31;
    pub const GET_LED_BRIGHTNESS: u8 = 0x32;
    pub const GET_SLIDERS: u8 = 0x33;
    pub const GET_LED_MODE: u8 = 0x34;
    pub const GET_DIRECTION: u8 = 0x35;
    /// Firmware info (type 1, the one the vendor app shows).
    pub const GET_FW_INFO: u8 = 0x2E;

    /// `ledIndex` value that addresses every LED of a slider/knob module.
    pub const ALL_LEDS: u8 = 0xFF;

    /// LED effect mode, 0..=9: off, static, breathing, strobe, spring, cycling, random, wave,
    /// water, rainbow (the vendor UI's list; spring is hidden there). `persist` is sent as 0
    /// by the vendor app.
    pub fn led_mode(
        out_len: usize,
        target: u8,
        index: u8,
        mode: u8,
        persist: bool,
    ) -> Result<Vec<u8>, PacketError> {
        if mode > 9 {
            return Err(PacketError::Range(mode.into()));
        }
        let mut v = out_report(out_len, 0x2C);
        v[2..6].copy_from_slice(&[target, index, mode, persist as u8]);
        Ok(v)
    }

    pub fn led_color(
        out_len: usize,
        target: u8,
        index: u8,
        rgb: [u8; 3],
        persist: bool,
    ) -> Vec<u8> {
        let mut v = out_report(out_len, 0x2D);
        v[2..8].copy_from_slice(&[target, index, rgb[0], rgb[1], rgb[2], persist as u8]);
        v
    }

    pub fn led_brightness(out_len: usize, target: u8, index: u8, level: u8) -> Vec<u8> {
        let mut v = out_report(out_len, 0x2E);
        v[2..5].copy_from_slice(&[target, index, level]);
        v
    }

    /// Global effect speed 0..=100 (no target/index).
    pub fn led_speed(out_len: usize, speed: u8) -> Result<Vec<u8>, PacketError> {
        if speed > 100 {
            return Err(PacketError::Range(speed.into()));
        }
        let mut v = out_report(out_len, 0x30);
        v[2] = speed;
        Ok(v)
    }
}

// ---------------------------------------------------------------- LCD modules (keypad, dial)

/// Opcode/report-ID table for one LCD family.
#[derive(Debug, Clone, Copy)]
pub struct LcdOps {
    pub tag_input: u8,
    pub set_backlight: u8,
    pub set_screen_color: u8,
    pub set_host_mode: u8,
    pub set_key_color: Option<u8>,
    pub img_screen: u8,
    pub img_key: Option<u8>,
    pub get_fw_info: u8,
    pub get_serial: u8,
    pub get_device_info: u8,
    pub get_backlight: u8,
}

pub const M4315: LcdOps = LcdOps {
    tag_input: 0x34,
    set_backlight: 0x34,
    set_screen_color: 0x36,
    set_host_mode: 0x3A,
    set_key_color: Some(0x37),
    img_screen: 0x35,
    img_key: Some(0x36),
    get_fw_info: 0x38,
    get_serial: 0x3A,
    get_device_info: 0x3B,
    get_backlight: 0x3C,
};

pub const M131E: LcdOps = LcdOps {
    tag_input: 0x44,
    set_backlight: 0x44,
    set_screen_color: 0x46,
    set_host_mode: 0x49,
    set_key_color: None,
    img_screen: 0x45,
    img_key: None,
    get_fw_info: 0x48,
    get_serial: 0x4A,
    get_device_info: 0x4B,
    get_backlight: 0x4C,
};

pub fn lcd_ops(family: Family) -> Option<&'static LcdOps> {
    match family {
        Family::M4315 => Some(&M4315),
        Family::M131E => Some(&M131E),
        Family::M0 => None,
    }
}

impl LcdOps {
    /// Backlight 0..=100 (SET_FEATURE).
    pub fn backlight(&self, level: u8) -> Result<[u8; FEATURE_LEN], PacketError> {
        if level > 100 {
            return Err(PacketError::Range(level.into()));
        }
        Ok(feature_set(self.set_backlight, &[level]))
    }

    /// `true` = host-controlled, `false` = the module shows its stored standalone content
    /// (the vendor app sends `false` when it quits). Confirmed by USB capture.
    pub fn host_mode(&self, on: bool) -> [u8; FEATURE_LEN] {
        feature_set(self.set_host_mode, &[on as u8])
    }

    pub fn screen_color(&self, rgb: [u8; 3]) -> [u8; FEATURE_LEN] {
        feature_set(self.set_screen_color, &rgb)
    }

    pub fn key_color(&self, key: u8, rgb: [u8; 3]) -> Option<[u8; FEATURE_LEN]> {
        Some(feature_set(
            self.set_key_color?,
            &[key, rgb[0], rgb[1], rgb[2]],
        ))
    }
}

/// Split a JPEG into output reports.
///
/// Layout: `[02, opcode, seq u16le, len u16le, slot, last, data...]`, data up to
/// `out_len - 8` bytes per packet, no header packet, checksum or acknowledgement.
/// `slot` is the key index for per-key images and 0 for full-screen images.
pub fn image_packets(
    out_len: usize,
    opcode: u8,
    slot: u8,
    jpeg: &[u8],
) -> Result<Vec<Vec<u8>>, PacketError> {
    if jpeg.is_empty() {
        return Err(PacketError::Empty);
    }
    if !is_jfif(jpeg) {
        return Err(PacketError::NotJfif);
    }
    if out_len <= IMAGE_HEADER {
        return Err(PacketError::ReportTooSmall(out_len));
    }
    let chunk = out_len - IMAGE_HEADER;
    let count = jpeg.len().div_ceil(chunk);
    Ok(jpeg
        .chunks(chunk)
        .enumerate()
        .map(|(seq, piece)| {
            let mut v = out_report(out_len, opcode);
            v[2..4].copy_from_slice(&(seq as u16).to_le_bytes());
            v[4..6].copy_from_slice(&(piece.len() as u16).to_le_bytes());
            v[6] = slot;
            v[7] = (seq + 1 == count) as u8;
            v[IMAGE_HEADER..IMAGE_HEADER + piece.len()].copy_from_slice(piece);
            v
        })
        .collect())
}

/// The firmware path the vendor uses accepts JFIF (APP0) JPEGs only, not Exif (APP1).
pub fn is_jfif(b: &[u8]) -> bool {
    b.len() > 4 && b[0] == 0xFF && b[1] == 0xD8 && b[2] == 0xFF && b[3] == 0xE0
}

// ---------------------------------------------------------------- input

/// Parse a raw input report `[01, tag, len u16le, payload...]` into `(tag, payload)`.
/// The payload is the "event buffer" consumed by [`crate::input::decode`].
pub fn parse_input(raw: &[u8]) -> Option<(u8, &[u8])> {
    if raw.len() < 4 || raw[0] != REPORT_IN {
        return None;
    }
    let len = u16::from_le_bytes([raw[2], raw[3]]) as usize;
    let end = (4 + len).min(raw.len());
    Some((raw[1], &raw[4..end]))
}

/// Firmware version string from a firmware-info feature reply (bytes 6..17).
pub fn fw_version(reply: &[u8]) -> Option<String> {
    let s = reply.get(6..17)?;
    let s: String = s
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as char)
        .collect();
    Some(s.trim().to_owned())
}

/// What an LCD module says about itself: its keys and screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LcdInfo {
    pub rows: u8,
    pub cols: u8,
    pub keys: u8,
    pub screen: (u16, u16),
    pub key: (u8, u8),
}

/// Read a device-info feature reply: `[id, 0, len, rows, cols, keys, width u16le, height
/// u16le, ?, key width, key height]`. HubDeck's PROTOCOL.md gives the bytes from `len` on;
/// the real keypad and dial put a zero byte before it.
pub fn lcd_info(reply: &[u8]) -> Option<LcdInfo> {
    let b = reply.get(..13)?;
    Some(LcdInfo {
        rows: b[3],
        cols: b[4],
        keys: b[5],
        screen: (
            u16::from_le_bytes([b[6], b[7]]),
            u16::from_le_bytes([b[8], b[9]]),
        ),
        key: (b[11], b[12]),
    })
}
/// Whether firmware `version` ("01.00.04.00") is at least `min`. False when it won't read.
pub fn fw_at_least(version: &str, min: [u8; 4]) -> bool {
    let parts: Vec<u8> = version
        .split('.')
        .filter_map(|p| p.trim().parse().ok())
        .collect();
    parts.len() == 4 && parts.as_slice() >= min.as_slice()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_info_reads() {
        // As the keypad and dial sent them (firmware 02.00.01.00 and 01.00.04.00).
        let keypad = [
            0x3B, 0, 0x14, 0x03, 0x05, 0x0f, 0xe0, 0x01, 0x10, 0x01, 0x01, 0x48, 0x48,
        ];
        assert_eq!(
            lcd_info(&keypad),
            Some(LcdInfo {
                rows: 3,
                cols: 5,
                keys: 15,
                screen: (480, 272),
                key: (72, 72)
            })
        );
        let dial = [0x4B, 0, 0x14, 0, 0, 0, 0xf0, 0, 0xf0, 0, 0x01, 0xf0, 0xf0];
        assert_eq!(lcd_info(&dial).unwrap().screen, (240, 240));
        assert_eq!(lcd_info(&dial[..5]), None);
        assert!(fw_at_least("01.00.04.00", [1, 0, 4, 0]));
        assert!(fw_at_least("02.00.01.00", [1, 0, 4, 0]));
        assert!(!fw_at_least("01.00.03.00", [1, 0, 4, 0]));
        assert!(!fw_at_least("garbled", [1, 0, 4, 0]));
    }

    fn fake_jpeg(n: usize) -> Vec<u8> {
        let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0];
        v.extend((0..n - 4).map(|i| i as u8));
        v
    }

    #[test]
    fn image_chunking() {
        let jpeg = fake_jpeg(130);
        let p = image_packets(64, 0x36, 7, &jpeg).unwrap();
        assert_eq!(p.len(), 3); // 56 + 56 + 18
        assert!(p.iter().all(|x| x.len() == 64));
        assert_eq!(&p[0][..8], &[2, 0x36, 0, 0, 56, 0, 7, 0]);
        assert_eq!(&p[2][..8], &[2, 0x36, 2, 0, 18, 0, 7, 1]);
        assert_eq!(&p[0][8..12], &[0xFF, 0xD8, 0xFF, 0xE0]);
        assert!(p[2][8 + 18..].iter().all(|&b| b == 0));
        let joined: Vec<u8> = p
            .iter()
            .flat_map(|x| x[8..8 + x[4] as usize].to_vec())
            .collect();
        assert_eq!(joined, jpeg);
    }

    #[test]
    fn exact_multiple_sets_last_on_final() {
        let p = image_packets(64, 0x45, 0, &fake_jpeg(112)).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!((p[0][7], p[1][7]), (0, 1));
    }

    #[test]
    fn rejects_exif() {
        let mut j = fake_jpeg(10);
        j[3] = 0xE1;
        assert_eq!(image_packets(64, 0x45, 0, &j), Err(PacketError::NotJfif));
    }

    #[test]
    fn feature_and_m0() {
        assert_eq!(&M4315.backlight(80).unwrap()[..3], &[3, 0x34, 80]);
        assert_eq!(&M131E.host_mode(true)[..3], &[3, 0x49, 1]);
        assert_eq!(
            &M4315.key_color(4, [1, 2, 3]).unwrap()[..6],
            &[3, 0x37, 4, 1, 2, 3]
        );
        assert!(M131E.key_color(0, [0; 3]).is_none());
        assert_eq!(
            &m0::led_color(64, 2, 1, [9, 8, 7], false)[..8],
            &[2, 0x2D, 2, 1, 9, 8, 7, 0]
        );
        assert!(m0::led_mode(64, 0, 0, 10, false).is_err());
    }

    #[test]
    fn input_parse() {
        let raw = [1, 0x34, 3, 0, 9, 8, 7, 0xAA];
        assert_eq!(parse_input(&raw), Some((0x34, &[9u8, 8, 7][..])));
        assert_eq!(parse_input(&[2, 0, 0, 0]), None);
    }
}
