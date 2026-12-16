//! What the settings window's picture of the hub shows as it happens: the live readings keys
//! and the dial show (the time, volumes, loads, what's playing), and the controls pressed or
//! turned on the hub.
//!
//! Readings are taken here, in the settings window's own process. Presses come from the
//! service, which owns the modules, so only one process ever talks to them.

use std::io::Write;
use std::process::ChildStdin;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use misterhub_proto::input::{Dir, Event};

use serde_json::{Value as Json, json};
use tao::event_loop::EventLoopProxy;

use super::UserEvent;
use crate::config::Live;
use crate::foreground;
use crate::live::Sampler;
use crate::volume::Volume;

/// Start sending readings and presses to the page.
pub(super) fn start(proxy: &EventLoopProxy<UserEvent>) {
    let p = proxy.clone();
    let _ = std::thread::Builder::new()
        .name("settings-live".into())
        .spawn(move || readings(p));
    let p = proxy.clone();
    let _ = std::thread::Builder::new()
        .name("settings-input".into())
        .spawn(move || presses(p));
}

/// Twice a second, every reading, as the service would show it.
fn readings(proxy: EventLoopProxy<UserEvent>) {
    let sampler = Sampler::start();
    sampler.want([Live::Gpu, Live::NowPlaying]);
    let volume = Volume::new().ok();
    // The app in front before the settings window came forward.
    let mut front: Option<String> = None;
    loop {
        if let Some(w) = foreground::current()
            && !w.is_passing()
            && !w.exe.is_empty()
        {
            front = Some(w.exe);
        }
        let s = sampler.get();
        let level = |v: Option<(u8, bool)>| match v {
            Some((level, muted)) => json!({ "level": level, "muted": muted }),
            None => Json::Null,
        };
        let master = volume.as_ref().and_then(|v| v.get().ok());
        let app = match (&volume, &front) {
            (Some(v), Some(exe)) => v.app_get(exe).ok().flatten(),
            _ => None,
        };
        let msg = json!({
            "clock": {
                "time": s.time,
                "key": format!("{} {}", s.weekday, s.day),
                "dial": format!("{}, {}", s.weekday, s.month_day),
            },
            "volume": level(master),
            "app_volume": {
                "app": front.as_deref().map(crate::service::app_name),
                "reading": level(app),
            },
            "cpu": s.cpu,
            "ram": s.ram,
            "gpu": s.gpu,
            "now_playing": s.media.as_ref().map(|m| json!({
                "title": m.title, "artist": m.artist, "playing": m.playing,
            })),
        });
        if proxy.send_event(UserEvent::Live(msg)).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Each press, release and turn on the hub, as MisterHUB passes them on: one JSON line each
/// on standard input (see [`Watchers`]). The window never reads the modules itself.
fn presses(proxy: EventLoopProxy<UserEvent>) {
    use std::io::BufRead;
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { return };
        let Ok(msg) = serde_json::from_str::<Json>(&line) else {
            continue;
        };
        if proxy.send_event(UserEvent::Input(msg)).is_err() {
            return;
        }
    }
}

/// Settings windows the tray opened, and the pipes to them that the service passes presses on
/// through. Writing happens on a thread of its own, so a window that stops listening never holds
/// up the hub.
#[derive(Clone)]
pub struct Watchers {
    pipes: Arc<Mutex<Vec<ChildStdin>>>,
    lines: Sender<String>,
}

impl Watchers {
    pub fn new() -> Self {
        let pipes: Arc<Mutex<Vec<ChildStdin>>> = Arc::default();
        let (lines, rx) = mpsc::channel::<String>();
        let to = pipes.clone();
        let _ = std::thread::Builder::new()
            .name("settings-watchers".into())
            .spawn(move || {
                for line in rx {
                    let mut pipes = to.lock().unwrap_or_else(|e| e.into_inner());
                    // A window that has closed is let go.
                    pipes.retain_mut(|p| writeln!(p, "{line}").and_then(|()| p.flush()).is_ok());
                }
            });
        Self { pipes, lines }
    }

    /// A settings window to tell.
    pub fn add(&self, pipe: ChildStdin) {
        self.pipes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(pipe);
    }

    /// Pass an event from the hub on to every settings window.
    pub fn tell(&self, e: &Event) {
        if let Some(msg) = event_json(e) {
            self.send(msg);
        }
    }

    /// The hub went over to another profile: the windows show that one.
    pub fn profile(&self, name: &str) {
        self.send(json!({ "t": "profile", "name": name }));
    }

    fn send(&self, msg: Json) {
        if self.pipes.lock().map_or(true, |p| p.is_empty()) {
            return;
        }
        let _ = self.lines.send(msg.to_string());
    }
}

/// An event from the hub, as the settings page takes it.
fn event_json(e: &Event) -> Option<Json> {
    let turn = |d: &Dir| if *d == Dir::Right { "right" } else { "left" };
    Some(match e {
        Event::Keys(held) => json!({
            "t": "keys",
            "held": (0..15).filter(|&k| held[k]).collect::<Vec<usize>>(),
        }),
        Event::DialPress => json!({ "t": "dial", "down": true }),
        Event::DialRelease => json!({ "t": "dial", "down": false }),
        Event::DialTurn(d) => json!({ "t": "dial", "turn": turn(d) }),
        Event::KnobPress { index } => json!({ "t": "knob", "pos": knob(*index), "down": true }),
        Event::KnobRelease { index } => json!({ "t": "knob", "pos": knob(*index), "down": false }),
        Event::KnobTurn { index, dir } => {
            json!({ "t": "knob", "pos": knob(*index), "turn": turn(dir) })
        }
        Event::Wheel { index, down } => json!({
            "t": "wheel",
            "side": if *index == 0 { "right" } else { "left" },
            "turn": if *down { "down" } else { "up" },
        }),
        _ => return None,
    })
}

/// A knob's name, as the config writes it.
fn knob(index: u8) -> &'static str {
    match index {
        0 => "left",
        1 => "right",
        _ => "middle",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_read_as_the_page_takes_them() {
        let mut held = [false; 15];
        held[2] = true;
        held[14] = true;
        assert_eq!(
            event_json(&Event::Keys(held)).unwrap(),
            json!({ "t": "keys", "held": [2, 14] })
        );
        assert_eq!(
            event_json(&Event::KnobTurn {
                index: 2,
                dir: Dir::Left
            })
            .unwrap(),
            json!({ "t": "knob", "pos": "middle", "turn": "left" })
        );
        assert_eq!(
            event_json(&Event::Wheel {
                index: 1,
                down: true
            })
            .unwrap(),
            json!({ "t": "wheel", "side": "left", "turn": "down" })
        );
        assert!(event_json(&Event::Orientation { horizontal: true }).is_none());
    }
}
