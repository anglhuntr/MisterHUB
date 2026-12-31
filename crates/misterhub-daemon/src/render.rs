//! Drawing key faces and screens.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use ab_glyph::{Font, FontVec, GlyphId, PxScale, ScaleFont, point};
use anyhow::{Context, bail};
use image::{DynamicImage, Rgb, RgbImage, RgbaImage, imageops};

use crate::config::{Color, ImageFit, KeyStyle, LabelPosition};
use crate::icons::{Icons, Solid};
use crate::keystyle::{self, Art, Skin};

/// System fonts tried, in order, when the config names none.
#[cfg(windows)]
const DEFAULT_FONTS: &[&str] = &[
    r"C:\Windows\Fonts\segoeuib.ttf",
    r"C:\Windows\Fonts\segoeui.ttf",
    r"C:\Windows\Fonts\arialbd.ttf",
    r"C:\Windows\Fonts\arial.ttf",
];
#[cfg(target_os = "macos")]
const DEFAULT_FONTS: &[&str] = &[
    "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
    "/System/Library/Fonts/Helvetica.ttc",
];
/// DejaVu or Liberation Sans, where Debian and Ubuntu, Fedora, and Arch keep them.
#[cfg(all(unix, not(target_os = "macos")))]
const DEFAULT_FONTS: &[&str] = &[
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
    "/usr/share/fonts/liberation-sans/LiberationSans-Bold.ttf",
    "/usr/share/fonts/liberation/LiberationSans-Bold.ttf",
];

/// Fonts for letters the main font hasn't got (Chinese, Japanese, Korean), each read the first
/// time a letter needs it: Microsoft YaHei, Yu Gothic, Malgun Gothic, all bold.
#[cfg(windows)]
const FALLBACK_FONTS: [&str; 3] = [
    r"C:\Windows\Fonts\msyhbd.ttc",
    r"C:\Windows\Fonts\YuGothB.ttc",
    r"C:\Windows\Fonts\malgunbd.ttf",
];
/// Hiragino Sans GB, Hiragino Kaku Gothic W6, Apple SD Gothic Neo.
#[cfg(target_os = "macos")]
const FALLBACK_FONTS: [&str; 3] = [
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
    "/System/Library/Fonts/ヒラギノ角ゴシック W6.ttc",
    "/System/Library/Fonts/AppleSDGothicNeo.ttc",
];
/// Noto Sans CJK Bold (which has all three), where Debian and Ubuntu, Fedora, and Arch keep it.
#[cfg(all(unix, not(target_os = "macos")))]
const FALLBACK_FONTS: [&str; 3] = [
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
    "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Bold.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc",
];

/// The first fallback font that has `ch`. Japanese tries Yu Gothic first, so its kanji are drawn
/// the Japanese way.
fn fallback_for(ch: char) -> Option<&'static FontVec> {
    static FONTS: [OnceLock<Option<FontVec>>; 3] =
        [OnceLock::new(), OnceLock::new(), OnceLock::new()];
    let order = if crate::i18n::current() == "ja" {
        [1, 0, 2]
    } else {
        [0, 1, 2]
    };
    order.into_iter().find_map(|i| {
        let font = FONTS[i]
            .get_or_init(|| {
                FontVec::try_from_vec_and_index(std::fs::read(FALLBACK_FONTS[i]).ok()?, 0).ok()
            })
            .as_ref()?;
        (font.glyph_id(ch).0 != 0).then_some(font)
    })
}

pub struct Renderer {
    font: FontVec,
    /// The icon fonts keys draw from.
    pub icons: Icons,
}

/// Everything on a key face.
pub struct Face<'a> {
    pub bg: Color,
    pub fg: Color,
    pub image: Option<&'a DynamicImage>,
    pub fit: ImageFit,
    /// The icon: a character of an icon font, or an app's own picture.
    pub icon: Option<IconArt<'a>>,
    pub icon_color: Color,
    pub label: Option<&'a str>,
    /// Where the label goes; see [`crate::config::KeyBinding::label_position`].
    pub position: Option<LabelPosition>,
    /// The label's size in pixels, smaller only when it wouldn't fit.
    pub size: Option<u8>,
    /// A dot in the corner.
    pub dot: Option<Dot>,
    /// How many times larger than a key of the hub it's drawn: its text grows with it.
    pub scale: f32,
    /// The profile's style, which paints the background in place of `bg`.
    pub skin: Option<Skin>,
}

/// The side of a key on the hub, in pixels, which sizes on keys are given for.
const KEY_PX: f32 = 72.0;

/// The smallest writing, in pixels, in which a key shows what Claude asks to be allowed.
const SMALLEST_ASKED: f32 = 11.0;
/// Where a word goes on in the next line.
const BROKEN: char = '\u{ac}';

/// What draws a key's icon.
#[derive(Clone, Copy)]
pub enum IconArt<'a> {
    /// A character of an icon font, drawn in the icon colour.
    Glyph(&'a FontVec, char),
    /// The same, with thicker lines, to go with the solid icons.
    Lines(&'a FontVec, char),
    /// One of MisterHUB's own solid icons, in the icon colour.
    Solid(&'static Solid),
    /// An installed app's own icon or someone's own picture, drawn as it is.
    Picture(&'a RgbaImage),
}

impl<'a> From<(&'a FontVec, char)> for IconArt<'a> {
    fn from((font, ch): (&'a FontVec, char)) -> Self {
        Self::Glyph(font, ch)
    }
}

impl Face<'_> {
    pub fn plain(bg: Color, fg: Color) -> Self {
        Face {
            bg,
            fg,
            image: None,
            fit: ImageFit::Fill,
            icon: None,
            icon_color: fg,
            label: None,
            position: None,
            size: None,
            dot: None,
            scale: 1.0,
            skin: None,
        }
    }
}

/// What a live key or screen shows.
#[derive(Debug, Clone)]
pub enum View {
    /// A reading: `value` large, `caption` small under it, and a level bar or ring when there
    /// is a percentage. `dim` greys it out (muted, no data).
    Reading {
        value: String,
        caption: String,
        level: Option<u8>,
        dim: bool,
        /// What it's a reading of, for the key styles.
        art: Art,
    },
    /// What's playing: its cover, or the title when there is none.
    Playing {
        title: String,
        artist: String,
        cover: Option<Arc<RgbImage>>,
        playing: bool,
        track: u64,
    },
}

impl View {
    /// Equal for views that draw the same, so unchanged ones aren't sent again.
    pub fn signature(&self) -> String {
        match self {
            View::Reading {
                value,
                caption,
                level,
                dim,
                art,
            } => format!(
                "r|{value}|{caption}|{level:?}|{dim}|{art:?}|{}",
                crate::i18n::changes()
            ),
            View::Playing {
                title,
                artist,
                cover,
                playing,
                track,
            } => format!(
                "p|{title}|{artist}|{}|{playing}|{track}|{}",
                cover.is_some(),
                crate::i18n::changes()
            ),
        }
    }
}

/// A picture from a file: a still, or an animated GIF's frames with how long each shows.
pub enum Picture {
    Still(DynamicImage),
    Moving(Vec<(DynamicImage, Duration)>),
}

impl Picture {
    /// Its frames and how long each shows: one, for as long as it likes, when it doesn't move.
    pub fn frames(self) -> Vec<(DynamicImage, Duration)> {
        match self {
            Picture::Still(img) => vec![(img, Duration::ZERO)],
            Picture::Moving(frames) => frames,
        }
    }
}

/// Frames past this many are left out of an animation.
pub const MAX_FRAMES: usize = 300;
/// The shortest a frame shows: the hub can't take pictures much faster.
pub const MIN_FRAME: Duration = Duration::from_millis(60);

/// Load the picture at `path`, scaled down (if it's larger) to just cover `size`, so an
/// animation's frames stay small.
pub fn load_picture(path: &Path, size: (u32, u32)) -> anyhow::Result<Picture> {
    use image::{AnimationDecoder, ImageDecoder};
    let small = |img: DynamicImage| {
        let (w, h) = (img.width().max(1), img.height().max(1));
        let scale = (size.0 as f32 / w as f32).max(size.1 as f32 / h as f32);
        if scale >= 1.0 {
            img
        } else {
            let (nw, nh) = (
                (w as f32 * scale).ceil() as u32,
                (h as f32 * scale).ceil() as u32,
            );
            img.resize_exact(nw.max(1), nh.max(1), imageops::FilterType::Triangle)
        }
    };
    let gif = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
    if gif {
        let file =
            std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let mut decoder = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(file))
            .with_context(|| format!("reading {}", path.display()))?;
        // Made by hand, the decoder has no limits of its own: a tiny GIF could claim a canvas
        // of gigabytes for every frame.
        decoder
            .set_limits(misterhub_device::imaging::limits())
            .with_context(|| format!("{} is too large", path.display()))?;
        let mut frames = Vec::new();
        for frame in decoder.into_frames().take(MAX_FRAMES) {
            let frame = frame.with_context(|| format!("reading {}", path.display()))?;
            let (n, d) = frame.delay().numer_denom_ms();
            let ms = u64::from(n) / u64::from(d.max(1));
            // As browsers do: a frame with no real delay shows for a tenth of a second.
            let delay = if ms <= 10 {
                Duration::from_millis(100)
            } else {
                Duration::from_millis(ms).max(MIN_FRAME)
            };
            frames.push((small(DynamicImage::ImageRgba8(frame.into_buffer())), delay));
        }
        return Ok(match frames.len() {
            0 => bail!("{} has no pictures in it", path.display()),
            1 => Picture::Still(frames.remove(0).0),
            _ => Picture::Moving(frames),
        });
    }
    let img = misterhub_device::imaging::load(path)
        .with_context(|| format!("loading {}", path.display()))?;
    Ok(Picture::Still(small(img)))
}

