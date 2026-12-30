//! What the pages show, and what's pressed on them: shared between the service, which draws
//! and reads, and the connections, one per page.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use misterhub_proto::input::{Dir, Event};

/// The places a picture goes: the keys (0 to 14), what's behind them, and the dial.
pub const PAD: usize = 15;
pub const DIAL: usize = 16;
pub const PLACES: usize = 17;

/// How long a key that was cleared waits before a page hears of it. The service clears every
/// key and draws them again when a profile comes in: a page then gets only the new pictures.
const CLEAR_AFTER: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, PartialEq)]
pub enum Look {
    /// Nothing: what's behind shows through.
    Clear,
    Color([u8; 3]),
    Jpeg(Arc<[u8]>),
}

struct Slot {
    look: Look,
    version: u64,
    at: Instant,
}

/// A control on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum On {
    Key(u8),
    Dial,
    /// As the hub numbers them: left 0, right 1, middle 2.
    Knob(u8),
    /// Right 0, left 1.
    Wheel(u8),
}

impl On {
    /// `"key:3"`, `"dial"`, `"knob:left"`, `"wheel:right"`.
    pub fn parse(s: &str) -> Option<On> {
        let (kind, which) = s.split_once(':').unwrap_or((s, ""));
        Some(match (kind, which) {
            ("dial", "") => On::Dial,
            ("key", n) => On::Key(n.parse().ok().filter(|&k| k < 15)?),
            ("knob", "left") => On::Knob(0),
            ("knob", "right") => On::Knob(1),
            ("knob", "middle") => On::Knob(2),
            ("wheel", "right") => On::Wheel(0),
            ("wheel", "left") => On::Wheel(1),
            _ => return None,
        })
    }
}

/// What a page asks for besides pressing and turning.
#[derive(Debug, PartialEq)]
pub enum Ask {
    Profile(String),
    Page(usize),
}

/// How many pages hold each control down.
#[derive(Default)]
struct Held {
    keys: [u8; 15],
    dial: u8,
    knobs: [u8; 3],
}

/// The most notches one message turns, so a page can't flood the service.
const MOST_NOTCHES: i64 = 12;

/// A slider that didn't move, in [`Event::Sliders`] from a page.
pub const UNMOVED: u8 = 255;

pub struct Shared {
    slots: Mutex<Vec<Slot>>,
    /// The profile, its controls' names and so on, as JSON, and how often it changed.
    state: Mutex<(u64, String)>,
    /// How many pages are open.
    pub viewers: AtomicUsize,
    /// The hub is dark because the computer sleeps or its monitors are off: presses do nothing.
    pub asleep: AtomicBool,
    held: Mutex<Held>,
    /// The keypad's and the dial's events, while the service has them attached.
    events: Mutex<Option<(Sender<Event>, Sender<Event>)>>,
    asks: Sender<Ask>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    pub fn new() -> (Arc<Self>, Receiver<Ask>) {
        let (asks, asked) = mpsc::channel();
        let slots = (0..PLACES)
            .map(|_| Slot {
                look: Look::Clear,
                version: 0,
                at: Instant::now(),
            })
            .collect();
        let shared = Arc::new(Self {
            slots: Mutex::new(slots),
            state: Mutex::default(),
            viewers: AtomicUsize::new(0),
            asleep: AtomicBool::new(false),
            held: Mutex::default(),
            events: Mutex::new(None),
            asks,
        });
        (shared, asked)
    }

    /// Take the events from now on: the keypad's and the dial's.
    pub fn plug_in(&self) -> (Receiver<Event>, Receiver<Event>) {
        let (pad, from_pad) = mpsc::channel();
        let (dial, from_dial) = mpsc::channel();
        *lock(&self.events) = Some((pad, dial));
        (from_pad, from_dial)
    }

    pub fn unplug(&self) {
        *lock(&self.events) = None;
    }

