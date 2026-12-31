//! The key styles a profile can choose: Solid, Soft Gradient and Glow. Keys of a profile that
//! chose none look as they always have (drawn in [`crate::render`]).
//!
//! In a style, writing and icons turn dark on light colours, icons are MisterHUB's own solid
//! ones, readings are gauges or graphs, and the weather is a picture. Everything is laid out for
//! a key 72 across and a dial 240 across, and drawn as SVG, which the plugins' pictures use too.

use ab_glyph::{Font, FontVec, OutlineCurve};
use image::{Rgb, RgbImage, imageops};

use crate::config::{Color, Gauge, KeyStyle};
use crate::icons::Solid;
use crate::render::{Renderer, View, blend};

/// What a reading is of, for drawing it as more than a number.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Art {
    #[default]
    Plain,
    /// A load, which is nothing to worry about until it's high, and how it went (oldest
    /// first), when a graph shows it.
    Load(Vec<u8>),
    Temperature,
    /// A WMO weather code, and whether it's night there.
    Weather(u8, bool),
    /// What a Claude Code session is doing.
    Claude(crate::claude::State),
}

const WHITE: Color = Color([255, 255, 255]);
const INK: Color = Color([26, 18, 6]);
/// A gauge at rest, then as a load or temperature climbs.
const CALM: Color = Color([69, 196, 214]);
const BUSY: Color = Color([255, 176, 32]);
const HOT: Color = Color([255, 90, 79]);

