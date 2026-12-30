//! Device discovery and I/O over HID.

pub mod imaging;
pub mod placement;

pub use hidapi::HidApi;

use std::collections::BTreeMap;

use hidapi::HidDevice;
use misterhub_proto::descriptor::{self, ReportSizes};
use misterhub_proto::input::{self, Event};
use misterhub_proto::model::VID_MODULE;
use misterhub_proto::packet::{self, FEATURE_LEN, LcdOps, REPORT_IN, REPORT_OUT};
use misterhub_proto::{Family, Model, lookup};

pub use hidapi;

/// Output-report length assumed when the report descriptor can't be read.
pub const FALLBACK_REPORT_LEN: usize = 64;
/// The longest output report believed from a descriptor; real modules use far less.
pub const MAX_REPORT_LEN: usize = 4096;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("HID error: {0}")]
    Hid(#[from] hidapi::HidError),
    #[error(transparent)]
    Packet(#[from] packet::PacketError),
    #[error("{0} does not support this operation")]
    Unsupported(&'static str),
    #[error("short write: {wrote} of {want} bytes")]
    ShortWrite { wrote: usize, want: usize },
    #[error("unexpected feature reply")]
    BadReply,
    #[error("{0}: nothing is read from it until host mode is on (it would lock up)")]
    NotInHostMode(&'static str),
}

/// One HID interface belonging to a recognised module.
#[derive(Debug, Clone)]
pub struct Found {
    pub model: Model,
    pub vid: u16,
    pub pid: u16,
    pub serial: Option<String>,
    pub product: Option<String>,
    pub interface: i32,
    pub usage_page: u16,
    pub usage: u16,
    pub path: std::ffi::CString,
}

impl Found {
    /// Whether its serial number reads as one (letters and digits, such as
    /// `MHKD15AA000000000123`). Windows reports none while a module is still being set up, and
    /// now and then a module answers with its product name, or a garble of both, instead.
    pub fn has_serial(&self) -> bool {
        self.serial.as_deref().is_some_and(|s| {
            s.len() >= 4
                && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                && Some(s) != self.product.as_deref()
        })
    }
}

/// List every HID interface of every recognised module currently attached.
pub fn enumerate(api: &HidApi) -> Vec<Found> {
    let mut out: Vec<Found> = api
        .device_list()
        .filter_map(|d| {
            let model = lookup(d.vendor_id(), d.product_id())?;
            Some(Found {
                model,
                vid: d.vendor_id(),
                pid: d.product_id(),
                serial: d.serial_number().map(str::to_owned),
                product: d.product_string().map(str::to_owned),
                interface: d.interface_number(),
                usage_page: d.usage_page(),
                usage: d.usage(),
                path: d.path().to_owned(),
            })
        })
        .collect();
    out.sort_by(|a, b| {
        (a.model.name(), &a.serial, a.interface).cmp(&(b.model.name(), &b.serial, b.interface))
    });
    out
}

pub fn api() -> Result<HidApi, Error> {
    Ok(HidApi::new()?)
}

/// Re-read the system's HID device list (to notice modules plugged in since `api()`), then
/// [`enumerate`] it.
pub fn rescan(api: &mut HidApi) -> Result<Vec<Found>, Error> {
    // Only the modules' maker: other devices needn't answer what they are every second.
    api.reset_devices()?;
    api.add_devices(VID_MODULE, 0)?;
    Ok(enumerate(api))
}

/// One input report: the raw bytes and the events decoded from it.
pub type Report = (Vec<u8>, Vec<Event>);

/// An opened module.
pub struct Module {
    pub model: Model,
    pub serial: Option<String>,
    /// The HID interface it was opened through.
    pub path: std::ffi::CString,
    dev: HidDevice,
    /// Report ID -> sizes, from the device's report descriptor (empty if unreadable).
    pub reports: BTreeMap<u8, ReportSizes>,
    /// Whether host mode was turned on through this handle (screen modules only).
    host: std::sync::atomic::AtomicBool,
}

impl Module {
    pub fn open(api: &HidApi, found: &Found) -> Result<Self, Error> {
        let dev = api.open_path(&found.path)?;
        let mut buf = vec![0u8; 4096];
        let reports = match dev.get_report_descriptor(&mut buf) {
            Ok(n) => descriptor::parse(&buf[..n]),
            Err(_) => BTreeMap::new(),
        };
        Ok(Self {
            model: found.model,
            serial: found.serial.clone(),
            path: found.path.clone(),
            dev,
            reports,
            host: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Output report length used for commands and image chunks. A length the device claims
    /// past [`MAX_REPORT_LEN`] is not believed.
    pub fn out_len(&self) -> usize {
        match self.reports.get(&REPORT_OUT).map(|r| r.output) {
            Some(n) if n > packet::IMAGE_HEADER && n <= MAX_REPORT_LEN => n,
            _ => FALLBACK_REPORT_LEN,
        }
    }

    fn input_len(&self) -> usize {
        match self.reports.get(&REPORT_IN).map(|r| r.input) {
            Some(n) if n >= 4 => n,
            _ => FALLBACK_REPORT_LEN,
        }
    }

    fn lcd(&self) -> Result<&'static LcdOps, Error> {
        packet::lcd_ops(self.model.family()).ok_or(Error::Unsupported(self.model.name()))
    }

    fn write(&self, report: &[u8]) -> Result<(), Error> {
        let n = self.dev.write(report)?;
        if n != report.len() {
            return Err(Error::ShortWrite {
                wrote: n,
                want: report.len(),
            });
        }
        Ok(())
    }

    /// GET_FEATURE `id` (32 bytes). Returns the full reply including the ID byte.
    pub fn get_feature(&self, id: u8) -> Result<Vec<u8>, Error> {
        // The keypad and dial lock up when read from in their own (hardware) mode: see
        // [`Self::lcd_info`]. Refused here, so no caller can do it by mistake.
        if self.model.family() != Family::M0
            && !self.host.load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err(Error::NotInHostMode(self.model.name()));
        }
        let mut buf = vec![0u8; FEATURE_LEN];
        buf[0] = id;
        let n = self.dev.get_feature_report(&mut buf)?;
        buf.truncate(n);
        Ok(buf)
    }

    /// The keypad's or dial's keys and screen size (read-only query).
    ///
    /// Like every feature read from these two, only in host mode: HubDeck found that reading
    /// any feature report from them in their own (hardware) mode locks them up until they are
    /// unplugged, with garbled USB strings (serials) from then on.
    pub fn lcd_info(&self) -> Result<packet::LcdInfo, Error> {
        packet::lcd_info(&self.get_feature(self.lcd()?.get_device_info)?).ok_or(Error::BadReply)
    }

    /// Firmware version string (read-only query). For the keypad and dial, only in host mode:
    /// see [`Self::lcd_info`].
    pub fn firmware_version(&self) -> Result<String, Error> {
        let id = match self.model.family() {
            Family::M0 => packet::m0::GET_FW_INFO,
            _ => self.lcd()?.get_fw_info,
        };
        packet::fw_version(&self.get_feature(id)?).ok_or(Error::BadReply)
    }

    // ---- LCD modules

    /// Switch an LCD module to host control, or hand it back to its stored standalone content.
    ///
    /// openmasterhub warns never to send "off" (hardware mode). The lock-up behind that is most
    /// likely the one HubDeck pinned down: a feature *read* while in hardware mode. MisterHUB
    /// sends "off" only as the vendor app does (before "on" at connect, and when it stops; many
    /// restarts on real hardware without trouble), and reads nothing from a module until it is
    /// on.
    ///
    /// Turning it on sends "off" first and then "on": the vendor app does exactly that for the
    /// keypad when it connects (seen in a USB capture). A lone "on" right after power-up was
    /// ignored on real hardware, while off-then-on worked.
    pub fn set_host_mode(&self, on: bool) -> Result<(), Error> {
        let lcd = self.lcd()?;
        if on {
            self.dev.send_feature_report(&lcd.host_mode(false))?;
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        self.dev.send_feature_report(&lcd.host_mode(on))?;
        self.host.store(on, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    pub fn set_backlight(&self, level: u8) -> Result<(), Error> {
        self.dev
            .send_feature_report(&self.lcd()?.backlight(level)?)?;
        Ok(())
    }

    pub fn set_screen_color(&self, rgb: [u8; 3]) -> Result<(), Error> {
        self.dev
            .send_feature_report(&self.lcd()?.screen_color(rgb))?;
        Ok(())
    }

    pub fn set_key_color(&self, key: u8, rgb: [u8; 3]) -> Result<(), Error> {
        let r = self
            .lcd()?
            .key_color(key, rgb)
            .ok_or(Error::Unsupported(self.model.name()))?;
        self.dev.send_feature_report(&r)?;
        Ok(())
    }

    /// Full-screen JPEG (480x272 keypad, 240x240 dial). Must be JFIF.
    pub fn show_screen_jpeg(&self, jpeg: &[u8]) -> Result<(), Error> {
        let op = self.lcd()?.img_screen;
        for p in packet::image_packets(self.out_len(), op, 0, jpeg)? {
            self.write(&p)?;
        }
        Ok(())
    }

    /// Per-key JPEG (72x72 on the 15-key pad). Must be JFIF.
    pub fn show_key_jpeg(&self, key: u8, jpeg: &[u8]) -> Result<(), Error> {
        let op = self
            .lcd()?
            .img_key
            .ok_or(Error::Unsupported(self.model.name()))?;
        for p in packet::image_packets(self.out_len(), op, key, jpeg)? {
            self.write(&p)?;
        }
        Ok(())
    }

    // ---- M0 family LEDs

    fn m0_target(&self) -> Result<u8, Error> {
        self.model
            .m0_led_target()
            .map(|(t, _)| t)
            .ok_or(Error::Unsupported(self.model.name()))
    }

    /// `index` = LED zone, or [`packet::m0::ALL_LEDS`] (knobs/sliders only).
    pub fn set_led_color(&self, index: u8, rgb: [u8; 3]) -> Result<(), Error> {
        self.write(&packet::m0::led_color(
            self.out_len(),
            self.m0_target()?,
            index,
            rgb,
            false,
        ))
    }

    pub fn set_led_brightness(&self, index: u8, level: u8) -> Result<(), Error> {
        self.write(&packet::m0::led_brightness(
            self.out_len(),
            self.m0_target()?,
            index,
            level,
        ))
    }

    /// Current brightness of each LED zone (follows `set_led_brightness`).
    pub fn led_brightness(&self) -> Result<Vec<u8>, Error> {
        self.m0_list(packet::m0::GET_LED_BRIGHTNESS)
    }

    /// The effect each LED zone powers up in. This does not follow `set_led_mode` (which
    /// lasts until the module is unplugged), so it is what to go back to.
    pub fn stored_led_modes(&self) -> Result<Vec<u8>, Error> {
        self.m0_list(packet::m0::GET_LED_MODE)
    }

    /// An M0 list reply: `[id, n, v0 .. v(n-1)]`.
    fn m0_list(&self, id: u8) -> Result<Vec<u8>, Error> {
        self.m0_target()?;
        let b = self.get_feature(id)?;
        let n = *b.get(1).ok_or(Error::BadReply)? as usize;
        b.get(2..2 + n).map(<[u8]>::to_vec).ok_or(Error::BadReply)
    }

    /// Whether the base is lying flat (`true`) or standing up (`false`), from its tilt switch.
    /// The reply is `35 00 vv` with `vv` 1 for flat; the base sends the same as an input event
    /// when it moves. On the base tested it was 1 in every position, flat or standing on any
    /// edge, so don't rely on it.
    pub fn base_is_flat(&self) -> Result<bool, Error> {
        if self.model != Model::Base {
            return Err(Error::Unsupported(self.model.name()));
        }
        let b = self.get_feature(packet::m0::GET_DIRECTION)?;
        Ok(*b.get(2).ok_or(Error::BadReply)? == 1)
    }

    pub fn set_led_mode(&self, index: u8, mode: u8) -> Result<(), Error> {
        self.write(&packet::m0::led_mode(
            self.out_len(),
            self.m0_target()?,
            index,
            mode,
            false,
        )?)
    }

    // ---- input

    /// Wait up to `timeout_ms` for one input report. Returns the raw report and its
    /// decoded events (empty if the report isn't an event stream we understand).
    pub fn read_events(&self, timeout_ms: i32) -> Result<Option<Report>, Error> {
        let mut buf = vec![0u8; self.input_len()];
        let n = self.dev.read_timeout(&mut buf, timeout_ms)?;
        if n == 0 {
            return Ok(None);
        }
        buf.truncate(n);
        let events = match packet::parse_input(&buf) {
            Some((tag, payload)) if self.is_event_tag(tag) => input::decode(self.model, payload),
            _ => Vec::new(),
        };
        Ok(Some((buf, events)))
    }

    fn is_event_tag(&self, tag: u8) -> bool {
        match self.model.family() {
            Family::M0 => tag == packet::m0::TAG_MODULE || tag == packet::m0::TAG_BASE,
            f => packet::lcd_ops(f).is_some_and(|o| o.tag_input == tag),
        }
    }
}

#[cfg(test)]
mod serial_tests {
    use super::*;

    fn found(serial: Option<&str>) -> Found {
        Found {
            model: Model::Keypad15,
            vid: 0x2516,
            pid: 0x01FE,
            serial: serial.map(str::to_owned),
            product: Some("15xKey w/ IPS, 4x3".into()),
            interface: 0,
            usage_page: 0x0C,
            usage: 1,
            path: std::ffi::CString::new("p").unwrap(),
        }
    }

    #[test]
    fn misread_serials_are_not_serials() {
        assert!(found(Some("MHKD15AA000000000123")).has_serial());
        assert!(!found(None).has_serial());
        assert!(!found(Some("")).has_serial());
        assert!(!found(Some("15xKey w/ IPS, 4x3")).has_serial());
        // Seen once after a clash over the module: product name and serial run together.
        assert!(!found(Some("Key w/ IPS, 4x3\u{32a}MHKD")).has_serial());
    }
}