    pub fn draw(&self, place: usize, look: Look) {
        let mut slots = lock(&self.slots);
        if let Some(s) = slots.get_mut(place)
            && s.look != look
        {
            *s = Slot {
                look,
                version: s.version + 1,
                at: Instant::now(),
            };
        }
    }

    /// The pictures that changed since `seen` (a version for each place), which is brought up
    /// to date.
    pub fn changed(&self, seen: &mut [Option<u64>; PLACES]) -> Vec<(u8, Look)> {
        let slots = lock(&self.slots);
        let mut out = Vec::new();
        for (i, (s, seen)) in slots.iter().zip(seen.iter_mut()).enumerate() {
            let waits = s.look == Look::Clear && s.at.elapsed() < CLEAR_AFTER;
            if *seen != Some(s.version) && !waits {
                *seen = Some(s.version);
                out.push((i as u8, s.look.clone()));
            }
        }
        out
    }

    pub fn set_state(&self, state: String) {
        let mut now = lock(&self.state);
        if now.1 != state {
            *now = (now.0 + 1, state);
        }
    }

    /// The state, when it isn't the one numbered `seen`.
    pub fn state(&self, seen: &mut u64) -> Option<String> {
        let now = lock(&self.state);
        (now.0 != *seen).then(|| {
            *seen = now.0;
            now.1.clone()
        })
    }

    pub fn ask(&self, ask: Ask) {
        if !self.asleep.load(Ordering::SeqCst) {
            let _ = self.asks.send(ask);
        }
    }

    fn tell(&self, pad: bool, e: Event) {
        if let Some((to_pad, to_dial)) = &*lock(&self.events) {
            let _ = if pad { to_pad } else { to_dial }.send(e);
        }
    }

    /// `on` went down or up on one page. With several pages holding it, it's up when all let go.
    /// While the hub is dark nothing goes down (false), but what was down is still let go of.
    pub fn press(&self, on: On, down: bool) -> bool {
        if down && self.asleep.load(Ordering::SeqCst) {
            return false;
        }
        let mut held = lock(&self.held);
        let count = |n: &mut u8| {
            let was = *n > 0;
            *n = if down {
                n.saturating_add(1)
            } else {
                n.saturating_sub(1)
            };
            was != (*n > 0)
        };
        match on {
            On::Key(k) => {
                if count(&mut held.keys[usize::from(k)]) {
                    self.tell(true, Event::Keys(held.keys.map(|n| n > 0)));
                }
            }
            On::Dial => {
                if count(&mut held.dial) {
                    let e = if down {
                        Event::DialPress
                    } else {
                        Event::DialRelease
                    };
                    self.tell(false, e);
                }
            }
            On::Knob(index) => {
                if count(&mut held.knobs[usize::from(index)]) {
                    let e = if down {
                        Event::KnobPress { index }
                    } else {
                        Event::KnobRelease { index }
                    };
                    self.tell(false, e);
                }
            }
            On::Wheel(_) => {}
        }
        true
    }

    /// `on` turned `by` notches: clockwise (a wheel: down) when positive.
    pub fn turn(&self, on: On, by: i64) {
        if self.asleep.load(Ordering::SeqCst) {
            return;
        }
        let dir = if by > 0 { Dir::Right } else { Dir::Left };
        for _ in 0..by.unsigned_abs().min(MOST_NOTCHES as u64) {
            self.tell(
                false,
                match on {
                    On::Dial => Event::DialTurn(dir),
                    On::Knob(index) => Event::KnobTurn { index, dir },
                    On::Wheel(index) => Event::Wheel {
                        index,
                        down: by > 0,
                    },
                    On::Key(_) => return,
                },
            );
        }
    }

