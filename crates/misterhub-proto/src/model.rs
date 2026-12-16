//! USB identities of the hub and its snap-on modules.

/// Vendor ID used by every module.
pub const VID_MODULE: u16 = 0x2516;
/// The base's internal USB hub (Prolific).
pub const VID_HUB: u16 = 0x067B;
pub const PID_HUB: u16 = 0x2586;

/// A module type. Each one enumerates as its own USB HID device behind the base's hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Model {
    /// Base MCU: LED ring + orientation sensor (`m0x64`).
    Base,
    /// 15 keys under one 480x272 LCD (`m4315`).
    Keypad15,
    /// Rotary encoder + push + 240x240 round LCD (`m131`).
    DialEncoder,
    /// Three push-knobs with RGB (`m003`).
    Knob3,
    /// Two scroll wheels (`m002`).
    Roller,
    /// Five sliders with RGB (`m005s`).
    Slider5,
}

/// Which vendor SDK family a model belongs to (they share wire formats).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// Small MCU modules: base, knobs, roller, sliders.
    M0,
    /// Nuvoton N9H20 LCD keypad.
    M4315,
    /// Round-LCD dial.
    M131E,
}

impl Model {
    pub const ALL: [Model; 6] = [
        Model::Base,
        Model::Keypad15,
        Model::DialEncoder,
        Model::Knob3,
        Model::Roller,
        Model::Slider5,
    ];

    /// Product IDs. The vendor app tries the first one, then the second;
    /// both appear to be normal runtime IDs (likely hardware revisions).
    pub const fn pids(self) -> [u16; 2] {
        match self {
            Model::Base => [0x01F6, 0x9999],
            Model::Keypad15 => [0x01FE, 0x9997],
            Model::DialEncoder => [0x0206, 0x9994],
            Model::Knob3 => [0x0202, 0x9996],
            Model::Roller => [0x0204, 0x9995],
            Model::Slider5 => [0x0200, 0x9991],
        }
    }

    pub const fn family(self) -> Family {
        match self {
            Model::Keypad15 => Family::M4315,
            Model::DialEncoder => Family::M131E,
            _ => Family::M0,
        }
    }

    /// Device-type selector used by M0-family LED commands, and number of LED zones.
    pub const fn m0_led_target(self) -> Option<(u8, u8)> {
        match self {
            Model::Base => Some((0, 1)),
            Model::Slider5 => Some((1, 5)),
            Model::Knob3 => Some((2, 3)),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Model::Base => "Base",
            Model::Keypad15 => "15-key LCD pad",
            Model::DialEncoder => "Dial encoder",
            Model::Knob3 => "3-knob module",
            Model::Roller => "Scroll wheel",
            Model::Slider5 => "5-slider module",
        }
    }
}

/// Identify a module from its USB IDs.
pub fn lookup(vid: u16, pid: u16) -> Option<Model> {
    if vid != VID_MODULE {
        return None;
    }
    Model::ALL.into_iter().find(|m| m.pids().contains(&pid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_both_pids() {
        assert_eq!(lookup(0x2516, 0x9997), Some(Model::Keypad15));
        assert_eq!(lookup(0x2516, 0x01FE), Some(Model::Keypad15));
        assert_eq!(lookup(0x2516, 0x1234), None);
        assert_eq!(lookup(0x1234, 0x9997), None);
    }
}