const ACCENT: Rgb<u8> = Rgb([30, 136, 229]);
/// The dial's arc, as Settings draws it: its purple, the track, the caption grey.
const ARC_FILL: Rgb<u8> = Rgb([176, 92, 240]);
const ARC_TRACK: Rgb<u8> = Rgb([42, 42, 48]);
const ARC_CAPTION: Color = Color([164, 164, 174]);
/// The arc's outer edge and thickness, on a screen 76 units from middle to edge (Settings' 152 px).
const ARC_OUTER: f32 = 71.0;
const ARC_WIDTH: f32 = 9.0;
const GREY: Color = Color([150, 154, 162]);

impl Renderer {
    pub fn new(font: Option<&Path>) -> anyhow::Result<Self> {
        let candidates: Vec<PathBuf> = match font {
            Some(p) => vec![p.to_owned()],
            None => DEFAULT_FONTS.iter().map(PathBuf::from).collect(),
        };
        for p in &candidates {
            if let Ok(bytes) = std::fs::read(p) {
                let font = FontVec::try_from_vec(bytes)
                    .with_context(|| format!("{} is not a usable font", p.display()))?;
                return Ok(Self {
                    font,
                    icons: Icons::default(),
                });
            }
        }
        bail!("no font found (tried {candidates:?}); set `font = ...` in the config")
    }

    /// Use these icon fonts.
    pub fn with_icons(mut self, icons: Icons) -> Self {
        self.icons = icons;
        self
    }

    /// A key face: background colour, optional image (cropped to fill), optional label on top.
    pub fn key_face(
        &self,
        size: (u32, u32),
        bg: Color,
        image: Option<&DynamicImage>,
        label: Option<&str>,
        fg: Color,
    ) -> RgbImage {
        self.face(
            size,
            &Face {
                image,
                label,
                scale: size.0 as f32 / KEY_PX,
                ..Face::plain(bg, fg)
            },
        )
    }

    /// A key face: background, picture, icon and label, laid out as `f` says.
    pub fn face(&self, (w, h): (u32, u32), f: &Face) -> RgbImage {
        let mut img = RgbImage::from_pixel(w, h, Rgb(f.bg.0));
        let styled = f.skin.filter(|s| s.style != KeyStyle::Classic);
        if let Some(skin) = &styled {
            skin.paint(&mut img);
        }
        if let Some(src) = f.image {
            place_image(&mut img, src, f.fit);
        }
        let (wf, hf) = (w as f32, h as f32);
        let pad = wf.min(hf) / 12.0;
        let label = f.label.filter(|t| !t.trim().is_empty());
        let position = f.position.unwrap_or(if f.icon.is_some() {
            LabelPosition::Bottom
        } else {
            LabelPosition::Middle
        });
        // Over a darkened picture or icon, a title nobody chose a colour for is white, whatever
        // the key's own colour is.
        let on_dark = match f.skin {
            Some(s) if s.text.is_none() => Color([255, 255, 255]),
            _ => f.fg,
        };
        let on_picture = if f.image.is_some() { on_dark } else { f.fg };
        // The part of the key the icon has: all of it, or what the label's band leaves.
        let mut icon_area = (0.0, hf);
        let mut middle_label = None;
        let mut over_label = None;
        if let Some(text) = label {
            if matches!(position, LabelPosition::OverTop | LabelPosition::OverBottom) {
                // Drawn after the icon, over it.
                over_label = Some(text);
            } else if position == LabelPosition::Middle {
                if f.image.is_some() {
                    // Darken the picture under the label so the text stays readable.
                    darken(&mut img, 0, h);
                }
                middle_label = Some(text);
            } else {
                let max_px = f.size.map_or(18.0, f32::from) * f.scale;
                let px = self.fit_px(text, wf - 2.0 * pad, hf * 0.45, max_px);
                let band = (self.measure(text, px).1 + pad).ceil().min(hf);
                let (y0, y1) = if position == LabelPosition::Top {
                    icon_area = (band, hf);
                    (0.0, band)
                } else {
                    icon_area = (0.0, hf - band);
                    (hf - band, hf)
                };
                if f.image.is_some() {
                    darken(&mut img, y0 as u32, y1 as u32);
                }
                self.draw_text_at(&mut img, text, wf / 2.0, (y0 + y1) / 2.0, px, on_picture);
            }
        }
        if let Some(art) = f.icon {
            let (y0, y1) = icon_area;
            let full = label.is_none() || middle_label.is_some() || over_label.is_some();
            // On its own (or under a label laid over it) the icon fills the key, leaving a thin
            // edge; beside a label's band it shrinks to fit what the band leaves. In a style it
            // has more room round it.
            let target = match (full, styled.is_some()) {
                (true, false) => wf.min(hf) * 0.86,
                (true, true) => wf.min(hf) * 0.6,
                (false, false) => (wf - 2.0 * pad).min(y1 - y0 - pad) * 0.9,
                (false, true) => (wf - 2.0 * pad).min(y1 - y0 - pad) * 0.8,
            };
            // Faint behind a label in the middle, so the text reads.
            let alpha = if middle_label.is_some() { 0.35 } else { 1.0 };
            let mut centre = (wf / 2.0, (y0 + y1) / 2.0);
            if styled.is_some() && !full {
                // Toward the label, as the key's edge is the wider gap.
                centre.1 += if y0 > 0.0 { -pad / 4.0 } else { pad / 4.0 };
            }
            match art {
                IconArt::Solid(icon) => {
                    keystyle::draw_solid(&mut img, icon, centre, target, f.icon_color, alpha);
                }
                IconArt::Glyph(font, ch) => {
                    draw_icon(&mut img, font, ch, centre, target, f.icon_color, alpha);
                }
                IconArt::Lines(font, ch) => {
                    keystyle::draw_lines(&mut img, font, ch, centre, target, f.icon_color, alpha);
                }
                IconArt::Picture(pic) => draw_picture(&mut img, pic, centre, target, alpha),
            }
        }
        if let Some(text) = middle_label {
            let max_px = f.size.map_or(40.0, f32::from) * f.scale;
            let px = self.fit_px(text, wf - 2.0 * pad, hf - 2.0 * pad, max_px);
            self.draw_text_at(&mut img, text, wf / 2.0, hf / 2.0, px, on_picture);
        }
        if let Some(text) = over_label {
            // Over the icon, on a darkened band so it reads.
            let max_px = f.size.map_or(16.0, f32::from) * f.scale;
            let px = self.fit_px(text, wf - 2.0 * pad, hf * 0.4, max_px);
            let band = (self.measure(text, px).1 + pad).ceil().min(hf);
            let (y0, y1) = if position == LabelPosition::OverTop {
                (0.0, band)
            } else {
                (hf - band, hf)
            };
            darken(&mut img, y0 as u32, y1 as u32);
            self.draw_text_at(&mut img, text, wf / 2.0, (y0 + y1) / 2.0, px, on_dark);
        }
        if let Some(dot) = f.dot {
            draw_dot(&mut img, dot);
        }
        img
    }

