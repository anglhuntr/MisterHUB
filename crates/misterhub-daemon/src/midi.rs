//! Sending MIDI to a MIDI output: a synth, a DAW through a virtual port (loopMIDI), lighting
//! desks. Through Windows' own MIDI, so it needs no driver of MisterHUB's.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, bail};
#[cfg(windows)]
use windows::Win32::Media::Audio::{
    CALLBACK_NULL, HMIDIOUT, MIDIOUTCAPSW, midiOutClose, midiOutGetDevCapsW, midiOutGetNumDevs,
    midiOutOpen, midiOutShortMsg,
};

use crate::config::Midi;
use crate::log;

/// How long a note sounds.
const NOTE_MS: u64 = 150;

/// The names of the MIDI outputs. MIDI is Windows-only for now.
#[cfg(not(windows))]
pub fn outputs() -> Vec<String> {
    Vec::new()
}

#[cfg(not(windows))]
fn send_now(_m: &Midi) -> anyhow::Result<()> {
    bail!("MIDI isn't available on this system yet")
}

/// The names of the MIDI outputs, in Windows' order.
#[cfg(windows)]
pub fn outputs() -> Vec<String> {
    let n = unsafe { midiOutGetNumDevs() };
    (0..n)
        .map(|i| {
            let mut caps = MIDIOUTCAPSW::default();
            let ok = unsafe {
                midiOutGetDevCapsW(i as usize, &mut caps, size_of::<MIDIOUTCAPSW>() as u32)
            } == 0;
            if ok {
                // A copy: the struct is packed, so its fields can't be borrowed.
                let name = caps.szPname;
                let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
                String::from_utf16_lossy(&name[..len])
            } else {
                format!("MIDI output {}", i + 1)
            }
        })
        .collect()
}

/// The output whose name has `want` in it (any case), or the first one.
fn pick(outputs: &[String], want: Option<&str>) -> Option<usize> {
    match want.map(str::trim).filter(|w| !w.is_empty()) {
        Some(w) => {
            let w = w.to_lowercase();
            outputs.iter().position(|o| o.to_lowercase().contains(&w))
        }
        None => (!outputs.is_empty()).then_some(0),
    }
}

/// The short messages `m` sends, as Windows packs them: status, then data bytes. A note sends
/// its "off" `NOTE_MS` later.
fn messages(m: &Midi) -> (u32, Option<u32>) {
    let ch = u32::from(m.channel.clamp(1, 16) - 1);
    let pack = |status: u32, a: u8, b: u8| {
        status | ch | u32::from(a & 0x7F) << 8 | u32::from(b & 0x7F) << 16
    };
    if let Some(note) = m.note {
        (pack(0x90, note, m.velocity), Some(pack(0x80, note, 0)))
    } else if let Some(cc) = m.cc {
        (pack(0xB0, cc, m.value.unwrap_or(127)), None)
    } else {
        (pack(0xC0, m.program.unwrap_or(0), 0), None)
    }
}

/// Send `m`, off the caller's thread: a note holds a moment before it ends.
pub fn send(m: &Midi) {
    let m = m.clone();
    std::thread::spawn(move || {
        if let Err(e) = send_now(&m) {
            log!("MIDI: {e:#}");
            crate::trouble::tell(crate::trouble::MIDI, format!("{e:#}"));
        }
    });
}

/// Send `m` after everything sent this way before it, off the caller's thread: for a fader,
/// whose last value must arrive last.
pub fn send_in_order(m: &Midi) {
    static TX: OnceLock<Mutex<Sender<Midi>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = channel::<Midi>();
        let _ = std::thread::Builder::new()
            .name("midi".into())
            .spawn(move || {
                let mut said: Option<String> = None;
                while let Ok(m) = rx.recv() {
                    // Only the newest for each controller: a slider moved fast sends less.
                    let mut todo = vec![m];
                    for n in rx.try_iter() {
                        todo.retain(|o| {
                            (&o.device, o.channel, o.cc) != (&n.device, n.channel, n.cc)
                        });
                        todo.push(n);
                    }
                    for m in todo {
                        match send_now(&m) {
                            Ok(()) => said = None,
                            // Once, not for every step of the slider.
                            Err(e) if said.as_deref() != Some(&format!("{e:#}")) => {
                                log!("MIDI: {e:#}");
                                crate::trouble::tell(crate::trouble::MIDI, format!("{e:#}"));
                                said = Some(format!("{e:#}"));
                            }
                            Err(_) => {}
                        }
                    }
                }
            });
        Mutex::new(tx)
    });
    let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(m.clone());
}

#[cfg(windows)]
fn send_now(m: &Midi) -> anyhow::Result<()> {
    let outs = outputs();
    let Some(i) = pick(&outs, m.device.as_deref()) else {
        match &m.device {
            Some(d) => bail!("no MIDI output called {d:?} (there's {})", list(&outs)),
            None => bail!("this PC has no MIDI output"),
        }
    };
    let mut handle = HMIDIOUT::default();
    let err = unsafe { midiOutOpen(&mut handle, i as u32, None, None, CALLBACK_NULL) };
    if err != 0 {
        bail!(
            "{} won't open (error {err}); another program may have it",
            outs[i]
        );
    }
    let (first, then) = messages(m);
    let result = (|| {
        check(unsafe { midiOutShortMsg(handle, first) }).context("sending")?;
        if let Some(off) = then {
            std::thread::sleep(Duration::from_millis(NOTE_MS));
            check(unsafe { midiOutShortMsg(handle, off) }).context("ending the note")?;
        }
        Ok(())
    })();
    unsafe {
        midiOutClose(handle);
    }
    result
}

fn check(err: u32) -> anyhow::Result<()> {
    if err == 0 {
        Ok(())
    } else {
        bail!("error {err}")
    }
}

fn list(outs: &[String]) -> String {
    if outs.is_empty() {
        "none".into()
    } else {
        outs.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn midi(toml: &str) -> Midi {
        toml::from_str(toml).unwrap()
    }

    #[test]
    fn messages_are_packed_as_windows_wants() {
        // Middle C on channel 1 at velocity 100: 0x90, 60, 100; then off.
        let (on, off) = messages(&midi("note = 60"));
        assert_eq!(on, 0x90 | 60 << 8 | 100 << 16);
        assert_eq!(off, Some(0x80 | 60 << 8));
        // Control 7 on channel 10, value 64.
        assert_eq!(
            messages(&midi("cc = 7\nvalue = 64\nchannel = 10")).0,
            0xB9 | 7 << 8 | 64 << 16
        );
        assert_eq!(messages(&midi("program = 5")), (0xC0 | 5 << 8, None));
    }

    #[test]
    fn outputs_are_found_by_part_of_their_name() {
        let outs = [
            "Microsoft GS Wavetable Synth".to_owned(),
            "loopMIDI Port".to_owned(),
        ];
        assert_eq!(pick(&outs, Some("loopmidi")), Some(1));
        assert_eq!(pick(&outs, None), Some(0));
        assert_eq!(pick(&outs, Some(" ")), Some(0));
        assert_eq!(pick(&outs, Some("nope")), None);
        assert_eq!(pick(&[], None), None);
    }
}
