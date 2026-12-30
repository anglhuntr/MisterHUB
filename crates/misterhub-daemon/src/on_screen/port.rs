//! What the service draws on and reads from: a module of the hub, or the same module on a page
//! (on this computer's screen or a phone). The service doesn't tell them apart, so everything
//! it does on the hub works on the page too.

use std::ffi::CString;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use misterhub_device::{Error, Module, Report};
use misterhub_proto::Model;
use misterhub_proto::input::Event;

use super::sheet::{DIAL, Look, PAD, Shared};

pub struct Port {
    pub model: Model,
    pub serial: Option<String>,
    pub path: CString,
    to: To,
}

enum To {
    Hub(Module),
    Page(Arc<Shared>, Receiver<Event>),
}

impl From<Module> for Port {
    fn from(m: Module) -> Self {
        Port {
            model: m.model,
            serial: m.serial.clone(),
            path: m.path.clone(),
            to: To::Hub(m),
        }
    }
}

/// Each call goes to the module; on a page, where there are no lights and no module to set up,
/// it does nothing.
macro_rules! hub_only {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;)*) => {$(
        pub fn $name(&self, $($arg: $ty),*) -> Result<$ret, Error> {
            match &self.to {
                To::Hub(m) => m.$name($($arg),*),
                To::Page(..) => Ok(Default::default()),
            }
        }
    )*};
}

impl Port {
    /// The keypad (or, with `model` the dial, the dial with every other control) on a page.
    pub fn page(model: Model, shared: Arc<Shared>, events: Receiver<Event>) -> Self {
        Port {
            model,
            serial: Some("on screen".into()),
            path: CString::default(),
            to: To::Page(shared, events),
        }
    }

    pub fn is_page(&self) -> bool {
        matches!(self.to, To::Page(..))
    }

    /// The module itself, when there is one.
    pub fn module(&self) -> Option<&Module> {
        match &self.to {
            To::Hub(m) => Some(m),
            To::Page(..) => None,
        }
    }

    /// How many times larger than the hub's its pictures are: a page has the pixels to show
    /// them sharper.
    pub fn scale(&self) -> u32 {
        if self.is_page() { 2 } else { 1 }
    }

    hub_only! {
        set_host_mode(on: bool) -> ();
        set_backlight(level: u8) -> ();
        set_led_mode(index: u8, mode: u8) -> ();
        set_led_brightness(index: u8, level: u8) -> ();
        set_led_color(index: u8, rgb: [u8; 3]) -> ();
        led_brightness() -> Vec<u8>;
        stored_led_modes() -> Vec<u8>;
    }

    pub fn set_screen_color(&self, rgb: [u8; 3]) -> Result<(), Error> {
        match &self.to {
            To::Hub(m) => m.set_screen_color(rgb)?,
            To::Page(s, _) => self.screen(s, Look::Color(rgb)),
        }
        Ok(())
    }

    pub fn show_screen_jpeg(&self, jpeg: &[u8]) -> Result<(), Error> {
        match &self.to {
            To::Hub(m) => m.show_screen_jpeg(jpeg)?,
            To::Page(s, _) => self.screen(s, Look::Jpeg(jpeg.into())),
        }
        Ok(())
    }

    /// The whole screen: the dial's, or what's behind the keys (which it covers, as on the hub).
    fn screen(&self, shared: &Shared, look: Look) {
        if self.model == Model::DialEncoder {
            shared.draw(DIAL, look);
            return;
        }
        shared.draw(PAD, look);
        for key in 0..15 {
            shared.draw(key, Look::Clear);
        }
    }

    pub fn set_key_color(&self, key: u8, rgb: [u8; 3]) -> Result<(), Error> {
        match &self.to {
            To::Hub(m) => m.set_key_color(key, rgb)?,
            To::Page(s, _) => s.draw(key.into(), Look::Color(rgb)),
        }
        Ok(())
    }

    pub fn show_key_jpeg(&self, key: u8, jpeg: &[u8]) -> Result<(), Error> {
        match &self.to {
            To::Hub(m) => m.show_key_jpeg(key, jpeg)?,
            To::Page(s, _) => s.draw(key.into(), Look::Jpeg(jpeg.into())),
        }
        Ok(())
    }

    /// What was pressed or turned, waiting up to `timeout_ms` for it.
    pub fn read_events(&self, timeout_ms: i32) -> Result<Option<Report>, Error> {
        let events = match &self.to {
            To::Hub(m) => return m.read_events(timeout_ms),
            To::Page(_, events) => events,
        };
        let wait = Duration::from_millis(timeout_ms.max(0) as u64);
        let first = match events.recv_timeout(wait) {
            Ok(e) => e,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return Ok(None),
        };
        let all = std::iter::once(first).chain(events.try_iter()).collect();
        Ok(Some((Vec::new(), all)))
    }
}