    /// A key showing all of `text` that Claude asks to be allowed, or none when it doesn't fit.
    /// Where a word is broken over two lines there's a mark that can't be typed, so it can't be
    /// taken for a space.
    pub fn asked_face(&self, (w, h): (u32, u32), text: &str) -> Option<RgbImage> {
        let k = w as f32 / KEY_PX;
        let (wide, high) = (w as f32 - 8.0 * k, h as f32 - 6.0 * k);
        let mut px = 18.0;
        let lines = loop {
            let lines = self.break_lines(text, wide, px * k);
            if self.measure(&lines, px * k).1 <= high {
                break lines;
            }
            px -= 1.0;
            if px < SMALLEST_ASKED {
                return None;
            }
        };
        let mut img = RgbImage::from_pixel(w, h, Rgb([0xFF, 0xB0, 0x20]));
        let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
        self.draw_text_at(&mut img, &lines, cx, cy, px * k, Color([26, 18, 6]));
        Some(img)
    }

    /// `text` in lines no wider than `wide`, broken at spaces, and inside words too long for a
    /// line with [`BROKEN`] at the break.
    fn break_lines(&self, text: &str, wide: f32, px: f32) -> String {
        let fits = |s: &str| self.line_width(s, px) <= wide;
        let mut lines: Vec<String> = Vec::new();
        let mut line = String::new();
        for word in text.split(' ') {
            let joined = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if fits(&joined) {
                line = joined;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            for ch in word.chars() {
                if !line.is_empty() && !fits(&format!("{line}{ch}{BROKEN}")) {
                    line.push(BROKEN);
                    lines.push(std::mem::take(&mut line));
                }
                line.push(ch);
            }
        }
        lines.push(line);
        lines.join("\n")
    }

    /// One line of `text`, cut short with an ellipsis when it's wider than `wide` at `px`.
    pub fn shorten(&self, text: &str, wide: f32, px: f32) -> String {
        let text = text.lines().next().unwrap_or("").trim();
        if self.line_width(text, px) <= wide {
            return text.to_owned();
        }
        let mut c: Vec<char> = text.chars().collect();
        loop {
            c.pop();
            let cut = format!("{}\u{2026}", c.iter().collect::<String>().trim_end());
            if c.len() <= 1 || self.line_width(&cut, px) <= wide {
                return cut;
            }
        }
    }

    /// The largest size up to `max_px` at which `text` fits `max_w` × `max_h`.
    fn fit_px(&self, text: &str, max_w: f32, max_h: f32, max_px: f32) -> f32 {
        let mut px = max_px;
        while px > 8.0 {
            let (w, h) = self.measure(text, px);
            if w <= max_w && h <= max_h {
                break;
            }
            px -= 1.0;
        }
        px
    }

    /// What one CSS pixel of font size is at `scale` in our text drawing, which sizes text by
    /// the font's whole height (ascent to descent) where CSS sizes it by the em.
    pub(crate) fn css_px(&self, scale: f32) -> f32 {
        let per_em = self.font.units_per_em().unwrap_or(1000.0);
        scale * self.font.height_unscaled() / per_em
    }

    /// How far a line's baseline is below its middle, at `px` pixels.
    pub(crate) fn above_middle(&self, px: f32) -> f32 {
        let f = self.font.as_scaled(PxScale::from(px));
        (f.ascent() + f.descent()) / 2.0
    }

    /// The dial's volume screen, as Settings shows it: an arc open at the bottom, filled
    /// clockwise from the lower left, the level in the middle.
    pub fn volume_screen(&self, size: (u32, u32), level: u8, muted: bool) -> RgbImage {
        self.live_screen(
            size,
            &View::Reading {
                value: level.to_string(),
                caption: if muted { "muted" } else { "volume" }.into(),
                level: Some(level),
                dim: muted,
                art: Art::Plain,
            },
        )
    }

    /// A round screen showing `view`.
    pub fn live_screen(&self, (w, h): (u32, u32), view: &View) -> RgbImage {
        let bg = Rgb([5, 5, 6]);
        let mut img = RgbImage::from_pixel(w, h, bg);
        let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
        // How many times larger than the dial's own screen.
        let k = w as f32 / 240.0;
        match view {
            View::Reading {
                value,
                caption,
                level,
                dim,
                ..
            } => {
                let fg = if *dim { GREY } else { Color([255, 255, 255]) };
                if let Some(level) = level {
                    // Sizes in step with Settings' picture of the dial (152 px across there).
                    let s = w.min(h) as f32 / 152.0;
                    ring(
                        &mut img,
                        *level,
                        if *dim { Rgb([120, 124, 132]) } else { ARC_FILL },
                    );
                    // As Settings lays it out: the number 64 px and the caption 15 px (CSS
                    // font sizes), stacked 6 px apart and centred together.
                    let em = self.css_px(s);
                    // A long one, such as 1:30:00, is as large as leaves the arc free: its top
                    // corners are what comes near it. Digits are 0.72 of their font size high.
                    let mut size = 64.0;
                    while size > 20.0
                        && (self.measure(value, size * em).0 / 2.0 / s).hypot(12.0 + 0.36 * size)
                            > ARC_OUTER - ARC_WIDTH - 3.0
                    {
                        size -= 1.0;
                    }
                    self.draw_text_in(&mut img, value, cx, cy - 12.0 * s, 128.0 * s, size * em, fg);
                    self.draw_text_in(
                        &mut img,
                        &crate::i18n::tr(caption),
                        cx,
                        cy + 35.0 * s,
                        100.0 * s,
                        15.0 * em,
                        ARC_CAPTION,
                    );
                } else {
                    let big = w as f32 * 0.8;
                    self.draw_text_in(&mut img, value, cx, cy - 10.0 * k, big, 64.0 * k, fg);
                    let caption = crate::i18n::tr(caption);
                    self.draw_text_in(
                        &mut img,
                        &caption,
                        cx,
                        cy + 42.0 * k,
                        w as f32 * 0.7,
                        22.0 * k,
                        GREY,
                    );
                }
            }
            View::Playing {
                title,
                artist,
                cover,
                playing,
                ..
            } => {
                if let Some(c) = cover {
                    let fitted = DynamicImage::ImageRgb8((**c).clone())
                        .resize_to_fill(w, h, imageops::FilterType::Triangle)
                        .to_rgb8();
                    imageops::overlay(&mut img, &fitted, 0, 0);
                    // Darken toward the bottom, where the text goes.
                    for (_, y, p) in img.enumerate_pixels_mut() {
                        let t = ((y as f32 / h as f32) - 0.45).max(0.0) / 0.55;
                        let keep = if *playing {
                            1.0 - 0.75 * t
                        } else {
                            0.45 - 0.25 * t
                        };
                        p.0 = p.0.map(|c| (c as f32 * keep) as u8);
                    }
                    self.draw_text_in(
                        &mut img,
                        title,
                        cx,
                        cy + 52.0 * k,
                        w as f32 * 0.68,
                        22.0 * k,
                        Color([255, 255, 255]),
                    );
                    self.draw_text_in(
                        &mut img,
                        artist,
                        cx,
                        cy + 78.0 * k,
                        w as f32 * 0.5,
                        16.0 * k,
                        Color([210, 212, 218]),
                    );
                } else {
                    let fg = if *playing {
                        Color([255, 255, 255])
                    } else {
                        GREY
                    };
                    let (wide, narrow) = (w as f32 * 0.78, w as f32 * 0.66);
                    self.draw_text_in(&mut img, title, cx, cy - 6.0 * k, wide, 30.0 * k, fg);
                    self.draw_text_in(&mut img, artist, cx, cy + 30.0 * k, narrow, 20.0 * k, GREY);
                }
                if !playing {
                    self.draw_text_in(
                        &mut img,
                        &crate::i18n::tr("PAUSED"),
                        cx,
                        cy - 70.0 * k,
                        w as f32 * 0.5,
                        18.0 * k,
                        Color([255, 255, 255]),
                    );
                }
            }
        }
        img
    }

    /// The dial's screen with a menu on it: the line `at` in the middle, the ones before and
    /// after it small above and below, and a dot at the rim for each. `pressed` lights it up.
    pub fn menu_screen(
        &self,
        (w, h): (u32, u32),
        lines: &[(&str, Option<IconArt>)],
        at: usize,
        pressed: bool,
        style: KeyStyle,
    ) -> RgbImage {
        let mut img = RgbImage::from_pixel(w, h, Rgb([5, 5, 6]));
        let (here, down) = match style {
            KeyStyle::Classic => (ARC_FILL, ARC_FILL),
            _ => (Rgb([255, 255, 255]), Rgb([58, 58, 68])),
        };
        let n = lines.len();
        let Some((label, art)) = lines.get(at) else {
            return img;
        };
        let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
        // Laid out for a screen 240 px across.
        let s = w.min(h) as f32 / 240.0;
        let white = Color([255, 255, 255]);
        if pressed {
            disc(&mut img, (cx, cy), 98.0 * s, down);
        }
        for i in 0..n {
            let turn = std::f32::consts::TAU * i as f32 / n as f32;
            let to = (cx + 110.0 * s * turn.sin(), cy - 110.0 * s * turn.cos());
            if i == at {
                disc(&mut img, to, 6.0 * s, here);
            } else {
                disc(&mut img, to, 3.0 * s, ARC_TRACK);
            }
        }
        // A label takes one line here.
        let line = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        let label = line(label);
        let mut label_at = (cy, 40.0);
        if let Some(art) = art {
            let centre = (cx, if label.is_empty() { cy } else { cy - 24.0 * s });
            match art {
                IconArt::Glyph(font, ch) => {
                    draw_icon(&mut img, font, *ch, centre, 64.0 * s, white, 1.0);
                }
                IconArt::Lines(font, ch) => {
                    keystyle::draw_lines(&mut img, font, *ch, centre, 60.0 * s, white, 1.0);
                }
                IconArt::Solid(icon) => {
                    keystyle::draw_solid(&mut img, icon, centre, 60.0 * s, white, 1.0);
                }
                IconArt::Picture(pic) => draw_picture(&mut img, pic, centre, 64.0 * s, 1.0),
            }
            label_at = (cy + 32.0 * s, 32.0);
        }
        let (y, px) = label_at;
        self.draw_text_in(&mut img, &label, cx, y, 176.0 * s, px * s, white);
        if !pressed {
            let small = |img: &mut RgbImage, i: usize, y: f32| {
                self.draw_text_in(img, &line(lines[i].0), cx, y, 116.0 * s, 18.0 * s, GREY);
            };
            if n > 2 {
                small(&mut img, (at + n - 1) % n, cy - 76.0 * s);
            }
            if n > 1 {
                small(&mut img, (at + 1) % n, cy + 76.0 * s);
            }
        }
        img
    }

    /// A key showing `view` over the key colours.
    pub fn live_key(&self, (w, h): (u32, u32), bg: Color, fg: Color, view: &View) -> RgbImage {
        let mut img = RgbImage::from_pixel(w, h, Rgb(bg.0));
        let (cx, wf, hf) = (w as f32 / 2.0, w as f32, h as f32);
        let pad = wf / 12.0;
        let k = wf / KEY_PX;
        let quiet = keystyle::quiet_on(bg, fg, 0.6);
        match view {
            View::Reading {
                value,
                caption,
                level,
                dim,
                ..
            } => {
                let vfg = if *dim { quiet } else { fg };
                let bar_h = if level.is_some() { 5.0 * k } else { 0.0 };
                let wide = wf - 2.0 * pad;
                // Smaller rather than cut short: "12:59 PM" needs its last letters.
                let px = self.fit_px(value, wide, hf, 30.0 * k).max(12.0 * k);
                self.draw_text_in(&mut img, value, cx, hf * 0.38, wide, px, vfg);
                self.draw_text_in(
                    &mut img,
                    &crate::i18n::tr(caption),
                    cx,
                    hf - pad - bar_h - 9.0 * k,
                    wide,
                    13.0 * k,
                    quiet,
                );
                if let Some(level) = level {
                    let (x0, x1) = (pad, wf - pad);
                    let (y0, y1) = (hf - pad - bar_h, hf - pad);
                    let split = x0 + (x1 - x0) * (*level as f32 / 100.0);
                    let fill = if *dim {
                        Rgb(quiet.0)
                    } else if keystyle::stands_out(Color(ACCENT.0), bg) {
                        ACCENT
                    } else {
                        Rgb(fg.0)
                    };
                    for (x, y, p) in img.enumerate_pixels_mut() {
                        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                        if fx >= x0 && fx < x1 && fy >= y0 && fy < y1 {
                            *p = if fx < split {
                                fill
                            } else {
                                blend(*p, Rgb([255, 255, 255]), 0.15)
                            };
                        }
                    }
                }
            }
            View::Playing {
                title,
                cover,
                playing,
                ..
            } => {
                if let Some(c) = cover {
                    let fitted = DynamicImage::ImageRgb8((**c).clone())
                        .resize_to_fill(w, h, imageops::FilterType::Triangle)
                        .to_rgb8();
                    imageops::overlay(&mut img, &fitted, 0, 0);
                    if !playing {
                        for p in img.pixels_mut() {
                            p.0 = p.0.map(|c| (c as u16 * 2 / 5) as u8);
                        }
                        pause_bars(&mut img, cx, hf / 2.0, 22.0 * k);
                    }
                } else {
                    let tfg = if *playing { fg } else { quiet };
                    let (w, h) = (wf - 2.0 * pad, hf - 2.0 * pad);
                    self.draw_text_fit(&mut img, title, w, h, 18.0 * k, tfg);
                }
            }
        }
        img
    }

    /// The font to draw `ch` in: the main one, or a fallback that has it.
    fn font_for(&self, ch: char) -> &FontVec {
        if ch.is_whitespace() || self.font.glyph_id(ch).0 != 0 {
            return &self.font;
        }
        fallback_for(ch).unwrap_or(&self.font)
    }

    /// How wide one line of `text` is at `px` pixels.
    fn line_width(&self, line: &str, px: f32) -> f32 {
        let mut w = 0.0;
        let mut prev: Option<(&FontVec, GlyphId)> = None;
        for ch in line.chars() {
            let font = self.font_for(ch);
            let f = font.as_scaled(PxScale::from(px));
            let id = f.glyph_id(ch);
            if let Some((pf, p)) = prev
                && std::ptr::eq(pf, font)
            {
                w += f.kern(p, id);
            }
            w += f.h_advance(id);
            prev = Some((font, id));
        }
        w
    }

    /// Width and height of `text` (lines split on `\n`) at `px` pixels.
    pub(crate) fn measure(&self, text: &str, px: f32) -> (f32, f32) {
        let f = self.font.as_scaled(PxScale::from(px));
        let lines: Vec<&str> = text.lines().collect();
        let width = lines
            .iter()
            .map(|l| self.line_width(l, px))
            .fold(0.0, f32::max);
        let line_h = f.ascent() - f.descent();
        let height =
            line_h * lines.len() as f32 + f.line_gap() * (lines.len().saturating_sub(1)) as f32;
        (width, height)
    }

    /// Largest size up to `max_px` that fits in `max_w` × `max_h`, centred on the image.
    fn draw_text_fit(
        &self,
        img: &mut RgbImage,
        text: &str,
        max_w: f32,
        max_h: f32,
        max_px: f32,
        fg: Color,
    ) {
        let px = self.fit_px(text, max_w, max_h, max_px);
        let (cx, cy) = (img.width() as f32 / 2.0, img.height() as f32 / 2.0);
        self.draw_text_at(img, text, cx, cy, px, fg);
    }

    /// One line of `text` centred on (`cx`, `cy`), as large as fits `max_w` up to `max_px`.
    /// Text too long even at the smallest size is cut short with an ellipsis.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_text_in(
        &self,
        img: &mut RgbImage,
        text: &str,
        cx: f32,
        cy: f32,
        max_w: f32,
        max_px: f32,
        fg: Color,
    ) {
        let line = text.lines().next().unwrap_or("").trim();
        if line.is_empty() {
            return;
        }
        let min_px = (max_px * 0.6).max(9.0);
        let mut px = max_px;
        while px > min_px && self.measure(line, px).0 > max_w {
            px -= 1.0;
        }
        let mut shown = line.to_owned();
        while self.measure(&shown, px).0 > max_w && shown.chars().count() > 1 {
            let mut c: Vec<char> = shown.trim_end_matches('…').chars().collect();
            c.pop();
            shown = c.into_iter().collect::<String>().trim_end().to_owned() + "…";
        }
        self.draw_text_at(img, &shown, cx, cy, px, fg);
    }

