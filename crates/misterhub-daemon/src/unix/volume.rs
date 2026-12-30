//! Master and per-app volume and the microphone, through the system's own tools: AppleScript's
//! `set volume` on macOS, `pactl` on Linux (PulseAudio, or PipeWire's stand-in for it).
//!
//! macOS has no per-app volume, no microphone mute and no way to pick the default device from
//! a script; those report "not available". A microphone "mute" there sets its level to 0 and
//! back.

use super::output;

pub struct Volume;

/// An audio device plugged in now.
#[derive(Debug, Clone)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub default: bool,
}

fn clamp(level: i32) -> u8 {
    level.clamp(0, 100) as u8
}

impl Volume {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Volume)
    }

    /// Current level 0..=100 and mute state.
    pub fn get(&self) -> anyhow::Result<(u8, bool)> {
        imp::out_get()
    }

    /// Change the level by `delta` percent; turning up also unmutes. Returns the new level.
    pub fn change(&self, delta: i32) -> anyhow::Result<u8> {
        let (now, _) = imp::out_get()?;
        let new = clamp(i32::from(now) + delta);
        imp::out_set(new, delta > 0)?;
        Ok(new)
    }

    /// Set the level, 0..=100; above 0 also unmutes.
    pub fn set(&self, level: u8) -> anyhow::Result<()> {
        imp::out_set(level.min(100), level > 0)
    }

    /// The default microphone's level 0..=100 and mute state.
    pub fn mic_get(&self) -> anyhow::Result<(u8, bool)> {
        imp::mic_get()
    }

    /// Change the default microphone's level by `delta` percent. Returns the new level.
    pub fn mic_change(&self, delta: i32) -> anyhow::Result<u8> {
        let (now, _) = imp::mic_get()?;
        let new = clamp(i32::from(now) + delta);
        imp::mic_set(new)?;
        Ok(new)
    }

    /// Set the default microphone's level, 0..=100.
    pub fn mic_set(&self, level: u8) -> anyhow::Result<()> {
        imp::mic_set(level.min(100))
    }

    /// Mute the default microphone if it's on, unmute it if it's muted. Returns whether it's
    /// muted now.
    pub fn mic_toggle_mute(&self) -> anyhow::Result<bool> {
        imp::mic_toggle_mute()
    }

    /// The playback (`input` false) or recording devices plugged in now.
    pub fn devices(&self, input: bool) -> anyhow::Result<Vec<Device>> {
        imp::devices(input)
    }

    /// Make the device whose name has `want` in it (or the one after the default, for `next`)
    /// the default. Returns its name.
    pub fn set_default(&self, input: bool, want: &str) -> anyhow::Result<String> {
        let all = self.devices(input)?;
        let kind = if input { "recording" } else { "playback" };
        let pick = if want.trim().eq_ignore_ascii_case("next") {
            let now = all
                .iter()
                .position(|d| d.default)
                .unwrap_or(all.len().saturating_sub(1));
            all.get((now + 1) % all.len().max(1))
        } else {
            let w = want.trim().to_lowercase();
            all.iter().find(|d| d.name.to_lowercase().contains(&w))
        };
        let Some(dev) = pick else {
            let names: Vec<&str> = all.iter().map(|d| d.name.as_str()).collect();
            anyhow::bail!(
                "no {kind} device called {want:?}; plugged in now: {}",
                names.join(", ")
            );
        };
        imp::make_default(input, &dev.id)?;
        Ok(dev.name.clone())
    }

    /// The level and mute state of program `exe`'s sound; `None` if it has none.
    pub fn app_get(&self, exe: &str) -> anyhow::Result<Option<(u8, bool)>> {
        let streams = imp::app_streams(exe)?;
        if streams.is_empty() {
            return Ok(None);
        }
        let level = streams.iter().map(|s| s.level).max().unwrap_or(0);
        let muted = streams.iter().all(|s| s.muted);
        Ok(Some((level, muted)))
    }

    /// Change the level of each of the programs `apps` by `delta` percent from where it is;
    /// turning up also unmutes. False if none has sound to change.
    pub fn app_change(&self, apps: &[String], delta: i32) -> anyhow::Result<bool> {
        let mut any = false;
        for exe in apps {
            let streams = imp::app_streams(exe)?;
            let Some(now) = streams.iter().map(|s| s.level).max() else {
                continue;
            };
            any = true;
            for s in &streams {
                imp::app_set(s, clamp(i32::from(now) + delta), delta > 0)?;
            }
        }
        Ok(any)
    }

    /// Mute the programs `apps` if any of their sound is on, unmute them if it's all muted.
    /// Returns whether they're muted now; `None` if they have no sound.
    pub fn app_toggle_mute(&self, apps: &[String]) -> anyhow::Result<Option<bool>> {
        let streams = streams_of(apps)?;
        if streams.is_empty() {
            return Ok(None);
        }
        let mute = !streams.iter().all(|s| s.muted);
        for s in &streams {
            imp::app_mute(s, mute)?;
        }
        Ok(Some(mute))
    }

    /// Set the programs `apps` to `level`, 0..=100; above 0 also unmutes. False if none has
    /// sound.
    pub fn app_set(&self, apps: &[String], level: u8) -> anyhow::Result<bool> {
        let streams = streams_of(apps)?;
        for s in &streams {
            imp::app_set(s, level.min(100), level > 0)?;
        }
        Ok(!streams.is_empty())
    }
}

