//! Decoding of module input events.
//!
//! Decoders take the *event buffer*: the input report as the vendor SDK hands it to its
//! caller. Whether that equals the raw HID report (or is offset by a report-ID byte) is
//! being confirmed; `misterhub-device` is responsible for producing this buffer.

use crate::Model;

/// Turn direction. Confirmed on hardware for the dial and the knobs: `Right` = clockwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    /// Anticlockwise.
    Left,
    /// Clockwise.
    Right,
}

/// Physical position of each 3-knob index, as seen from the front: index 0 is the left knob,
/// 2 the middle one, 1 the right one (all three confirmed on hardware).
pub const KNOB_POSITIONS: [&str; 3] = ["left", "right", "middle"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Keypad: per-key state, `true` = held. Index 0..15.
    Keys([bool; 15]),
    DialPress,
    DialRelease,
    DialTurn(Dir),
    /// Knob `index` (0..3, see [`KNOB_POSITIONS`]) pushed.
    KnobPress {
        index: u8,
    },
    /// Knob `index` not pushed. A button report carries all three knobs, so this comes for
    /// knobs that were never down as well; callers track which ones were.
    KnobRelease {
        index: u8,
    },
    KnobTurn {
        index: u8,
        dir: Dir,
    },
    /// Scroll wheel `index` (0 = right, 1 = left); `down` = toward the user.
    Wheel {
        index: u8,
        down: bool,
    },
    /// Five slider positions, 0..=100.
    Sliders([u8; 5]),
    /// Base orientation.
    Orientation {
        horizontal: bool,
    },
}

/// Decode one event buffer. Returns zero or more events (knob/wheel reports can carry several).
pub fn decode(model: Model, buf: &[u8]) -> Vec<Event> {
    let at = |i: usize| buf.get(i).copied();
    let mut out = Vec::new();
    match model {
        Model::Keypad15 => {
            let mut keys = [false; 15];
            for (i, k) in keys.iter_mut().enumerate() {
                *k = at(2 + i) == Some(1);
            }
            out.push(Event::Keys(keys));
        }
        Model::DialEncoder => match (at(0), at(2)) {
            (Some(4), Some(1)) => out.push(Event::DialPress),
            (Some(1 | 4), Some(0)) => out.push(Event::DialRelease),
            (Some(0 | 3), Some(0)) => out.push(Event::DialTurn(Dir::Right)),
            (Some(0 | 3), Some(1)) => out.push(Event::DialTurn(Dir::Left)),
            _ => {}
        },
        Model::Knob3 => {
            let is_button = at(0) == Some(3);
            for index in 0..3u8 {
                match (is_button, at(2 + index as usize)) {
                    (true, Some(1)) => out.push(Event::KnobPress { index }),
                    (true, Some(0)) => out.push(Event::KnobRelease { index }),
                    (false, Some(0)) => out.push(Event::KnobTurn {
                        index,
                        dir: Dir::Left,
                    }),
                    (false, Some(1)) => out.push(Event::KnobTurn {
                        index,
                        dir: Dir::Right,
                    }),
                    _ => {}
                }
            }
        }
        Model::Roller => {
            for (index, pos) in [(0u8, 2usize), (1, 3)] {
                match at(pos) {
                    None | Some(255) => {}
                    Some(v) => out.push(Event::Wheel {
                        index,
                        down: v == 1,
                    }),
                }
            }
        }
        Model::Slider5 => {
            if buf.len() >= 7 {
                let mut v = [0u8; 5];
                v.copy_from_slice(&buf[2..7]);
                out.push(Event::Sliders(v));
            }
        }
        Model::Base => {
            if let Some(b) = at(0) {
                out.push(Event::Orientation { horizontal: b == 1 });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dial() {
        assert_eq!(
            decode(Model::DialEncoder, &[4, 0, 1]),
            vec![Event::DialPress]
        );
        assert_eq!(
            decode(Model::DialEncoder, &[1, 0, 0]),
            vec![Event::DialRelease]
        );
        assert_eq!(
            decode(Model::DialEncoder, &[3, 0, 1]),
            vec![Event::DialTurn(Dir::Left)]
        );
    }

    #[test]
    fn knobs_and_wheel() {
        assert_eq!(
            decode(Model::Knob3, &[0, 0, 1, 9, 0]),
            vec![
                Event::KnobTurn {
                    index: 0,
                    dir: Dir::Right
                },
                Event::KnobTurn {
                    index: 2,
                    dir: Dir::Left
                }
            ]
        );
        assert_eq!(
            decode(Model::Knob3, &[3, 0, 0, 1, 0]),
            vec![
                Event::KnobRelease { index: 0 },
                Event::KnobPress { index: 1 },
                Event::KnobRelease { index: 2 }
            ]
        );
        // Captured: middle knob pushed (`01 2A 05 00 | 03 03 00 00 01`), then let go.
        assert!(decode(Model::Knob3, &[3, 3, 0, 0, 1]).contains(&Event::KnobPress { index: 2 }));
        assert!(decode(Model::Knob3, &[3, 3, 0, 0, 0]).contains(&Event::KnobRelease { index: 2 }));
        assert_eq!(
            decode(Model::Roller, &[0, 0, 255, 1]),
            vec![Event::Wheel {
                index: 1,
                down: true
            }]
        );
    }

    /// Payloads copied from a USB capture of the vendor app (report bytes 4..).
    #[test]
    fn captured_reports() {
        // Dial `01 44 03 00 | 03 01 00`: turn; `04 01 01` / `04 01 00`: press / release.
        assert_eq!(
            decode(Model::DialEncoder, &[3, 1, 0]),
            vec![Event::DialTurn(Dir::Right)]
        );
        assert_eq!(
            decode(Model::DialEncoder, &[4, 1, 1]),
            vec![Event::DialPress]
        );
        assert_eq!(
            decode(Model::DialEncoder, &[4, 1, 0]),
            vec![Event::DialRelease]
        );
        // Keypad `01 34 11 00 | 02 0F k0..k14`: key 0 held.
        let mut buf = [0u8; 17];
        buf[0] = 2;
        buf[1] = 15;
        buf[2] = 1;
        let Event::Keys(k) = &decode(Model::Keypad15, &buf)[0] else {
            panic!()
        };
        assert!(k[0] && !k[1..].iter().any(|&x| x));
    }

    #[test]
    fn keypad() {
        let mut buf = [0u8; 17];
        buf[2 + 14] = 1;
        let Event::Keys(k) = &decode(Model::Keypad15, &buf)[0] else {
            panic!()
        };
        assert!(k[14] && !k[0]);
    }
}