    /// A note on the computer's screen: see [`crate::notice`]. `wide` × `tall` at a `scale` of 1.
    pub fn notice(
        &self,
        (wide, tall): (f32, f32),
        scale: f32,
        n: &crate::notice::Notice,
    ) -> RgbaImage {
        let (w, h) = ((wide * scale).round(), (tall * scale).round());
        let mut img = RgbImage::from_pixel(w as u32, h as u32, Rgb([27, 27, 31]));
        let side = 18.0 * scale;
        let px = 15.0 * self.css_px(scale);
        let bar = n.level.is_some();
        let mid = if bar { h * 0.38 } else { h * 0.5 };
        let fg = if n.dim { GREY } else { Color([255, 255, 255]) };
        let value = self.line_width(&n.value, px);
        let room = w
            - 2.0 * side
            - if value > 0.0 {
                value + 12.0 * scale
            } else {
                0.0
            };
        let title = self.shorten(&n.title, room, px);
        let from = side + self.line_width(&title, px) / 2.0;
        self.draw_text_at(&mut img, &title, from, mid, px, Color([214, 214, 222]));
        self.draw_text_at(&mut img, &n.value, w - side - value / 2.0, mid, px, fg);
        if let Some(level) = n.level {
            let (y, r) = (h * 0.74, 2.5 * scale);
            let end = side + (w - 2.0 * side) * f32::from(level) / 100.0;
            let fill = if n.dim {
                Rgb([120, 124, 132])
            } else {
                ARC_FILL
            };
            pill(&mut img, (side, w - side), y, r, ARC_TRACK);
            if level > 0 {
                pill(&mut img, (side, end.max(side + 2.0 * r)), y, r, fill);
            }
        }
        // Rounded corners, with a thin lighter edge to tell it from a dark window.
        let (round, edge) = (14.0 * scale, scale.max(1.0));
        RgbaImage::from_fn(w as u32, h as u32, |x, y| {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let out = |p: f32, most: f32| (round - p).max(p - (most - round)).max(0.0);
            let far = round - out(px, w).hypot(out(py, h));
            let far = far.min(px).min(w - px).min(py).min(h - py);
            let on_edge = (edge - far + 0.5).clamp(0.0, 1.0);
            let c = blend(*img.get_pixel(x, y), Rgb([74, 74, 82]), on_edge).0;
            let solid = (far + 0.5).clamp(0.0, 1.0) * 245.0;
            image::Rgba([c[0], c[1], c[2], solid as u8])
        })
    }