    /// Slider `index` (from 0) was moved to `level`.
    pub fn slide(&self, index: usize, level: u8) {
        if self.asleep.load(Ordering::SeqCst) {
            return;
        }
        let mut at = [UNMOVED; 5];
        if let Some(a) = at.get_mut(index) {
            *a = level.min(100);
            self.tell(false, Event::Sliders(at));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_by_name() {
        assert_eq!(On::parse("key:14"), Some(On::Key(14)));
        assert_eq!(On::parse("key:15"), None);
        assert_eq!(On::parse("key:-1"), None);
        assert_eq!(On::parse("dial"), Some(On::Dial));
        assert_eq!(On::parse("knob:middle"), Some(On::Knob(2)));
        assert_eq!(On::parse("wheel:left"), Some(On::Wheel(1)));
        assert_eq!(On::parse("knob"), None);
    }

    #[test]
    fn a_key_two_pages_hold_is_up_when_both_let_go() {
        let (s, _asks) = Shared::new();
        let (pad, dial) = s.plug_in();
        s.press(On::Key(3), true);
        s.press(On::Key(3), true);
        s.press(On::Key(3), false);
        let mut down = [false; 15];
        down[3] = true;
        assert_eq!(pad.try_iter().collect::<Vec<_>>(), [Event::Keys(down)]);
        s.press(On::Key(3), false);
        assert_eq!(
            pad.try_iter().collect::<Vec<_>>(),
            [Event::Keys([false; 15])]
        );
        s.press(On::Knob(2), true);
        s.turn(On::Dial, -2);
        s.slide(1, 40);
        assert_eq!(
            dial.try_iter().collect::<Vec<_>>(),
            [
                Event::KnobPress { index: 2 },
                Event::DialTurn(Dir::Left),
                Event::DialTurn(Dir::Left),
                Event::Sliders([UNMOVED, 40, UNMOVED, UNMOVED, UNMOVED]),
            ]
        );
    }

    #[test]
    fn a_turn_is_kept_short_and_nothing_goes_through_asleep() {
        let (s, asks) = Shared::new();
        let (_pad, dial) = s.plug_in();
        s.turn(On::Dial, i64::MIN);
        assert_eq!(dial.try_iter().count(), MOST_NOTCHES as usize);
        s.press(On::Knob(0), true);
        s.asleep.store(true, Ordering::SeqCst);
        assert!(!s.press(On::Dial, true));
        s.turn(On::Dial, 1);
        s.slide(0, 1);
        s.ask(Ask::Page(1));
        // What was held is let go of all the same, or it would stay down.
        s.press(On::Knob(0), false);
        assert_eq!(
            dial.try_iter().collect::<Vec<_>>(),
            [
                Event::KnobPress { index: 0 },
                Event::KnobRelease { index: 0 }
            ]
        );
        assert!(asks.try_recv().is_err());
    }

    #[test]
    fn a_page_gets_each_picture_once_and_no_flash_of_empty_keys() {
        let (s, _asks) = Shared::new();
        let mut seen = [None; PLACES];
        s.draw(0, Look::Color([1, 2, 3]));
        s.draw(DIAL, Look::Jpeg((*b"dial").into()));
        // Everything else is clear, and that waits.
        let got = s.changed(&mut seen);
        assert_eq!(
            got,
            [
                (0, Look::Color([1, 2, 3])),
                (DIAL as u8, Look::Jpeg((*b"dial").into())),
            ]
        );
        s.draw(0, Look::Clear);
        s.draw(0, Look::Color([9, 9, 9]));
        assert_eq!(s.changed(&mut seen), [(0, Look::Color([9, 9, 9]))]);
        assert!(s.changed(&mut seen).is_empty());
        std::thread::sleep(CLEAR_AFTER);
        assert_eq!(s.changed(&mut seen).len(), PLACES - 2);
    }

    #[test]
    fn the_state_goes_out_when_it_changes() {
        let (s, _asks) = Shared::new();
        let mut seen = 0;
        assert_eq!(s.state(&mut seen), None);
        s.set_state("a".into());
        s.set_state("a".into());
        assert_eq!(s.state(&mut seen).as_deref(), Some("a"));
        assert_eq!(s.state(&mut seen), None);
    }
}
