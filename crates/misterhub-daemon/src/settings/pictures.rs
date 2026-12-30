//! The pictures of keys and of the dial that the Settings page shows: drawn by what draws them
//! for the hub, so they look the same there, only larger, for the screen's pixels.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use image::{DynamicImage, RgbImage};
use misterhub_device::imaging;
use serde::Deserialize;
use serde_json::{Value as Json, json};

use crate::config::{Config, Live, Orientation};
use crate::keystyle::Art;
use crate::render::{Picture, Renderer, View, load_picture};
use crate::service::{self, KeyState};

/// How good the JPEGs are: enough that letters stay clean.
const QUALITY: u8 = 93;
/// An animated picture is thinned to this many frames.
const FRAMES: usize = 40;
/// The most pictures one call asks for, and the largest one, times its size on the hub.
const MOST: usize = 400;
const LARGEST: f32 = 3.0;

/// One picture the page asks for.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    /// The profile's `[keypad]`, as in the config.
    #[serde(default)]
    keypad: Json,
    /// The key's settings, but only those that say how it looks.
    key: Option<Json>,
    /// Which part of the key scene is behind it.
    scene_at: Option<u8>,
    /// The dial's menu.
    menu: Option<Json>,
    /// What a live key, or the dial, reads now.
    live: Option<Reading>,
    #[serde(default)]
    vertical: bool,
    /// How many times its size on the hub.
    scale: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reading {
    kind: Live,
    value: String,
    caption: String,
    level: Option<u8>,
    #[serde(default)]
    dim: bool,
    /// How a load went, oldest first.
    #[serde(default)]
    was: Vec<u8>,
    /// What a Claude Code session is doing.
    #[serde(default)]
    state: Option<crate::claude::State>,
    /// The weather's code, and whether it's night there.
    code: Option<u8>,
    #[serde(default)]
    night: bool,
    /// What's playing, with its cover when there is one.
    playing: Option<bool>,
    #[serde(default)]
    cover: bool,
}

impl Reading {
    fn view(self) -> View {
        if let Some(playing) = self.playing {
            return View::Playing {
                title: self.caption,
                artist: String::new(),
                cover: super::live::cover_picture().filter(|_| self.cover),
                playing,
                track: 0,
            };
        }
        let art = match self.kind {
            Live::Cpu | Live::Ram | Live::Gpu | Live::Disk => Art::Load(self.was),
            Live::CpuTemp | Live::GpuTemp => Art::Temperature,
            Live::Weather => self
                .code
                .map_or(Art::Plain, |code| Art::Weather(code, self.night)),
            Live::Claude => Art::Claude(self.state.unwrap_or(crate::claude::State::None)),
            _ => Art::Plain,
        };
        View::Reading {
            value: self.value,
            caption: self.caption,
            level: self.level,
            dim: self.dim,
            art,
        }
    }
}

/// What the pictures are drawn with, and what it was made from: the font and whether the icon
/// pack is here.
type Made = ((Option<PathBuf>, bool), Arc<Renderer>);
static RENDERER: Mutex<Option<Made>> = Mutex::new(None);

/// The last still key scene, cut to the keys' size: all 15 keys ask for a part of it.
type Scene = ((PathBuf, u32), Option<Arc<RgbImage>>);

fn renderer(font: Option<PathBuf>, dir: &Path) -> anyhow::Result<Arc<Renderer>> {
    let of = (font, crate::icons::pack_installed(dir));
    let mut kept = RENDERER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((was, r)) = kept.as_ref()
        && *was == of
    {
        return Ok(r.clone());
    }
    let icons = crate::icons::Icons::load(dir);
    let r = Arc::new(Renderer::new(of.0.as_deref())?.with_icons(icons));
    *kept = Some((of, r.clone()));
    Ok(r)
}