/// The sound of all the programs `apps`.
fn streams_of(apps: &[String]) -> anyhow::Result<Vec<Stream>> {
    let mut all = Vec::new();
    for exe in apps {
        all.extend(imp::app_streams(exe)?);
    }
    Ok(all)
}

/// One app's sound: a stream that can be set on its own.
#[allow(dead_code)]
struct Stream {
    id: String,
    level: u8,
    muted: bool,
}

/// The number before the first `%` in `text`.
fn first_percent(text: &str) -> Option<u8> {
    let at = text.find('%')?;
    let digits: String = text[..at]
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    digits.parse::<i32>().ok().map(clamp)
}

#[cfg(target_os = "macos")]
mod imp {
    use std::sync::Mutex;

    use anyhow::bail;

    use super::{Device, Stream, output};

    /// `get volume settings`: "output volume:50, input volume:75, alert volume:100, output
    /// muted:false".
    fn settings() -> anyhow::Result<(u8, u8, bool)> {
        let text = output("osascript", &["-e", "get volume settings"])?;
        let field = |name: &str| -> Option<&str> {
            text.split(',')
                .find_map(|p| p.trim().strip_prefix(name))
                .map(str::trim)
        };
        let number = |name: &str| -> u8 {
            field(name)
                .and_then(|v| v.parse::<i32>().ok())
                .map_or(0, super::clamp)
        };
        Ok((
            number("output volume:"),
            number("input volume:"),
            field("output muted:") == Some("true"),
        ))
    }

    pub fn out_get() -> anyhow::Result<(u8, bool)> {
        let (out, _, muted) = settings()?;
        Ok((out, muted))
    }

    pub fn out_set(level: u8, unmute: bool) -> anyhow::Result<()> {
        let set = format!("set volume output volume {level}");
        if unmute {
            output(
                "osascript",
                &["-e", &set, "-e", "set volume without output muted"],
            )?;
        } else {
            output("osascript", &["-e", &set])?;
        }
        Ok(())
    }

    /// The level the microphone had before it was "muted".
    static BEFORE_MUTE: Mutex<Option<u8>> = Mutex::new(None);

    pub fn mic_get() -> anyhow::Result<(u8, bool)> {
        let (_, mic, _) = settings()?;
        Ok((mic, mic == 0))
    }

    pub fn mic_set(level: u8) -> anyhow::Result<()> {
        output(
            "osascript",
            &["-e", &format!("set volume input volume {level}")],
        )?;
        Ok(())
    }

    pub fn mic_toggle_mute() -> anyhow::Result<bool> {
        let (_, mic, _) = settings()?;
        let mut before = BEFORE_MUTE.lock().unwrap_or_else(|e| e.into_inner());
        if mic > 0 {
            *before = Some(mic);
            mic_set(0)?;
            Ok(true)
        } else {
            mic_set(before.take().unwrap_or(75))?;
            Ok(false)
        }
    }

    pub fn devices(_input: bool) -> anyhow::Result<Vec<Device>> {
        Ok(Vec::new())
    }

    pub fn make_default(_input: bool, _id: &str) -> anyhow::Result<()> {
        bail!("picking the sound device isn't available on macOS yet")
    }

    pub fn app_streams(_exe: &str) -> anyhow::Result<Vec<Stream>> {
        Ok(Vec::new())
    }

    pub fn app_set(_s: &Stream, _level: u8, _unmute: bool) -> anyhow::Result<()> {
        Ok(())
    }