    /// Draw `text` centred on (`cx`, `cy`), each line centred horizontally.
    pub(crate) fn draw_text_at(
        &self,
        img: &mut RgbImage,
        text: &str,
        cx: f32,
        cy: f32,
        px: f32,
        fg: Color,
    ) {
        let f = self.font.as_scaled(PxScale::from(px));
        let (_, total_h) = self.measure(text, px);
        let line_h = f.ascent() - f.descent() + f.line_gap();
        let mut baseline = cy - total_h / 2.0 + f.ascent();
        for line in text.lines() {
            let mut x = cx - self.line_width(line, px) / 2.0;
            let mut prev: Option<(&FontVec, GlyphId)> = None;
            for ch in line.chars() {
                let font = self.font_for(ch);
                let sf = font.as_scaled(PxScale::from(px));
                let id = sf.glyph_id(ch);
                if let Some((pf, p)) = prev
                    && std::ptr::eq(pf, font)
                {
                    x += sf.kern(p, id);
                }
                let glyph = id.with_scale_and_position(px, point(x, baseline));
                x += sf.h_advance(id);
                prev = Some((font, id));
                if let Some(outline) = font.outline_glyph(glyph) {
                    let b = outline.px_bounds();
                    outline.draw(|gx, gy, cover| {
                        let (px_x, px_y) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                        if px_x >= 0
                            && px_y >= 0
                            && (px_x as u32) < img.width()
                            && (px_y as u32) < img.height()
                        {
                            let p = img.get_pixel_mut(px_x as u32, px_y as u32);
                            *p = blend(*p, Rgb(fg.0), cover);
                        }
                    });
                }
            }
            baseline += line_h;
        }
    }
}

/// Put `src` on `img`: cut to fill it, or whole and centred. Transparent parts show what's
/// under them.
fn place_image(img: &mut RgbImage, src: &DynamicImage, fit: ImageFit) {
    let (w, h) = img.dimensions();
    let sized = match fit {
        ImageFit::Fill => src.resize_to_fill(w, h, imageops::FilterType::Lanczos3),
        ImageFit::Fit => src.resize(w, h, imageops::FilterType::Lanczos3),
    }
    .to_rgba8();
    let (x0, y0) = (
        (w.saturating_sub(sized.width())) / 2,
        (h.saturating_sub(sized.height())) / 2,
    );
    for (x, y, p) in sized.enumerate_pixels() {
        let [r, g, b, a] = p.0;
        if a > 0 && x0 + x < w && y0 + y < h {
            let under = img.get_pixel_mut(x0 + x, y0 + y);
            *under = blend(*under, Rgb([r, g, b]), a as f32 / 255.0);
        }
    }
}

/// Darken rows `y0..y1`, under text.
fn darken(img: &mut RgbImage, y0: u32, y1: u32) {
    for (_, y, p) in img.enumerate_pixels_mut() {
        if y >= y0 && y < y1 {
            p.0 = p.0.map(|c| (c as u16 * 3 / 5) as u8);
        }
    }
}