/// The pictures `args.ask` asks for, in its order: for each a list of frames, `[address, ms]`,
/// or null for one that can't be drawn (a colour half typed, a picture that's gone), which the
/// page then draws its own way.
pub fn draw(args: &Json, dir: &Path) -> anyhow::Result<Json> {
    crate::i18n::set(args["language"].as_str());
    let asks = args["ask"].as_array().context("no list of pictures")?;
    anyhow::ensure!(asks.len() <= MOST, "too many pictures at once");
    let font = args["font"].as_str().map(|f| json!({ "font": f }));
    let font = font
        .and_then(|f| serde_json::from_value::<Config>(profile_in(f, Json::Null)).ok())
        .and_then(|mut c| {
            c.resolve_paths(dir);
            c.font
        });
    // With a font that won't load, the hub keeps the last one; here the standard one does.
    let r = renderer(font, dir).or_else(|_| renderer(None, dir))?;
    let scene: Mutex<Option<Scene>> = Mutex::new(None);
    let one = |ask: &Json| -> Json {
        serde_json::from_value::<Ask>(ask.clone())
            .map_err(anyhow::Error::from)
            .and_then(|a| picture(&r, a, dir, &scene))
            .unwrap_or(Json::Null)
    };
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let per = asks.len().div_ceil(threads).max(1);
    Ok(Json::Array(std::thread::scope(|s| {
        let runs: Vec<_> = asks
            .chunks(per)
            .map(|run| s.spawn(move || run.iter().map(one).collect::<Vec<_>>()))
            .collect();
        runs.into_iter()
            .zip(asks.chunks(per))
            .flat_map(|(t, run)| t.join().unwrap_or_else(|_| vec![Json::Null; run.len()]))
            .collect()
    })))
}

/// A config that holds just `profile`, over `rest`.
fn profile_in(mut rest: Json, profile: Json) -> Json {
    rest["profiles"] = match profile {
        Json::Null => json!([]),
        p => json!([p]),
    };
    rest
}

fn picture(
    r: &Renderer,
    ask: Ask,
    dir: &Path,
    scene: &Mutex<Option<Scene>>,
) -> anyhow::Result<Json> {
    let mut p = json!({ "name": "" });
    if ask.keypad.is_object() {
        p["keypad"] = ask.keypad;
    }
    let is_key = ask.menu.is_none() && (ask.key.is_some() || ask.scene_at.is_some());
    if let Some(mut k) = ask.key {
        k["key"] = json!(0);
        p["keys"] = json!([k]);
    }
    if let Some(menu) = ask.menu {
        p["dial"] = json!({ "menu": menu });
    }
    let mut cfg: Config = serde_json::from_value(profile_in(json!({}), p))?;
    cfg.resolve_paths(dir);
    let p = cfg.profiles.first().context("no profile")?;
    let scale = ask.scale.clamp(0.5, LARGEST);
    let size = |(w, h): (u32, u32)| {
        let to = |v: u32| (v as f32 * scale).round() as u32;
        (to(w), to(h))
    };
    let still = |img: RgbImage| frames(&[(DynamicImage::ImageRgb8(img), Duration::ZERO)]);
    if !is_key {
        let at = size(imaging::DIAL_SCREEN);
        return match ask.live {
            Some(l) => still(service::live_dial_face(r, p, at, &l.view())),
            None => still(service::menu_face(r, p, at)),
        };
    }
    let at = size(imaging::KEY);
    if let Some(l) = ask.live {
        return still(service::live_key_face(r, p, 0, at, &l.view()));
    }
    let behind = match (&p.keypad.scene, ask.scene_at) {
        (Some(path), Some(key)) => Some(part_of(path, key, at.0, ask.vertical, scene)?),
        _ => None,
    };
    let drawn = service::key_frames(r, p, 0, KeyState::default(), behind.as_ref(), at)?;
    // Thinned, each frame shows for as long as those it stands for.
    let step = drawn.len().div_ceil(FRAMES).max(1);
    let kept: Vec<_> = drawn
        .chunks(step)
        .map(|run| (run[0].0.clone(), run.iter().map(|(_, d)| *d).sum()))
        .collect();
    frames(&kept)
}

/// `key`'s part of the key scene at `path`. A moving scene is an error: the page shows it moving
/// behind the keys itself, which 15 keys' worth of frames would be too much for.
fn part_of(
    path: &Path,
    key: u8,
    px: u32,
    vertical: bool,
    kept: &Mutex<Option<Scene>>,
) -> anyhow::Result<DynamicImage> {
    let grid = if vertical {
        (3 * px, 5 * px)
    } else {
        (5 * px, 3 * px)
    };
    let of = (path.to_owned(), grid.0);
    let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
    if kept.as_ref().is_none_or(|(was, _)| *was != of) {
        let whole = match load_picture(path, grid) {
            Ok(Picture::Still(img)) => {
                let to_fill = image::imageops::FilterType::Triangle;
                let img = img.resize_to_fill(grid.0, grid.1, to_fill);
                Some(Arc::new(img.to_rgb8()))
            }
            _ => None,
        };
        *kept = Some((of, whole));
    }
    let whole = kept.as_ref().and_then(|(_, w)| w.clone());
    drop(kept);
    let whole = whole.context("a scene that moves, or won't load")?;
    let sits = if vertical {
        Orientation::Vertical
    } else {
        Orientation::Horizontal
    };
    let (x, y) = service::scene_place(sits, key.min(14));
    let part = image::imageops::crop_imm(&*whole, x * px, y * px, px, px).to_image();
    Ok(DynamicImage::ImageRgb8(part))
}

