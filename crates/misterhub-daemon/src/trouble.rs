//! What went wrong with something a control did, when it's found out later: OBS, Home Assistant
//! and the like are spoken to on threads of their own, after the press is over. They leave word
//! here, and the service puts it on the key that asked.

use std::collections::VecDeque;
use std::sync::Mutex;

use crate::config::{Action, FaderSets};

/// Who had the trouble, and what it was.
pub type Trouble = (&'static str, String);

pub const OBS: &str = "OBS";
pub const HOME_ASSISTANT: &str = "Home Assistant";
pub const TWITCH: &str = "Twitch";
pub const MIDI: &str = "MIDI";
pub const SOUND: &str = "Sound";
pub const MONITOR: &str = "Monitor";
pub const PROGRAM: &str = "Program";
pub const SEEK: &str = "Seek";

/// More than this aren't kept: something fails over and over, and the last word on it will do.
const MOST: usize = 32;

static TOLD: Mutex<VecDeque<Trouble>> = Mutex::new(VecDeque::new());

/// Leave word that `who` had trouble doing what was asked.
pub fn tell(who: &'static str, what: impl Into<String>) {
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if told.len() == MOST {
        told.pop_front();
    }
    told.push_back((who, what.into()));
}

/// What was told since the last time.
pub fn take() -> Vec<Trouble> {
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    told.drain(..).collect()
}

/// Who would tell of trouble with `action` after it's run, if anyone.
pub fn who(action: &Action) -> Option<&'static str> {
    Some(match action {
        Action::Obs(_) => OBS,
        Action::Streamlabs(_) => crate::streamlabs::NAME,
        Action::Twitch(_) => TWITCH,
        Action::Discord(_) => crate::discord::NAME,
        Action::HomeAssistant(_) => HOME_ASSISTANT,
        Action::Midi(_) => MIDI,
        Action::Sound(_) => SOUND,
        Action::Brightness(_) | Action::MonitorInput(_) => MONITOR,
        Action::Run(_) => PROGRAM,
        Action::Seek(_) => SEEK,
        _ => return None,
    })
}

/// As [`who`], for what a fader sets.
pub fn who_for(sets: &FaderSets) -> Option<&'static str> {
    Some(match sets {
        FaderSets::Brightness | FaderSets::Monitor(_) => MONITOR,
        FaderSets::Midi(_) => MIDI,
        FaderSets::Obs(_) => OBS,
        FaderSets::Streamlabs(_) => crate::streamlabs::NAME,
        FaderSets::Light(_) => HOME_ASSISTANT,
        _ => return None,
    })
}