/// How much light `c` gives off, as WCAG counts it: 0 (black) to 1.
fn luminance(c: Color) -> f32 {
    let [r, g, b] = c.0.map(|v| {
        let v = f32::from(v) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// WCAG's contrast between two colours, 1 to 21.
fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// White, or near black where white would be hard to read on `bg`.
pub fn ink_on(bg: Color) -> Color {
    if contrast(WHITE, bg) < 3.0 {
        INK
    } else {
        WHITE
    }
}

/// `fg` toned down on `bg`, for what matters less: `t` of it, or as much more as it takes to be
/// read there.
pub fn quiet_on(bg: Color, fg: Color, t: f32) -> Color {
    let mut t = t;
    while t < 1.0 && contrast(mix(bg, fg, t), bg) < 4.5 {
        t += 0.05;
    }
    mix(bg, fg, t.min(1.0))
}

/// Whether `c` stands out on `bg`, as a bar or a line.
pub fn stands_out(c: Color, bg: Color) -> bool {
    contrast(c, bg) >= 2.0
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color(blend(Rgb(a.0), Rgb(b.0), t).0)
}

/// `c`'s hue, bright enough to shine on black. Greys stay grey, light.
fn vivid(c: Color) -> Color {
    let [r, g, b] = c.0.map(|v| f32::from(v) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    if d < 0.06 {
        return mix(c, WHITE, (0.86 - max).max(0.0));
    }
    let hue = 60.0
        * if max == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
    // Blue and violet look darker than they measure, and a full green glares.
    let (s, l) = match hue {
        225.0..320.0 => (0.92, 0.7),
        80.0..170.0 => (0.62, 0.6),
        _ => (0.86, 0.6),
    };
    let a = s * f32::min(l, 1.0 - l);
    Color([0.0, 8.0, 4.0].map(|n| {
        let k = (n + hue / 30.0) % 12.0;
        let v = l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (v * 255.0).round() as u8
    }))
}

/// A key's colours in its profile's style.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Skin {
    pub style: KeyStyle,
    /// The key's colour; none for a key that has none, whose background is the style's own.
    pub color: Option<Color>,
    /// Text colour, when one was chosen.
    pub text: Option<Color>,
    /// Icon colour, when one was chosen.
    pub icon: Option<Color>,
}

impl Skin {
    /// The key's colour, unless it's none or black.
    fn tint(&self) -> Option<Color> {
        self.color.filter(|c| c.0 != [0, 0, 0])
    }

    /// The colour under the writing, for choosing what reads on it.
    fn under(&self) -> Color {
        match self.style {
            KeyStyle::Glow => Color([5, 5, 7]),
            _ => self.tint().unwrap_or(Color([0, 0, 0])),
        }
    }

    pub fn fg(&self) -> Color {
        self.text.unwrap_or(match self.style {
            // White as it always was, but where it would be gone: on white, or yellow.
            KeyStyle::Classic if contrast(WHITE, self.under()) >= 2.0 => WHITE,
            _ => ink_on(self.under()),
        })
    }

    pub fn icon(&self) -> Color {
        self.icon
            .unwrap_or_else(|| match (self.style, self.tint(), self.text) {
                (KeyStyle::Glow, Some(c), _) => vivid(c),
                _ => self.fg(),
            })
    }

    /// Fill `img` with the key's background.
    pub fn paint(&self, img: &mut RgbImage) {
        let (w, h) = (img.width() as f32, img.height() as f32);
        match self.style {
            KeyStyle::Classic | KeyStyle::Solid => {
                let c = Rgb(self.color.unwrap_or(Color([0, 0, 0])).0);
                img.pixels_mut().for_each(|p| *p = c);
            }
            KeyStyle::Gradient => {
                let black = Color([0, 0, 0]);
                let (top, bottom) = match self.tint() {
                    None => (Color([43, 43, 51]), Color([12, 12, 15])),
                    // A light colour shaded far would turn to mud: amber goes brown.
                    Some(c) if ink_on(c) != WHITE => (mix(c, WHITE, 0.24), mix(c, black, 0.08)),
                    Some(c) => (mix(c, WHITE, 0.16), mix(c, black, 0.34)),
                };
                // Down, and a little to the right.
                let (dx, dy) = (0.35, 1.0);
                for (x, y, p) in img.enumerate_pixels_mut() {
                    let at = ((x as f32 + 0.5) / w * dx + (y as f32 + 0.5) / h * dy)
                        / (dx * dx + dy * dy);
                    *p = blend(Rgb(top.0), Rgb(bottom.0), at);
                }
            }
            KeyStyle::Glow => {
                let (c, strength) = match self.tint() {
                    Some(c) => (vivid(c), 0.5),
                    None => (Color([201, 201, 214]), 0.13),
                };
                for (x, y, p) in img.enumerate_pixels_mut() {
                    let d = ((x as f32 + 0.5) / w - 0.5).hypot((y as f32 + 0.5) / h - 0.42);
                    *p = blend(
                        Rgb([5, 5, 7]),
                        Rgb(c.0),
                        strength * (1.0 - d / 0.66).max(0.0),
                    );
                }
            }
        }
    }

    /// The colour of a gauge at `level`: calm, then amber, then red as a load climbs. On a key
    /// with a colour of its own it's the text's colour, unless amber or red shows there.
    fn gauge(&self, level: u8, art: &Art) -> Color {
        let glow = self.style == KeyStyle::Glow;
        let own = self.tint().is_some();
        if let Some(c) = alarm(level, art)
            && (glow || !own || contrast(c, self.under()) > 2.0)
        {
            return c;
        }
        match self.tint() {
            _ if self.text.is_some() => self.fg(),
            Some(c) if glow => vivid(c),
            Some(_) => self.fg(),
            None => CALM,
        }
    }
}

/// Amber or red for a load or temperature that's high.
fn alarm(level: u8, art: &Art) -> Option<Color> {
    let (busy, hot) = match art {
        Art::Load(_) => (70, 90),
        Art::Temperature => (70, 85),
        _ => return None,
    };
    (level >= busy).then_some(if level >= hot { HOT } else { BUSY })
}

fn hex(c: Color) -> String {
    let [r, g, b] = c.0;
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Draw `body`, SVG on a square `side` units across, over all of `img`.
fn lay(img: &mut RgbImage, side: f32, body: &str) {
    let (w, h) = img.dimensions();
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {side} {side}">{body}</svg>"#
    );
    let Some(over) = crate::plugins::draw::svg(svg.as_bytes(), w, h, None) else {
        return;
    };
    for (p, o) in img.pixels_mut().zip(over.pixels()) {
        let [r, g, b, a] = o.0;
        if a > 0 {
            *p = blend(*p, Rgb([r, g, b]), f32::from(a) / 255.0);
        }
    }
}

/// Icon `s` as SVG, `size` across and centred on `centre`.
fn icon_svg(s: &Solid, centre: (f32, f32), size: f32, color: Color, alpha: f32) -> String {
    // The icons fill about 27 of their 32 units.
    let k = size / 27.0;
    let (x, y) = (centre.0 - 16.0 * k, centre.1 - 16.0 * k);
    let c = hex(color);
    let line = r#"fill="none" stroke-linecap="round" stroke-linejoin="round""#;
    let mut mask = String::new();
    if s.cut.is_some() || s.slash.is_some() {
        mask += r##"<mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="32" height="32"><rect width="32" height="32" fill="#fff"/>"##;
        for (d, wide) in [(&s.cut, 3.0), (&s.slash, 8.5)] {
            if let Some(d) = d {
                mask += &format!(r##"<path d="{d}" {line} stroke="#000" stroke-width="{wide}"/>"##);
            }
        }
        mask += "</mask>";
    }
    let masked = if mask.is_empty() {
        ""
    } else {
        r#" mask="url(#m)""#
    };
    let stroke = |d: &Option<String>| {
        d.as_ref().map_or(String::new(), |d| {
            format!(r#"<path d="{d}" {line} stroke="{c}" stroke-width="3.2"/>"#)
        })
    };
    let fill = s.fill.as_ref().map_or(String::new(), |d| {
        format!(r#"<path d="{d}" fill="{c}" fill-rule="evenodd"/>"#)
    });
    format!(
        r#"<g transform="translate({x} {y}) scale({k})" opacity="{alpha}">{mask}<g{masked}>{fill}{}</g>{}</g>"#,
        stroke(&s.stroke),
        stroke(&s.slash)
    )
}

/// Draw solid icon `s` on `img`, `size` pixels across and centred on `centre`.
pub fn draw_solid(
    img: &mut RgbImage,
    s: &Solid,
    centre: (f32, f32),
    size: f32,
    color: Color,
    alpha: f32,
) {
    lay_square(img, &icon_svg(s, centre, size, color, alpha));
}

/// Draw character `ch` of `font`, an icon made of lines, with the lines made thicker to go with
/// the solid icons, `size` pixels across and centred on `centre`.
pub fn draw_lines(
    img: &mut RgbImage,
    font: &FontVec,
    ch: char,
    centre: (f32, f32),
    size: f32,
    color: Color,
    alpha: f32,
) {
    if let Some(svg) = lines_svg(font, ch, centre, size, color, alpha) {
        lay_square(img, &svg);
    }
}

/// How much thicker Tabler's lines get, in ems: theirs are 2 of 24 wide.
pub const THICKER: f32 = 0.6 / 24.0;

fn lines_svg(
    font: &FontVec,
    ch: char,
    centre: (f32, f32),
    size: f32,
    color: Color,
    alpha: f32,
) -> Option<String> {
    let outline = font.outline(font.glyph_id(ch))?;
    let em = font.units_per_em()?;
    let mut d = String::new();
    let mut at = None;
    let (mut min, mut max) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    let mut go = |d: &mut String, how: &str, points: &[ab_glyph::Point]| {
        *d += how;
        for p in points {
            // A font's y goes up.
            let (x, y) = (p.x / em, -p.y / em);
            min = (min.0.min(x), min.1.min(y));
            max = (max.0.max(x), max.1.max(y));
            *d += &format!("{x:.4} {y:.4} ");
        }
    };
    for curve in &outline.curves {
        let (from, how, points) = match *curve {
            OutlineCurve::Line(a, b) => (a, "L", vec![b]),
            OutlineCurve::Quad(a, b, c) => (a, "Q", vec![b, c]),
            OutlineCurve::Cubic(a, b, c, e) => (a, "C", vec![b, c, e]),
        };
        if at != Some(from) {
            go(&mut d, if at.is_some() { "zM" } else { "M" }, &[from]);
        }
        go(&mut d, how, &points);
        at = points.last().copied();
    }
    let extent = (max.0 - min.0).max(max.1 - min.1) + THICKER;
    if at.is_none() || extent <= THICKER || size <= 0.0 {
        return None;
    }
    let k = size / extent;
    let x = centre.0 - (min.0 + max.0) / 2.0 * k;
    let y = centre.1 - (min.1 + max.1) / 2.0 * k;
    let c = hex(color);
    Some(format!(
        r#"<g transform="translate({x} {y}) scale({k})" opacity="{alpha}"><path d="{d}z" fill="{c}" stroke="{c}" stroke-width="{THICKER}" stroke-linejoin="round"/></g>"#
    ))
}

/// Draw `body`, SVG in `img`'s own pixels, over `img`.
fn lay_square(img: &mut RgbImage, body: &str) {
    // Drawn on a square, so a wider picture doesn't stretch it.
    let side = img.width().max(img.height());
    let mut square = RgbImage::new(side, side);
    imageops::overlay(&mut square, img, 0, 0);
    lay(&mut square, side as f32, body);
    imageops::overlay(img, &square, 0, 0);
}

/// Three quarters of a circle, open at the bottom, filled clockwise to `level` percent.
fn ring((cx, cy): (f32, f32), r: f32, wide: f32, level: u8, fill: Color, track: Color) -> String {
    let long = std::f32::consts::TAU * r * 0.75;
    let done = long * f32::from(level.min(100)) / 100.0;
    let arc = |c: Color, alpha: f32, dash: f32| {
        format!(
            r#"<circle cx="{cx}" cy="{cy}" r="{r}" stroke="{}" stroke-opacity="{alpha}" stroke-dasharray="{dash} 9999"/>"#,
            hex(c)
        )
    };
    format!(
        r#"<g fill="none" stroke-width="{wide}" stroke-linecap="round" transform="rotate(135 {cx} {cy})">{}{}</g>"#,
        arc(track, 0.17, long),
        if level > 0 {
            arc(fill, 1.0, done.max(0.1))
        } else {
            String::new()
        }
    )
}

/// The sky for WMO weather code `code`, about 44 units wide and centred on (0, 0).
fn sky(code: u8, night: bool, ink: Color) -> String {
    let gold = r##"fill="#ffc53d""##;
    let moon = |x: f32, y: f32, k: f32| {
        format!(
            r##"<path transform="translate({x} {y}) scale({k})" d="M4.5-13.2A13.5 13.5 0 1 0 13.2 4.5 11 11 0 0 1 4.5-13.2z" fill="#e8e3ff"/>"##
        )
    };
    let sun = |x: f32, y: f32, r: f32| {
        let rays: String = (0..8)
            .map(|i| {
                format!(
                    r#"<path d="M0-{}v-{}" transform="rotate({})"/>"#,
                    r * 1.38,
                    r * 0.3,
                    i * 45
                )
            })
            .collect();
        format!(
            r##"<g transform="translate({x} {y})"><circle r="{r}" {gold}/><g stroke="#ffc53d" stroke-width="{}" stroke-linecap="round">{rays}</g></g>"##,
            r * 0.25
        )
    };
    // On a light key a white cloud needs a darker one's outline to be seen.
    let cloud = |y: f32, c: &str| {
        let edge = if ink == WHITE {
            String::new()
        } else {
            r##" stroke="#1a1206" stroke-opacity=".28" stroke-width="1.5""##.into()
        };
        format!(
            r#"<path transform="translate(-20 {y})" d="M9 21A8.5 8.5 0 0 1 9.8 4 11.5 11.5 0 0 1 31.5 7.3 7 7 0 0 1 32.5 21z" fill="{c}"{edge}/>"#
        )
    };
    let light = "#eef1f7";
    let grey = "#c3cad8";
    let drops = |xs: &[f32], long: f32| {
        xs.iter()
            .map(|x| {
                format!(
                    r##"<path d="M{x} 11l-{} {long}" stroke="#5ab4ff" stroke-width="3" stroke-linecap="round"/>"##,
                    long * 0.35
                )
            })
            .collect::<String>()
    };
    let flakes = |xs: &[(f32, f32)]| {
        xs.iter()
            .map(|(x, y)| format!(r##"<circle cx="{x}" cy="{y}" r="2.2" fill="#d6ebff"/>"##))
            .collect::<String>()
    };
    match code {
        0 | 1 if night => moon(0.0, 0.0, 1.15),
        0 | 1 => sun(0.0, 0.0, 10.5),
        2 => {
            let behind = if night {
                moon(9.0, -6.0, 0.75)
            } else {
                sun(9.0, -6.0, 8.0)
            };
            behind + &cloud(-6.0, light)
        }
        45 | 48 => {
            let bars: String = [(-15.0, 8.0, 27.0), (-10.0, 14.0, 24.0)]
                .iter()
                .map(|(x, y, w)| {
                    format!(
                        r#"<path d="M{x} {y}h{w}" stroke="{grey}" stroke-width="3.2" stroke-linecap="round"/>"#
                    )
                })
                .collect();
            cloud(-17.0, light) + &bars
        }
        51..=57 => cloud(-15.0, light) + &drops(&[-6.0, 6.0], 4.0),
        61..=67 | 80..=82 => cloud(-15.0, grey) + &drops(&[-9.0, 1.0, 11.0], 6.5),
        71..=77 | 85 | 86 => {
            cloud(-15.0, light) + &flakes(&[(-10.0, 11.0), (0.0, 16.0), (10.0, 11.0)])
        }
        95..=99 => {
            cloud(-15.0, grey) + &format!(r#"<path d="M3 1l-9 11h6l-3 9 11-13H2l5-7z" {gold}/>"#)
        }
        _ => cloud(-10.0, light),
    }
}

/// Where a line of text starts from.
#[derive(Clone, Copy)]
enum Side {
    Left,
    Middle,
    Right,
}

/// A line to write: its size as CSS counts it, and the most room it has.
struct Line<'a> {
    text: &'a str,
    size: f32,
    room: f32,
}

impl Renderer {
    /// Write a line whose capitals and digits are centred on `y`, `k` pixels to the unit.
    fn write(
        &self,
        img: &mut RgbImage,
        k: f32,
        (x, y): (f32, f32),
        line: &Line,
        side: Side,
        c: Color,
    ) {
        let em = self.css_px(1.0);
        let text = line.text.trim();
        let mut size = line.size;
        while size > line.size * 0.55 && self.measure(text, size * em).0 > line.room {
            size -= 0.5;
        }
        let wide = self.measure(text, size * em).0.min(line.room);
        let cx = match side {
            Side::Left => x + wide / 2.0,
            Side::Middle => x,
            Side::Right => x - wide / 2.0,
        };
        // The text drawing centres the whole line; capitals sit a little above its middle.
        let cy = y + (0.35 * size - self.above_middle(size * em));
        self.draw_text_in(
            img,
            text,
            cx * k,
            cy * k,
            // A hair more than it needs, so rounding doesn't cut it short.
            (line.room + 0.5) * k,
            size * em * k,
            c,
        );
    }

    /// A live key in a style: `view` as `gauge` draws it.
    pub fn styled_live_key(
        &self,
        (w, h): (u32, u32),
        skin: &Skin,
        gauge: Option<Gauge>,
        view: &View,
    ) -> RgbImage {
        let mut img = RgbImage::new(w, h);
        skin.paint(&mut img);
        let k = w as f32 / 72.0;
        let fg = skin.fg();
        let soft = |img: &RgbImage| quiet_on(Color(img.get_pixel(w / 2, h * 5 / 6).0), fg, 0.72);
        match view {
            View::Reading {
                value,
                caption,
                level,
                dim,
                art,
            } => {
                let quiet = soft(&img);
                let main = if *dim { quiet } else { fg };
                let caption = &crate::i18n::tr(caption);
                let text = |text, size, room| Line { text, size, room };
                if let Art::Weather(code, night) = art {
                    let sky = sky(*code, *night, ink_on(skin.under()));
                    lay(
                        &mut img,
                        72.0,
                        &format!(r#"<g transform="translate(36 23)">{sky}</g>"#),
                    );
                    self.write(
                        &mut img,
                        k,
                        (37.0, 56.0),
                        &text(value, 21.0, 62.0),
                        Side::Middle,
                        fg,
                    );
                    return img;
                }
                let history = match art {
                    Art::Load(h) if gauge == Some(Gauge::Graph) && level.is_some() => Some(h),
                    _ => None,
                };
                if let (Some(history), Some(level)) = (history, level) {
                    let c = hex(skin.gauge(*level, art));
                    lay(&mut img, 72.0, &graph(history, &c));
                    self.write(
                        &mut img,
                        k,
                        (6.0, 17.0),
                        &text(value, 18.0, 35.0),
                        Side::Left,
                        fg,
                    );
                    self.write(
                        &mut img,
                        k,
                        (67.0, 17.0),
                        &text(caption, 10.0, 21.0),
                        Side::Right,
                        quiet,
                    );
                } else if let Some(level) = level {
                    let c = if *dim { quiet } else { skin.gauge(*level, art) };
                    // A short name sits in the ring's opening; a longer one has a line of its own.
                    let short = self.measure(caption, 11.5 * self.css_px(1.0)).0 <= 29.0;
                    let (cy, r, name) = if short {
                        (36.5, 26.5, 60.0)
                    } else {
                        (31.0, 23.0, 61.5)
                    };
                    lay(&mut img, 72.0, &ring((36.0, cy), r, 6.0, *level, c, fg));
                    let number = value.trim_end_matches('%');
                    // The degree sign hangs out to the right, so the number is in the middle.
                    let x = if number.ends_with('\u{b0}') {
                        38.0
                    } else {
                        36.0
                    };
                    let number = text(number, 20.0, r * 2.0 - 12.0);
                    self.write(&mut img, k, (x, cy), &number, Side::Middle, main);
                    let caption = text(caption, 11.5, if short { 30.0 } else { 64.0 });
                    self.write(&mut img, k, (36.0, name), &caption, Side::Middle, quiet);
                } else {
                    let (time, half) = halves(value);
                    let (y, date) = if half.is_some() {
                        (35.0, 58.0)
                    } else {
                        (29.5, 53.0)
                    };
                    if let Some(half) = half {
                        let half = text(half, 11.0, 62.0);
                        self.write(&mut img, k, (36.0, 13.0), &half, Side::Middle, quiet);
                    }
                    let time = text(time, 25.0, 65.0);
                    self.write(&mut img, k, (36.0, y), &time, Side::Middle, main);
                    let caption = text(caption, 12.0, 64.0);
                    self.write(&mut img, k, (36.0, date), &caption, Side::Middle, quiet);
                }
            }
            View::Playing {
                title,
                cover: None,
                playing,
                ..
            } => {
                let quiet = soft(&img);
                if let Some(note) = Solid::named("music") {
                    let c = if *playing { skin.icon() } else { quiet };
                    lay(&mut img, 72.0, &icon_svg(note, (36.0, 27.0), 34.0, c, 1.0));
                }
                let title = Line {
                    text: title,
                    size: 12.0,
                    room: 64.0,
                };
                let c = if *playing { fg } else { quiet };
                self.write(&mut img, k, (36.0, 58.0), &title, Side::Middle, c);
            }
            // The cover fills the key in every style.
            View::Playing { .. } => return self.live_key((w, h), Color([0, 0, 0]), WHITE, view),
        }
        img
    }

    /// The round screen in a style.
    pub fn styled_live_screen(&self, (w, h): (u32, u32), view: &View) -> RgbImage {
        let View::Reading {
            value,
            caption,
            level,
            dim,
            art,
        } = view
        else {
            // The cover and its words are as they were.
            return self.live_screen((w, h), view);
        };
        let mut img = RgbImage::from_pixel(w, h, Rgb([5, 5, 6]));
        let k = w as f32 / 240.0;
        let quiet = Color([168, 168, 178]);
        let main = if *dim { quiet } else { WHITE };
        let caption = &crate::i18n::tr(caption);
        let text = |text, size, room| Line { text, size, room };
        if let Art::Weather(code, night) = art {
            let sky = sky(*code, *night, WHITE);
            let sky = format!(r#"<g transform="translate(120 78) scale(2.3)">{sky}</g>"#);
            lay(&mut img, 240.0, &sky);
            let value = text(value, 58.0, 170.0);
            self.write(&mut img, k, (126.0, 158.0), &value, Side::Middle, main);
            let caption = text(caption, 19.0, 130.0);
            self.write(&mut img, k, (120.0, 203.0), &caption, Side::Middle, quiet);
        } else if let Some(level) = level {
            let c = if *dim {
                Color([120, 124, 132])
            } else {
                alarm(*level, art).unwrap_or(CALM)
            };
            lay(
                &mut img,
                240.0,
                &ring((120.0, 120.0), 105.0, 13.0, *level, c, WHITE),
            );
            let value = text(value, 84.0, 168.0);
            self.write(&mut img, k, (120.0, 108.0), &value, Side::Middle, main);
            let caption = text(caption, 21.0, 130.0);
            self.write(&mut img, k, (120.0, 172.0), &caption, Side::Middle, quiet);
        } else {
            let (time, half) = halves(value);
            if let Some(half) = half {
                let half = text(half, 22.0, 120.0);
                self.write(&mut img, k, (120.0, 58.0), &half, Side::Middle, quiet);
            }
            let time = text(time, 72.0, 208.0);
            self.write(&mut img, k, (120.0, 112.0), &time, Side::Middle, main);
            let caption = text(caption, 20.0, 176.0);
            self.write(&mut img, k, (120.0, 168.0), &caption, Side::Middle, quiet);
        }
        img
    }
}

/// A time such as "2:05 PM" as its digits and its half of the day; other text whole.
fn halves(value: &str) -> (&str, Option<&str>) {
    match value.trim().split_once([' ', '\u{a0}', '\u{202f}']) {
        Some((a, b)) if a.contains(':') && !b.contains(':') => (a, Some(b.trim())),
        Some((a, b)) if b.contains(':') && !a.contains(':') => (b.trim(), Some(a)),
        _ => (value, None),
    }
}

/// How a load went, along the bottom of a key, the newest at the right.
fn graph(history: &[u8], color: &str) -> String {
    // A steady width, so the line moves along rather than squeezing up as it fills.
    let step = 72.0 / (crate::live::HISTORY - 1) as f32;
    let start = 72.0 - step * history.len().saturating_sub(1) as f32;
    let at = |i: usize, v: u8| {
        let y = 68.5 - f32::from(v.min(100)) * 0.38;
        format!("{:.1} {y:.1}", start + step * i as f32)
    };
    let line = history
        .iter()
        .enumerate()
        .map(|(i, &v)| at(i, v))
        .collect::<Vec<_>>()
        .join("L");
    if history.len() < 2 {
        return format!(r#"<path d="M0 68.5H72" stroke="{color}" stroke-width="2.6"/>"#);
    }
    format!(
        r#"<defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{color}" stop-opacity=".55"/><stop offset="1" stop-color="{color}" stop-opacity=".05"/></linearGradient></defs><path d="M{line}L72 72L{start:.1} 72Z" fill="url(#g)"/><path d="M{line}" fill="none" stroke="{color}" stroke-width="2.6" stroke-linejoin="round" stroke-linecap="round"/>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const AMBER: Color = Color([0xF5, 0x9E, 0x0B]);
    const BLUE: Color = Color([0x1E, 0x88, 0xE5]);

    fn skin(style: KeyStyle, color: Option<Color>) -> Skin {
        Skin {
            style,
            color,
            text: None,
            icon: None,
        }
    }

    fn reading(value: &str, caption: &str, level: Option<u8>, art: Art) -> View {
        View::Reading {
            value: value.into(),
            caption: caption.into(),
            level,
            dim: false,
            art,
        }
    }

    #[test]
    fn writing_reads_on_light_colours() {
        for (c, ink) in [
            (AMBER, INK),
            (WHITE, INK),
            (Color([0xFD, 0xD8, 0x35]), INK),
            (BLUE, WHITE),
            (Color([0xC6, 0x28, 0x28]), WHITE),
        ] {
            assert_eq!(ink_on(c), ink, "{c:?}");
            assert!(contrast(ink, c) >= 3.0, "{c:?}");
        }
        // As before without a style, but where white can't be seen; a colour somebody chose stays
        // chosen.
        assert_eq!(skin(KeyStyle::Classic, Some(AMBER)).fg(), WHITE);
        assert_eq!(skin(KeyStyle::Classic, Some(WHITE)).fg(), INK);
        assert_eq!(skin(KeyStyle::Classic, None).fg(), WHITE);
        let chosen = Skin {
            text: Some(WHITE),
            ..skin(KeyStyle::Gradient, Some(AMBER))
        };
        assert_eq!(chosen.fg(), WHITE);
    }

    #[test]
    fn a_shaded_light_key_stays_its_colour() {
        let mut img = RgbImage::new(72, 72);
        skin(KeyStyle::Gradient, Some(AMBER)).paint(&mut img);
        // The writing at the bottom still reads, and amber hasn't gone brown.
        let low = Color(img.get_pixel(36, 66).0);
        assert!(contrast(INK, low) > 7.0, "{low:?}");
        assert!(low.0[0] > 215, "{low:?}");
        // A dark one does get darker toward the bottom.
        skin(KeyStyle::Gradient, Some(BLUE)).paint(&mut img);
        assert!(luminance(Color(img.get_pixel(36, 4).0)) > luminance(BLUE));
        assert!(luminance(Color(img.get_pixel(36, 68).0)) < luminance(BLUE));
    }

    #[test]
    fn gauges_turn_amber_then_red_as_a_load_climbs() {
        let plain = skin(KeyStyle::Solid, None);
        let load = Art::Load(Vec::new());
        assert_eq!(plain.gauge(30, &load), CALM);
        assert_eq!(plain.gauge(75, &load), BUSY);
        assert_eq!(plain.gauge(95, &load), HOT);
        // A loud volume is nothing to worry about.
        assert_eq!(plain.gauge(95, &Art::Plain), CALM);
        // Amber wouldn't show on amber.
        assert_eq!(skin(KeyStyle::Solid, Some(AMBER)).gauge(75, &load), INK);
        // Glow's icon is white, not grey, on a key with no colour.
        assert_eq!(skin(KeyStyle::Glow, None).icon(), WHITE);
    }

    #[test]
    fn a_clock_with_halves_shows_them_apart() {
        assert_eq!(halves("12:34"), ("12:34", None));
        assert_eq!(halves("2:05 PM"), ("2:05", Some("PM")));
        assert_eq!(halves("2:05\u{202f}PM"), ("2:05", Some("PM")));
        assert_eq!(
            halves("\u{5348}\u{5f8c} 2:05"),
            ("2:05", Some("\u{5348}\u{5f8c}"))
        );
        assert_eq!(halves("No place"), ("No place", None));
    }

    #[test]
    fn every_solid_icon_draws_and_common_ones_all_have_one() {
        let all: std::collections::HashMap<String, Vec<String>> =
            serde_json::from_str(crate::icons::SOLID_JSON).unwrap();
        for c in crate::icons::COMMON {
            assert!(all.contains_key(c.name), "{}", c.name);
        }
        for name in all.keys() {
            let s = Solid::named(name).unwrap();
            assert!(s.fill.is_some() || s.stroke.is_some(), "{name}");
            let mut img = RgbImage::new(64, 64);
            draw_solid(&mut img, s, (32.0, 32.0), 54.0, WHITE, 1.0);
            let lit = img.pixels().filter(|p| p.0[0] > 128).count();
            assert!(lit > 150, "{name} has only {lit} pixels");
            // Inside its square.
            assert!(
                (0..64).all(|i| img.get_pixel(i, 0).0[0] < 60 && img.get_pixel(i, 63).0[0] < 60),
                "{name} runs over"
            );
        }
    }

    /// Run with MISTERHUB_PICTURES=<folder> to see them.
    #[test]
    fn readings_draw_in_a_style() {
        let Ok(r) = Renderer::new(None) else { return };
        let was: Vec<u8> = (0..40u8).map(|i| 20 + i * 2).collect();
        let mut views = vec![
            reading("2:05 PM", "Tue 16", None, Art::Plain),
            reading("98%", "CPU", Some(98), Art::Load(was.clone())),
            reading("78%", "RAM", Some(78), Art::Load(was)),
            reading("\u{2013}", "GPU", None, Art::Load(Vec::new())),
            reading("0%", "Microsoft Edge", Some(0), Art::Plain),
        ];
        for code in [0, 2, 3, 45, 51, 63, 73, 95] {
            views.push(reading("-12\u{b0}", "Sky", None, Art::Weather(code, false)));
        }
        views.push(reading("7\u{b0}", "Clear", None, Art::Weather(0, true)));
        views.push(reading("7\u{b0}", "Partly", None, Art::Weather(2, true)));
        let n = views.len() as u32;
        let mut sheet = RgbImage::from_pixel(n * 150, 540, Rgb([90, 90, 90]));
        for (i, view) in views.iter().enumerate() {
            let i = i as i64 * 150;
            for (row, gauge) in [(0, Gauge::Ring), (150, Gauge::Graph)] {
                let skin = skin(KeyStyle::Gradient, None);
                let key = r.styled_live_key((144, 144), &skin, Some(gauge), view);
                // Something is drawn on it, and nothing touches its edge but a graph.
                assert!(key.pixels().any(|p| p.0[1] > 200), "{view:?}");
                imageops::overlay(&mut sheet, &key, i, row);
            }
            let dial = r.styled_live_screen((240, 240), view);
            let small = imageops::resize(&dial, 146, 146, imageops::FilterType::Lanczos3);
            imageops::overlay(&mut sheet, &small, i, 310);
        }
        if let Ok(dir) = std::env::var("MISTERHUB_PICTURES") {
            sheet.save(format!("{dir}/readings.png")).unwrap();
        }
    }
}
