//! Telling a press from a hold and a double press.
//!
//! A control with only a press action fires the moment it goes down, as before. With a hold
//! action too, a short press fires on release and a long one fires the hold once the hold time
//! is up. With a double-press action, a short press waits for the double-press time to see if a
//! second one follows. A key can also do its press action again and again while it's down.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::config::{Action, KnobPos, Profile};

/// Something that can be pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Control {
    Key(u8),
    Dial,
    Knob(KnobPos),
    /// Not on the hub: a sound that's playing, which can hold a push-to-talk key down.
    Sound,
    /// Not on the hub: the macro that's running, which can hold keys down for its next steps.
    Macro,
}

/// What a control does under a profile.
#[derive(Debug, Clone, Copy, Default)]
pub struct Binding<'a> {
    pub press: Option<&'a Action>,
    pub hold: Option<&'a Action>,
    pub double: Option<&'a Action>,
    /// Do `press` again this often while it's held.
    pub repeat: Option<Duration>,
}

/// How long a key is down before it repeats: longer than a press takes.
const BEFORE_REPEATS: Duration = Duration::from_millis(400);

impl<'a> Binding<'a> {
    pub fn of(p: &'a Profile, c: Control) -> Self {
        let b = match c {
            Control::Key(i) => p.key(i).map_or_else(Self::default, |k| Self {
                // A toggle key's press switches its state, which then runs an action; a key that
                // asks first does that.
                press: k.ask.as_ref().or_else(|| k.press()),
                hold: k.hold.as_ref(),
                double: k.double.as_ref(),
                repeat: k.repeats(),
            }),
            Control::Dial => Self {
                press: p.dial.press.as_ref(),
                hold: p.dial.hold.as_ref(),
                double: p.dial.double.as_ref(),
                repeat: None,
            },
            Control::Sound | Control::Macro => Self::default(),
            Control::Knob(pos) => p.knobs.get(&pos).map_or_else(Self::default, |k| Self {
                press: k.press.as_ref(),
                hold: k.hold.as_ref(),
                double: k.double.as_ref(),
                repeat: None,
            }),
        };
        match b.press {
            // Down as long as the control is: there's no telling a hold from it.
            Some(a) if a.holds() => Self {
                hold: None,
                double: None,
                repeat: None,
                ..b
            },
            _ => b,
        }
    }

    fn plain(&self) -> bool {
        self.hold.is_none() && self.double.is_none()
    }
}

#[derive(Debug, Clone, Copy)]
enum State {
    /// Down, nothing fired yet.
    Down { at: Instant },
    /// Down, and its action has fired: wait for the release.
    Spent,
    /// Down, and its action has fired: it does again at `next`.
    Repeating { next: Instant },
    /// Released after a short press; a second press within the double-press time is a double.
    Waiting { at: Instant },
}

#[derive(Debug, Default)]
pub struct Gestures {
    states: HashMap<Control, State>,
}

impl Gestures {
    /// Forget every press in progress (the profile changed, a module went away).
    pub fn reset(&mut self) {
        self.states.clear();
    }

    pub fn press(&mut self, c: Control, now: Instant, b: Binding) -> Option<Action> {
        match self.states.get(&c) {
            Some(State::Down { .. } | State::Spent | State::Repeating { .. }) => None,
            Some(State::Waiting { .. }) if b.double.is_some() => {
                self.states.insert(c, State::Spent);
                b.double.cloned()
            }
            _ if b.plain() => {
                let state = b.repeat.map_or(State::Spent, |every| State::Repeating {
                    next: now + every.max(BEFORE_REPEATS),
                });
                self.states.insert(c, state);
                b.press.cloned()
            }
            _ => {
                self.states.insert(c, State::Down { at: now });
                None
            }
        }
    }