    pub fn app_mute(_s: &Stream, _mute: bool) -> anyhow::Result<()> {
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::{Device, Stream, first_percent, output};
    use crate::foreground;

    const SINK: &str = "@DEFAULT_SINK@";
    const SOURCE: &str = "@DEFAULT_SOURCE@";

    fn level_of(kind: &str, which: &str) -> anyhow::Result<(u8, bool)> {
        let level = output("pactl", &[&format!("get-{kind}-volume"), which])?;
        let mute = output("pactl", &[&format!("get-{kind}-mute"), which])?;
        Ok((
            first_percent(&level).unwrap_or(0),
            mute.trim().ends_with("yes"),
        ))
    }

    fn set_level(kind: &str, which: &str, level: u8, unmute: bool) -> anyhow::Result<()> {
        output(
            "pactl",
            &[&format!("set-{kind}-volume"), which, &format!("{level}%")],
        )?;
        if unmute {
            output("pactl", &[&format!("set-{kind}-mute"), which, "0"])?;
        }
        Ok(())
    }

    pub fn out_get() -> anyhow::Result<(u8, bool)> {
        level_of("sink", SINK)
    }

    pub fn out_set(level: u8, unmute: bool) -> anyhow::Result<()> {
        set_level("sink", SINK, level, unmute)
    }

    pub fn mic_get() -> anyhow::Result<(u8, bool)> {
        level_of("source", SOURCE)
    }

    pub fn mic_set(level: u8) -> anyhow::Result<()> {
        set_level("source", SOURCE, level, false)
    }

    pub fn mic_toggle_mute() -> anyhow::Result<bool> {
        output("pactl", &["set-source-mute", SOURCE, "toggle"])?;
        Ok(mic_get()?.1)
    }

    /// `pactl list sinks` (or sources) in blocks, one for each device or stream.
    fn blocks(what: &str) -> anyhow::Result<Vec<String>> {
        let text = output("pactl", &["list", what])?;
        let mut out: Vec<String> = Vec::new();
        for line in text.lines() {
            if !line.starts_with([' ', '\t']) && !line.trim().is_empty() {
                out.push(String::new());
            }
            if let Some(b) = out.last_mut() {
                b.push_str(line.trim());
                b.push('\n');
            }
        }
        Ok(out)
    }

    /// The value after `key` on a line of `block`, without quotes.
    fn value<'a>(block: &'a str, key: &str) -> Option<&'a str> {
        block
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .map(|v| v.trim().trim_matches('"'))
    }

    pub fn devices(input: bool) -> anyhow::Result<Vec<Device>> {
        let (list, default) = if input {
            ("sources", "get-default-source")
        } else {
            ("sinks", "get-default-sink")
        };
        let default = output("pactl", &[default])?.trim().to_owned();
        Ok(blocks(list)?
            .iter()
            .filter_map(|b| {
                let id = value(b, "Name:")?.to_owned();
                // A recording device's monitor is the sound going out, not a microphone.
                if input && id.ends_with(".monitor") {
                    return None;
                }
                let name = value(b, "Description:").unwrap_or(&id).to_owned();
                Some(Device {
                    default: id == default,
                    id,
                    name,
                })
            })
            .collect())
    }

    pub fn make_default(input: bool, id: &str) -> anyhow::Result<()> {
        let set = if input {
            "set-default-source"
        } else {
            "set-default-sink"
        };
        output("pactl", &[set, id])?;
        Ok(())
    }

    pub fn app_streams(exe: &str) -> anyhow::Result<Vec<Stream>> {
        let want = foreground::program(exe);
        Ok(blocks("sink-inputs")?
            .iter()
            .filter(|b| {
                ["application.process.binary =", "application.name ="]
                    .iter()
                    .any(|k| value(b, k).is_some_and(|n| foreground::program(n) == want))
            })
            .filter_map(|b| {
                let id = b.lines().next()?.rsplit('#').next()?.trim().to_owned();
                Some(Stream {
                    id,
                    level: value(b, "Volume:").and_then(first_percent).unwrap_or(0),
                    muted: value(b, "Mute:") == Some("yes"),
                })
            })
            .collect())
    }

    pub fn app_set(s: &Stream, level: u8, unmute: bool) -> anyhow::Result<()> {
        output(
            "pactl",
            &["set-sink-input-volume", &s.id, &format!("{level}%")],
        )?;
        if unmute && s.muted {
            output("pactl", &["set-sink-input-mute", &s.id, "0"])?;
        }
        Ok(())
    }

    pub fn app_mute(s: &Stream, mute: bool) -> anyhow::Result<()> {
        output(
            "pactl",
            &["set-sink-input-mute", &s.id, if mute { "1" } else { "0" }],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn levels_are_read_from_pactl() {
        assert_eq!(
            super::first_percent(
                "Volume: front-left: 32768 /  50% / -18.06 dB,   front-right: 32768 /  50%"
            ),
            Some(50)
        );
        assert_eq!(super::first_percent("none"), None);
    }
}