/// The mark in a key's corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dot {
    /// The key's app is open, or what it does is on.
    Green,
    /// The audience sees or hears it: on air, recording, muted.
    Red,
}

/// A dot in the top right corner, ringed in black so it shows on any picture.
fn draw_dot(img: &mut RgbImage, dot: Dot) {
    let fill: [f32; 3] = match dot {
        Dot::Green => [52.0, 211.0, 96.0],
        Dot::Red => [255.0, 59.0, 48.0],
    };
    let (w, h) = (img.width() as f32, img.height() as f32);
    let r = w.min(h) * 0.075;
    let ring = r * 1.45;
    let (cx, cy) = (w - ring - 2.0, ring + 2.0);
    let edge = (ring * 2.0 + 4.0) as u32;
    for y in 0..edge.min(img.height()) {
        for x in img.width().saturating_sub(edge)..img.width() {
            let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy);
            // How much of the pixel is inside: a soft edge one pixel wide.
            let outer = (ring - d + 0.5).clamp(0.0, 1.0);
            let inner = (r - d + 0.5).clamp(0.0, 1.0);
            let px = img.get_pixel_mut(x, y);
            for (c, fill) in px.0.iter_mut().zip(fill) {
                let under = f32::from(*c) * (1.0 - outer);
                *c = (under * (1.0 - inner) + fill * inner).round() as u8;
            }
        }
    }
}

/// The mark on a key whose action didn't work: a red disc with a "!" in its top right corner.
pub fn draw_trouble(img: &mut RgbImage) {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let r = w.min(h) * 0.17;
    let (cx, cy) = (w - r - 2.0, r + 2.0);
    // The "!": a bar and a dot, as distances from the disc's centre in parts of its radius.
    let inked = |x: f32, y: f32| {
        let bar = x.abs() < 0.14 && (-0.58..0.18).contains(&y);
        bar || (x.abs() < 0.15 && (0.36..0.64).contains(&y))
    };
    for y in 0..((r * 2.0 + 4.0) as u32).min(img.height()) {
        for x in img.width().saturating_sub((r * 2.0 + 4.0) as u32)..img.width() {
            // Four points a pixel, each way: soft edges.
            let (mut disc, mut ink) = (0.0, 0.0);
            for sub in 0..16 {
                let px = x as f32 + ((sub % 4) as f32 + 0.5) / 4.0 - cx;
                let py = y as f32 + ((sub / 4) as f32 + 0.5) / 4.0 - cy;
                if px.hypot(py) < r {
                    disc += 1.0 / 16.0;
                    if inked(px / r, py / r) {
                        ink += 1.0 / 16.0;
                    }
                }
            }
            let px = img.get_pixel_mut(x, y);
            for (c, red) in px.0.iter_mut().zip([229.0, 57.0, 53.0]) {
                let under = f32::from(*c) * (1.0 - disc);
                *c = (under + red * (disc - ink) + 255.0 * ink).round() as u8;
            }
        }
    }
}

/// Draw `ch` from `font` centred on `centre`, its larger side `size` pixels, in `color`.
fn draw_icon(
    img: &mut RgbImage,
    font: &FontVec,
    ch: char,
    centre: (f32, f32),
    size: f32,
    color: Color,
    alpha: f32,
) {
    let id = font.glyph_id(ch);
    // Icon fonts pad their glyphs differently: measure, then draw at the size that makes the
    // shape itself `size` across, so icons from different fonts match.
    let Some(probe) = font.outline_glyph(id.with_scale_and_position(100.0, point(0.0, 0.0))) else {
        return;
    };
    let b = probe.px_bounds();
    let extent = b.width().max(b.height());
    if extent <= 0.0 || size <= 0.0 {
        return;
    }
    let px = 100.0 * size / extent;
    let Some(outline) = font.outline_glyph(id.with_scale_and_position(px, point(0.0, 0.0))) else {
        return;
    };
    let b = outline.px_bounds();
    let x0 = (centre.0 - b.width() / 2.0).round() as i32;
    let y0 = (centre.1 - b.height() / 2.0).round() as i32;
    let (w, h) = (img.width() as i32, img.height() as i32);
    outline.draw(|gx, gy, cover| {
        let (x, y) = (x0 + gx as i32, y0 + gy as i32);
        if (0..w).contains(&x) && (0..h).contains(&y) {
            let p = img.get_pixel_mut(x as u32, y as u32);
            *p = blend(*p, Rgb(color.0), cover * alpha);
        }
    });
}

/// Draw `pic` centred on `centre`, its larger side `size` pixels, over what's there.
fn draw_picture(img: &mut RgbImage, pic: &RgbaImage, centre: (f32, f32), size: f32, alpha: f32) {
    let (pw, ph) = pic.dimensions();
    if pw == 0 || ph == 0 || size < 1.0 {
        return;
    }
    let scale = size / pw.max(ph) as f32;
    let (w, h) = (
        ((pw as f32 * scale).round() as u32).max(1),
        ((ph as f32 * scale).round() as u32).max(1),
    );
    let small = imageops::resize(pic, w, h, imageops::FilterType::CatmullRom);
    let x0 = (centre.0 - w as f32 / 2.0).round() as i64;
    let y0 = (centre.1 - h as f32 / 2.0).round() as i64;
    for (x, y, p) in small.enumerate_pixels() {
        let (tx, ty) = (x0 + i64::from(x), y0 + i64::from(y));
        if tx < 0 || ty < 0 || tx >= i64::from(img.width()) || ty >= i64::from(img.height()) {
            continue;
        }
        let a = f32::from(p.0[3]) / 255.0 * alpha;
        let under = img.get_pixel_mut(tx as u32, ty as u32);
        *under = blend(*under, Rgb([p.0[0], p.0[1], p.0[2]]), a);
    }
}

/// The pause sign, `size` pixels tall, centred on (`cx`, `cy`).
fn pause_bars(img: &mut RgbImage, cx: f32, cy: f32, size: f32) {
    let (bar, gap) = (size * 0.3, size * 0.25);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
        let in_bar = fx.abs() >= gap / 2.0 && fx.abs() < gap / 2.0 + bar;
        if in_bar && fy.abs() < size / 2.0 {
            *p = Rgb([255, 255, 255]);
        }
    }
}

/// A filled circle with smooth edges.
fn disc(img: &mut RgbImage, (cx, cy): (f32, f32), r: f32, fill: Rgb<u8>) {
    let (w, h) = img.dimensions();
    let span = |c: f32, most: u32| {
        let from = (c - r - 1.0).max(0.0) as u32;
        from..((c + r + 2.0).max(0.0) as u32).min(most)
    };
    for y in span(cy, h) {
        for x in span(cx, w) {
            let away = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy);
            let p = img.get_pixel_mut(x, y);
            *p = blend(*p, fill, r - away + 0.5);
        }
    }
}

/// A bar with round ends, `r` either side of `y`.
fn pill(img: &mut RgbImage, (from, to): (f32, f32), y: f32, r: f32, fill: Rgb<u8>) {
    let rows = (y - r - 1.0).max(0.0) as u32..((y + r + 2.0) as u32).min(img.height());
    for py in rows {
        for px in from as u32..(to.ceil() as u32).min(img.width()) {
            let x = (px as f32 + 0.5).clamp(from + r, (to - r).max(from + r));
            let away = (px as f32 + 0.5 - x).hypot(py as f32 + 0.5 - y);
            let p = img.get_pixel_mut(px, py);
            *p = blend(*p, fill, r - away + 0.5);
        }
    }
}