    /// What `c` does didn't work: don't go on trying while it's held.
    pub fn stop_repeating(&mut self, c: Control) {
        if let Some(s @ State::Repeating { .. }) = self.states.get_mut(&c) {
            *s = State::Spent;
        }
    }

    pub fn release(&mut self, c: Control, now: Instant, b: Binding) -> Option<Action> {
        match self.states.get(&c) {
            Some(State::Down { .. }) if b.double.is_some() => {
                self.states.insert(c, State::Waiting { at: now });
                None
            }
            Some(State::Down { .. }) => {
                self.states.remove(&c);
                b.press.cloned()
            }
            Some(State::Spent | State::Repeating { .. }) => {
                self.states.remove(&c);
                None
            }
            _ => None,
        }
    }

    /// Fire holds whose time is up, keys that repeat, and single presses that no second press
    /// followed.
    pub fn tick<'a>(
        &mut self,
        now: Instant,
        hold: Duration,
        double: Duration,
        binding: impl Fn(Control) -> Binding<'a>,
    ) -> Vec<(Control, Action)> {
        let mut out = Vec::new();
        self.states.retain(|&c, state| match *state {
            State::Down { at } => {
                let b = binding(c);
                if let Some(a) = b.hold
                    && now.duration_since(at) >= hold
                {
                    out.push((c, a.clone()));
                    *state = State::Spent;
                }
                true
            }
            State::Waiting { at } => {
                if now.duration_since(at) < double {
                    return true;
                }
                out.extend(binding(c).press.cloned().map(|a| (c, a)));
                false
            }
            State::Repeating { next } => {
                if now >= next {
                    let b = binding(c);
                    *state = b.repeat.map_or(State::Spent, |every| {
                        out.extend(b.press.cloned().map(|a| (c, a)));
                        // From now, not from when it was due: none are made up for.
                        State::Repeating { next: now + every }
                    });
                }
                true
            }
            State::Spent => true,
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOLD: Duration = Duration::from_millis(500);
    const DOUBLE: Duration = Duration::from_millis(300);

    fn act(n: i32) -> Action {
        Action::Volume(n)
    }

    struct Rig {
        g: Gestures,
        t0: Instant,
        press: Option<Action>,
        hold: Option<Action>,
        double: Option<Action>,
    }

    impl Rig {
        fn new(press: bool, hold: bool, double: bool) -> Self {
            Self {
                g: Gestures::default(),
                t0: Instant::now(),
                press: press.then(|| act(1)),
                hold: hold.then(|| act(2)),
                double: double.then(|| act(3)),
            }
        }
        fn at(&self, ms: u64) -> Instant {
            self.t0 + Duration::from_millis(ms)
        }
        // The fields are borrowed apart so the binding can point into them while g changes.
        fn down(&mut self, ms: u64) -> Option<Action> {
            let now = self.at(ms);
            let Self {
                g,
                press,
                hold,
                double,
                ..
            } = self;
            g.press(Control::Dial, now, binding(press, hold, double))
        }
        fn up(&mut self, ms: u64) -> Option<Action> {
            let now = self.at(ms);
            let Self {
                g,
                press,
                hold,
                double,
                ..
            } = self;
            g.release(Control::Dial, now, binding(press, hold, double))
        }
        fn tick(&mut self, ms: u64) -> Vec<Action> {
            let now = self.at(ms);
            let Self {
                g,
                press,
                hold,
                double,
                ..
            } = self;
            let b = binding(press, hold, double);
            g.tick(now, HOLD, DOUBLE, |_| b)
                .into_iter()
                .map(|(c, a)| {
                    assert_eq!(c, Control::Dial);
                    a
                })
                .collect()
        }
    }

    fn binding<'a>(
        press: &'a Option<Action>,
        hold: &'a Option<Action>,
        double: &'a Option<Action>,
    ) -> Binding<'a> {
        Binding {
            press: press.as_ref(),
            hold: hold.as_ref(),
            double: double.as_ref(),
            repeat: None,
        }
    }

    #[test]
    fn a_key_repeats_while_its_held() {
        let (mut g, t0, a) = (Gestures::default(), Instant::now(), act(1));
        let b = Binding {
            press: Some(&a),
            repeat: Some(Duration::from_millis(100)),
            ..Binding::default()
        };
        let at = |ms| t0 + Duration::from_millis(ms);
        let c = Control::Key(3);
        assert_eq!(g.press(c, at(0), b), Some(act(1)));
        let tick = |g: &mut Gestures, ms| g.tick(at(ms), HOLD, DOUBLE, |_| b).len();
        let fired: Vec<usize> = [399, 400, 450, 500, 2000, 2050, 2100]
            .map(|ms| tick(&mut g, ms))
            .to_vec();
        assert_eq!(fired, [0, 1, 0, 1, 1, 0, 1], "none made up for");
        g.stop_repeating(c);
        assert_eq!(tick(&mut g, 2300), 0);
        assert_eq!(g.release(c, at(2400), b), None);
        assert_eq!(g.press(c, at(2500), b), Some(act(1)));
        assert_eq!(g.release(c, at(2600), b), None);
        assert_eq!(tick(&mut g, 9000), 0, "let go");
    }

    #[test]
    fn a_plain_press_fires_at_once() {
        let mut r = Rig::new(true, false, false);
        assert_eq!(r.down(0), Some(act(1)));
        assert_eq!(r.tick(2000), vec![]);
        assert_eq!(r.up(2000), None);
        assert_eq!(r.down(2010), Some(act(1)), "and again on the next press");
    }

    #[test]
    fn hold_or_short_press() {
        let mut r = Rig::new(true, true, false);
        assert_eq!(r.down(0), None);
        assert_eq!(r.tick(200), vec![]);
        assert_eq!(
            r.up(250),
            Some(act(1)),
            "short: the press action, on release"
        );

        assert_eq!(r.down(1000), None);
        assert_eq!(r.tick(1499), vec![]);
        assert_eq!(
            r.tick(1500),
            vec![act(2)],
            "long: the hold action, while still down"
        );
        assert_eq!(r.tick(3000), vec![], "only once");
        assert_eq!(r.up(3000), None, "and nothing on release");
    }

    #[test]
    fn double_or_single_press() {
        let mut r = Rig::new(true, false, true);
        assert_eq!(r.down(0), None);
        assert_eq!(r.up(80), None);
        assert_eq!(r.tick(300), vec![]);
        assert_eq!(r.down(320), Some(act(3)), "second press in time: double");
        assert_eq!(r.up(400), None);
        assert_eq!(r.tick(2000), vec![]);

        assert_eq!(r.down(3000), None);
        assert_eq!(r.up(3080), None);
        assert_eq!(r.tick(3379), vec![]);
        assert_eq!(
            r.tick(3380),
            vec![act(1)],
            "no second press: single, after the wait"
        );
    }

    #[test]
    fn all_three() {
        let mut r = Rig::new(true, true, true);
        r.down(0);
        assert_eq!(r.tick(600), vec![act(2)]);
        assert_eq!(r.up(700), None);
        assert_eq!(r.tick(1500), vec![], "a hold doesn't wait for a double");
    }

    #[test]
    fn hold_without_a_press_action() {
        let mut r = Rig::new(false, true, false);
        r.down(0);
        assert_eq!(r.up(100), None, "a short press does nothing");
        r.down(200);
        assert_eq!(r.tick(700), vec![act(2)]);
    }

    #[test]
    fn repeated_reports_and_stray_releases() {
        let mut r = Rig::new(true, false, false);
        assert_eq!(r.up(0), None, "a release with nothing down");
        assert_eq!(r.down(10), Some(act(1)));
        assert_eq!(r.down(20), None, "still down: not a new press");
        r.g.reset();
        assert_eq!(r.up(30), None);
    }
}