/// Frames as the page shows them: a JPEG in an address, and how long it shows (0 for a still).
fn frames(all: &[(DynamicImage, Duration)]) -> anyhow::Result<Json> {
    all.iter()
        .map(|(img, shows)| {
            let jpeg = imaging::to_jpeg(img, (img.width(), img.height()), QUALITY)?;
            let address = format!("data:image/jpeg;base64,{}", crate::obs::base64(&jpeg));
            Ok(json!([address, shows.as_millis() as u64]))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(asks: Json) -> Vec<Json> {
        let got = draw(&json!({ "ask": asks }), Path::new(".")).unwrap();
        got.as_array().unwrap().clone()
    }

    #[test]
    fn keys_and_the_dial_are_drawn() {
        let pad = json!({ "style": "gradient" });
        let got = ask(json!([
            { "keypad": pad, "key": { "label": "Play", "icon": "play", "color": "#1E88E5" }, "scale": 2 },
            { "keypad": pad, "key": { "show": "cpu", "gauge": "graph" }, "scale": 2,
              "live": { "kind": "cpu", "value": "23%", "caption": "CPU", "level": 23, "was": [1, 50, 23] } },
            { "keypad": pad, "scale": 1, "live": { "kind": "volume", "value": "42", "caption": "VOLUME", "level": 42 } },
            { "menu": [{ "label": "One" }, { "label": "Two", "icon": "mic" }], "scale": 1 },
            { "key": { "show": "now_playing" }, "scale": 1,
              "live": { "kind": "now_playing", "value": "", "caption": "Song", "level": null, "playing": true } },
            // An empty key.
            { "key": {}, "scale": 1 },
        ]));
        for (n, p) in got.iter().enumerate() {
            let address = p[0][0]
                .as_str()
                .unwrap_or_else(|| panic!("{n} isn't drawn"));
            assert!(address.starts_with("data:image/jpeg;base64,/9j/"), "{n}");
            assert_eq!(p[0][1], 0);
        }
    }

    #[test]
    fn what_cant_be_drawn_is_left_to_the_page() {
        let got = ask(json!([
            { "key": { "label": "A", "color": "#12" }, "scale": 1 },
            { "key": { "image": "no such picture.png" }, "scale": 1 },
            { "key": { "image": "//elsewhere/share/a.png" }, "scale": 1 },
            { "keypad": { "scene": "no such scene.png" }, "key": {}, "scene_at": 3, "scale": 1 },
            { "key": { "label": "B" }, "scale": 1 },
        ]));
        // A picture on another computer is never opened: that key is drawn without it.
        assert_eq!(
            got.iter().map(Json::is_null).collect::<Vec<_>>(),
            [true, true, false, true, false]
        );
    }

    #[test]
    fn a_moving_picture_keeps_its_time() {
        let dir = std::env::temp_dir().join(format!("misterhub-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut gif = Vec::new();
        {
            let mut e = image::codecs::gif::GifEncoder::new(&mut gif);
            for i in 0..90u8 {
                let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([i, i, i, 255]));
                let delay = image::Delay::from_numer_denom_ms(100, 1);
                e.encode_frame(image::Frame::from_parts(img, 0, 0, delay))
                    .unwrap();
            }
        }
        std::fs::write(dir.join("a.gif"), gif).unwrap();
        let args = json!({ "ask": [{ "key": { "image": "a.gif" }, "scale": 1 }] });
        let got = draw(&args, &dir).unwrap();
        let frames = got[0].as_array().unwrap();
        assert_eq!(frames.len(), 30);
        let total: u64 = frames.iter().map(|f| f[1].as_u64().unwrap()).sum();
        assert_eq!(total, 9000);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