/// The arc Settings draws on the dial: three quarters of a circle, open at the bottom, filled
/// clockwise from the lower left to `level` percent.
fn ring(img: &mut RgbImage, level: u8, fill: Rgb<u8>) {
    let (w, h) = img.dimensions();
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let screen = w.min(h) as f32 / 2.0;
    let outer = screen * ARC_OUTER / 76.0;
    let inner = outer - screen * ARC_WIDTH / 76.0;
    let filled = 270.0 * level.min(100) as f32 / 100.0;
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
        let r = (dx * dx + dy * dy).sqrt();
        // Anti-aliased ring edges.
        let cover = (r - inner + 0.5).clamp(0.0, 1.0) * (outer - r + 0.5).clamp(0.0, 1.0);
        if cover <= 0.0 {
            continue;
        }
        // Degrees clockwise from the arc's start, down at the lower left (225° from the top).
        let from_top = dx.atan2(-dy).to_degrees().rem_euclid(360.0);
        let along = (from_top - 225.0).rem_euclid(360.0);
        if along >= 270.0 {
            continue;
        }
        let c = if along < filled { fill } else { ARC_TRACK };
        *p = blend(*p, c, cover);
    }
}

pub(crate) fn blend(under: Rgb<u8>, over: Rgb<u8>, alpha: f32) -> Rgb<u8> {
    let a = alpha.clamp(0.0, 1.0);
    Rgb([0, 1, 2].map(|i| (under.0[i] as f32 * (1.0 - a) + over.0[i] as f32 * a).round() as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_claude_asks_is_shown_in_full_or_not() {
        let r = Renderer::new(None).unwrap();
        let shown = |t: &str| r.asked_face((72, 72), t).is_some();
        assert!(shown("ls") && shown("git push origin main") && shown("npm run build -- --prod"));
        assert!(!shown(&"word ".repeat(30)) && !shown(&"x".repeat(120)));
        // Whatever the breaks, it's all there, and a broken word can't pass for two.
        for text in [
            "cargo test --workspace --locked",
            "rm -rf /home/someone/projects",
        ] {
            let lines = r.break_lines(text, 64.0, 12.0);
            assert!(lines.contains('\n'));
            let back = lines.replace(&format!("{BROKEN}\n"), "").replace('\n', " ");
            assert_eq!(back, text);
        }
        assert_eq!(r.shorten("app", 60.0, 13.0), "app");
        let cut = r.shorten("a-rather-long-project-name", 60.0, 13.0);
        assert!(cut.ends_with('\u{2026}') && cut.starts_with("a-r"), "{cut}");
    }

    fn renderer() -> Option<Renderer> {
        Renderer::new(None).ok()
    }

    #[test]
    fn labels_fit_on_a_key() {
        let Some(r) = renderer() else { return };
        let face = r.key_face(
            (72, 72),
            Color([0, 0, 0]),
            None,
            Some("A very long label"),
            Color([255, 255, 255]),
        );
        assert_eq!(face.dimensions(), (72, 72));
        // Some text was drawn, and nothing touches the outermost pixel ring.
        assert!(face.pixels().any(|p| p.0[0] > 128));
        for x in 0..72 {
            for y in [0, 71] {
                assert_eq!(face.get_pixel(x, y).0, [0, 0, 0]);
                assert_eq!(face.get_pixel(y, x).0, [0, 0, 0]);
            }
        }
    }

    #[test]
    fn the_open_dot_is_a_ringed_green_corner() {
        let Some(r) = renderer() else { return };
        let white = Color([255, 255, 255]);
        let key = |dot| {
            r.face(
                (72, 72),
                &Face {
                    dot,
                    ..Face::plain(white, white)
                },
            )
        };
        let (with, without) = (key(Some(Dot::Green)), key(None));
        assert_ne!(with, key(Some(Dot::Red)));
        if let Some(to) = std::env::var_os("MISTERHUB_DOT") {
            with.save(to).unwrap();
        }
        let green = |p: &Rgb<u8>| p.0[1] > 180 && p.0[0] < 100;
        let dark = |p: &Rgb<u8>| p.0.iter().all(|&c| c < 60);
        assert!(with.pixels().filter(|p| green(p)).count() > 60);
        assert!(with.pixels().filter(|p| dark(p)).count() > 30);
        // Only that corner changes, and not its outermost pixels.
        for (x, y, p) in with.enumerate_pixels() {
            if x < 50 || y > 21 || x == 71 || y == 0 {
                assert_eq!(p, without.get_pixel(x, y), "{x},{y}");
            }
        }
    }

    #[test]
    fn labels_go_where_asked_and_icons_draw() {
        let Some(r) = renderer() else { return };
        let r = r.with_icons(crate::icons::Icons::load());
        let white = Color([255, 255, 255]);
        let lit_rows = |face: &RgbImage| -> Vec<u32> {
            (0..72)
                .filter(|&y| (0..72).any(|x| face.get_pixel(x, y).0[0] > 128))
                .collect()
        };
        // The system's own icon where it has one, and Tabler's, which fill their space
        // differently.
        for name in ["mute", "tabler:volume-off", "tabler:microphone-off"] {
            let icon = crate::icons::IconName::parse(name).unwrap();
            let glyph = r.icons.glyph(&icon).expect(name);
            let face = |label, position| {
                r.face(
                    (72, 72),
                    &Face {
                        icon: Some(glyph.into()),
                        label,
                        position,
                        ..Face::plain(Color([0, 0, 0]), white)
                    },
                )
            };
            // With an icon the label goes to the bottom.
            let bottom = lit_rows(&face(Some("Mute"), None));
            let top = lit_rows(&face(Some("Mute"), Some(LabelPosition::Top)));
            assert!(*bottom.last().unwrap() > 60, "{name}: {bottom:?}");
            assert!(*top.first().unwrap() < 12, "{name}: {top:?}");
            // Icon and label are apart, and it's the same label at either edge.
            let parts = |rows: &[u32]| -> Vec<usize> {
                rows.chunk_by(|a, b| a + 1 == *b)
                    .map(<[u32]>::len)
                    .collect()
            };
            let (b, t) = (parts(&bottom), parts(&top));
            assert_eq!((b.len(), t.len()), (2, 2), "{name}: {bottom:?} {top:?}");
            assert!(b[1].abs_diff(t[0]) <= 1, "{name}: {bottom:?} {top:?}");
            assert!(b[0] > b[1] && t[1] > t[0], "{name}: {bottom:?} {top:?}");
            // The icon alone is centred and drawn.
            let rows = lit_rows(&face(None, None));
            let (first, last) = (rows[0], *rows.last().unwrap());
            assert!(
                (first as i32 + last as i32 - 71).abs() <= 3,
                "{name}: {first}..{last}"
            );
        }
    }

    #[test]
    fn gifs_come_in_frames() {
        use image::codecs::gif::GifEncoder;
        use image::{Delay, Frame, RgbaImage};
        let dir = std::env::temp_dir().join(format!("mh-gif-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("two.gif");
        {
            let mut enc = GifEncoder::new(std::fs::File::create(&path).unwrap());
            for (c, ms) in [([255, 0, 0, 255], 200), ([0, 0, 255, 255], 0)] {
                let img = RgbaImage::from_pixel(300, 150, image::Rgba(c));
                enc.encode_frame(Frame::from_parts(
                    img,
                    0,
                    0,
                    Delay::from_numer_denom_ms(ms, 1),
                ))
                .unwrap();
            }
        }
        let Picture::Moving(frames) = load_picture(&path, (72, 72)).unwrap() else {
            panic!("two frames make an animation");
        };
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].1, Duration::from_millis(200));
        // No delay given: a tenth of a second.
        assert_eq!(frames[1].1, Duration::from_millis(100));
        // Scaled down to just cover a key.
        assert_eq!((frames[0].0.width(), frames[0].0.height()), (144, 72));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Run with MISTERHUB_TEST_GIF=<path> to write a GIF for trying animations on the hub: a
    /// dot going round over changing colours, 16 frames of 80 ms.
    #[test]
    fn write_a_test_gif() {
        use image::codecs::gif::{GifEncoder, Repeat};
        use image::{Delay, Frame, Rgba, RgbaImage};
        let Some(path) = std::env::var_os("MISTERHUB_TEST_GIF") else {
            return;
        };
        let mut enc = GifEncoder::new(std::fs::File::create(path).unwrap());
        enc.set_repeat(Repeat::Infinite).unwrap();
        for i in 0..16 {
            let a = i as f32 / 16.0 * std::f32::consts::TAU;
            let shade = (i * 12) as u8;
            let (cx, cy) = (120.0 + 70.0 * a.sin(), 120.0 - 70.0 * a.cos());
            let img = RgbaImage::from_fn(240, 240, |x, y| {
                let (dx, dy) = (x as f32 - cx, y as f32 - cy);
                if dx * dx + dy * dy < 30.0 * 30.0 {
                    Rgba([255, 255, 255, 255])
                } else {
                    Rgba([40 + shade, 20, 160 - shade / 2, 255])
                }
            });
            enc.encode_frame(Frame::from_parts(
                img,
                0,
                0,
                Delay::from_numer_denom_ms(80, 1),
            ))
            .unwrap();
        }
    }

    #[test]
    fn a_fitted_picture_keeps_the_background_round_it() {
        let Some(r) = renderer() else { return };
        let wide = DynamicImage::ImageRgb8(RgbImage::from_pixel(100, 50, Rgb([255, 0, 0])));
        let face = r.face(
            (72, 72),
            &Face {
                image: Some(&wide),
                fit: ImageFit::Fit,
                ..Face::plain(Color([0, 0, 255]), Color([255, 255, 255]))
            },
        );
        assert_eq!(face.get_pixel(36, 2).0, [0, 0, 255]);
        assert_eq!(face.get_pixel(36, 36).0, [255, 0, 0]);
    }

    #[test]
    fn live_faces_draw() {
        let Some(r) = renderer() else { return };
        let reading = View::Reading {
            value: "42%".into(),
            caption: "CPU".into(),
            level: Some(42),
            dim: false,
            art: Art::Plain,
        };
        let key = r.live_key((72, 72), Color([0, 0, 0]), Color([255, 255, 255]), &reading);
        // The level bar is blue up to 42 % of its width, and not beyond.
        let bar_y = 72 - 6 - 3;
        assert!(key.get_pixel(12, bar_y).0[2] > 200);
        assert!(key.get_pixel(60, bar_y).0[2] < 100);
        // The time in full, on a 12-hour clock too.
        let clock = |value: &str| {
            let view = View::Reading {
                value: value.into(),
                caption: "Tue 16".into(),
                level: None,
                dim: false,
                art: Art::Plain,
            };
            r.live_key((72, 72), Color([0, 0, 0]), Color([255, 255, 255]), &view)
        };
        assert_ne!(clock("12:59 AM"), clock("12:59 PM"));
        let long = View::Playing {
            title: "A title far too long for one line on a round screen".into(),
            artist: "Someone".into(),
            cover: None,
            playing: true,
            track: 1,
        };
        assert_eq!(r.live_screen((240, 240), &long).dimensions(), (240, 240));
        assert_ne!(reading.signature(), long.signature());
    }

    #[test]
    fn what_a_reading_says_can_be_read_on_any_key() {
        let Some(r) = renderer() else { return };
        let white = Color([255, 255, 255]);
        // As before on a dark key.
        let on_black = keystyle::quiet_on(Color([0, 0, 0]), white, 0.6);
        assert!(
            on_black.0.iter().all(|v| (152..=154).contains(v)),
            "{on_black:?}"
        );
        // On orange, its name is lighter than the grey that was lost there.
        let orange = Color([181, 91, 0]);
        assert!(keystyle::quiet_on(orange, white, 0.6).0[1] > 215);
        // A bar as blue as the key is drawn as the title is.
        let reading = |value: &str| View::Reading {
            value: value.into(),
            caption: "TIMER".into(),
            level: Some(100),
            dim: false,
            art: Art::Plain,
        };
        let key = r.live_key((72, 72), Color(ACCENT.0), white, &reading("65%"));
        assert_eq!(*key.get_pixel(12, 72 - 9), Rgb([255; 3]));
        // Nothing comes near the dial's arc, however long the time left is.
        for value in ["100", "25:00", "1:30:00"] {
            let img = r.live_screen((240, 240), &reading(value));
            let s = 240.0 / 152.0;
            for (x, y, p) in img.enumerate_pixels() {
                let far = (x as f32 - 119.5).hypot(y as f32 - 119.5) / s;
                if far > ARC_OUTER - ARC_WIDTH - 2.5 && far < ARC_OUTER - ARC_WIDTH - 1.0 {
                    assert!(p.0[1] < 60, "{value} at {x}, {y}: {p:?}");
                }
            }
        }
    }

    #[test]
    fn a_title_over_a_picture_is_white_on_a_light_key_too() {
        let Some(r) = renderer() else { return };
        let white = Color([255, 255, 255]);
        let picture = DynamicImage::ImageRgb8(RgbImage::from_pixel(72, 72, Rgb([20, 20, 30])));
        for style in [KeyStyle::Classic, KeyStyle::Gradient] {
            let skin = Skin {
                style,
                color: Some(white),
                text: None,
                icon: None,
            };
            let face = |image| {
                r.face(
                    (72, 72),
                    &Face {
                        image,
                        label: Some("Title"),
                        position: Some(LabelPosition::Bottom),
                        skin: Some(skin),
                        ..Face::plain(white, skin.fg())
                    },
                )
            };
            let light = |img: &RgbImage| img.pixels().filter(|p| p[1] > 200).count();
            assert!(
                light(&face(Some(&picture))) > 20,
                "{style:?}: gone on the picture"
            );
            let on_key = face(None);
            assert!(
                on_key.pixels().any(|p| p[1] < 60),
                "{style:?}: gone on the key"
            );
        }
    }

    #[test]
    fn volume_ring_fills_clockwise() {
        let Some(r) = renderer() else { return };
        let img = r.volume_screen((240, 240), 40, false);
        // 40 % of the arc from the lower left reaches past 9 o'clock but not to 12; the bottom
        // stays open.
        let ring_mid = 120.0 * (ARC_OUTER - ARC_WIDTH / 2.0) / 76.0;
        let left = img.get_pixel((120.0 - ring_mid) as u32, 120);
        let top = img.get_pixel(120, (120.0 - ring_mid) as u32);
        let bottom = img.get_pixel(120, (120.0 + ring_mid) as u32);
        assert_eq!(*left, ARC_FILL, "{left:?}");
        assert_eq!(*top, ARC_TRACK, "{top:?}");
        assert!(bottom.0[2] < 20, "{bottom:?}");
    }

    #[test]
    fn a_menu_shows_its_line_and_where_it_is() {
        let Some(r) = renderer() else { return };
        let lines = [
            ("Mute the mic", None),
            ("Work", None),
            ("Games", None),
            ("", None),
        ];
        let at = |i, pressed| r.menu_screen((240, 240), &lines, i, pressed, KeyStyle::Classic);
        // The dot for the first line is at the top, for the second at the right.
        assert_eq!(at(0, false).get_pixel(120, 10).0, ARC_FILL.0);
        assert_eq!(at(1, false).get_pixel(229, 120).0, ARC_FILL.0);
        assert_ne!(at(0, false), at(1, false));
        assert_ne!(at(0, false), at(0, true));
        // Gone past the end, or empty: nothing to draw, and no trouble.
        r.menu_screen((240, 240), &lines, 9, false, KeyStyle::Classic);
        r.menu_screen((240, 240), &[], 0, false, KeyStyle::Glow);
        if let Ok(dir) = std::env::var("MISTERHUB_PICTURES") {
            at(1, false).save(format!("{dir}/menu.png")).unwrap();
            at(1, true).save(format!("{dir}/menu-pressed.png")).unwrap();
        }
    }
}
