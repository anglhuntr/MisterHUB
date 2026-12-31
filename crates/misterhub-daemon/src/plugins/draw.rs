//! Pictures from plugins: key faces (an image with a title) and the dial's screen (the
//! Stream Deck + touch-strip layouts, drawn in the middle of the round screen).

use std::path::Path;
use std::sync::OnceLock;

use image::{Rgb, RgbImage, Rgba, RgbaImage, imageops};
use serde_json::{Map, Value as Json};

use crate::config::Color;
use crate::render::Renderer;

/// System fonts for text inside SVGs, loaded the first time one has text.
fn fonts() -> &'static resvg::usvg::FontdbResolver {
    static FONTS: OnceLock<resvg::usvg::FontdbResolver> = OnceLock::new();
    FONTS.get_or_init(resvg::usvg::FontdbResolver::system)
}

/// Draw SVG `data` at `w` × `h`, keeping its proportions.
pub fn svg(data: &[u8], w: u32, h: u32, dir: Option<&Path>) -> Option<RgbaImage> {
    let opt = resvg::usvg::Options {
        resources_dir: dir.map(Path::to_path_buf),
        font_family: "Segoe UI".into(),
        ..Default::default()
    };
    let resolvers = resvg::usvg::Resolvers {
        font: fonts(),
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_data(data, &opt, &resolvers).ok()?;
    let size = tree.size();
    let scale = (w as f32 / size.width()).min(h as f32 / size.height());
    let (dx, dy) = (
        (w as f32 - size.width() * scale) / 2.0,
        (h as f32 - size.height() * scale) / 2.0,
    );
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, dx, dy),
        &mut pixmap.as_mut(),
    );
    let mut out = RgbaImage::new(w, h);
    for (p, c) in out.pixels_mut().zip(pixmap.pixels()) {
        let c = c.demultiply();
        *p = Rgba([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Some(out)
}

/// A picture as plugins give one: a data URL (PNG, JPEG, SVG; base64 or not), or a file in the
/// plugin's folder (with or without its extension). Fitted into `w` × `h`.
pub fn picture(src: &str, dir: &Path, w: u32, h: u32) -> Option<RgbaImage> {
    let src = src.trim();
    if let Some(rest) = src.strip_prefix("data:") {
        let (meta, data) = rest.split_once(',')?;
        let bytes = if meta.ends_with(";base64") {
            base64(data)?
        } else {
            percent_decode(data).into_bytes()
        };
        return if meta.starts_with("image/svg") {
            svg(&bytes, w, h, Some(dir))
        } else {
            raster(&bytes, w, h)
        };
    }
    if src.trim_start().starts_with("<svg") || src.trim_start().starts_with("<?xml") {
        return svg(src.as_bytes(), w, h, Some(dir));
    }
    let file = super::manifest::inside(dir, src)?;
    let s = file.to_string_lossy().to_string();
    let file = [
        file.clone(),
        format!("{s}@2x.png").into(),
        format!("{s}.png").into(),
        format!("{s}.svg").into(),
    ]
    .into_iter()
    .find(|p| p.is_file())?;
    let bytes = std::fs::read(&file).ok()?;
    if file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
    {
        svg(&bytes, w, h, file.parent())
    } else {
        raster(&bytes, w, h)
    }
}

fn raster(bytes: &[u8], w: u32, h: u32) -> Option<RgbaImage> {
    let img = misterhub_device::imaging::decode(bytes).ok()?;
    let fitted = img.resize(w, h, imageops::FilterType::Lanczos3).to_rgba8();
    let mut out = RgbaImage::new(w, h);
    let (x, y) = ((w - fitted.width()) / 2, (h - fitted.height()) / 2);
    imageops::overlay(&mut out, &fitted, x.into(), y.into());
    Some(out)
}

pub(crate) fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        // Bytes, not `&s[..]`: a character of more than one byte after the % must not split.
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(hi), Some(lo)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `#RGB`, `#RRGGBB` or `#RRGGBBAA` (alpha ignored), or a few names.
pub fn color(s: &str) -> Option<Color> {
    let s = s.trim();
    let named = match s.to_ascii_lowercase().as_str() {
        "white" => Some([255, 255, 255]),
        "black" => Some([0, 0, 0]),
        "red" => Some([255, 0, 0]),
        "green" => Some([0, 128, 0]),
        "blue" => Some([0, 0, 255]),
        "yellow" => Some([255, 255, 0]),
        "orange" => Some([255, 165, 0]),
        "grey" | "gray" => Some([128, 128, 128]),
        _ => None,
    };
    if let Some(c) = named {
        return Some(Color(c));
    }
    let hex = s.strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let hex: String = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 | 8 => hex[..6].to_owned(),
        _ => return None,
    };
    let v = u32::from_str_radix(&hex, 16).ok()?;
    Some(Color([(v >> 16) as u8, (v >> 8) as u8, v as u8]))
}

/// Where a key's title sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Top,
    Middle,
    Bottom,
}

impl Align {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(str::to_ascii_lowercase).as_deref() {
            Some("top") => Align::Top,
            Some("middle") => Align::Middle,
            _ => Align::Bottom,
        }
    }
}

/// A brief sign over a key: done, or something went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flash {
    Ok,
    Alert,
}

const OK_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 72 72"><circle cx="36" cy="36" r="24" fill="#2E7D32"/><path d="M24 37l8 8 16-17" fill="none" stroke="#fff" stroke-width="6" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const ALERT_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 72 72"><path d="M36 12L62 58H10Z" fill="#F9A825" stroke="#F9A825" stroke-width="4" stroke-linejoin="round"/><rect x="33" y="27" width="6" height="18" rx="3" fill="#212121"/><circle cx="36" cy="51" r="3.5" fill="#212121"/></svg>"##;

pub struct KeyLook<'a> {
    pub image: Option<&'a RgbaImage>,
    pub title: Option<&'a str>,
    pub align: Align,
    pub font_px: f32,
    pub color: Color,
    pub flash: Option<Flash>,
}

/// A key face from what the plugin sent.
pub fn key(r: &Renderer, (w, h): (u32, u32), look: &KeyLook) -> RgbImage {
    let mut img = RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 255]));
    if let Some(src) = look.image {
        let fitted = if src.dimensions() == (w, h) {
            src.clone()
        } else {
            imageops::resize(src, w, h, imageops::FilterType::Lanczos3)
        };
        imageops::overlay(&mut img, &fitted, 0, 0);
    }
    let mut out = image::DynamicImage::ImageRgba8(img).to_rgb8();
    if let Some(t) = look.title.filter(|t| !t.trim().is_empty()) {
        let px = look.font_px.clamp(8.0, 40.0);
        let (_, th) = r.measure(t, px);
        let cy = match look.align {
            Align::Top => 3.0 + th / 2.0,
            Align::Middle => h as f32 / 2.0,
            Align::Bottom => h as f32 - 3.0 - th / 2.0,
        };
        outlined(r, &mut out, t, w as f32 / 2.0, cy, px, look.color);
    }
    if let Some(f) = look.flash {
        for p in out.pixels_mut() {
            p.0 = p.0.map(|c| (c as u16 * 2 / 5) as u8);
        }
        let svg_text = match f {
            Flash::Ok => OK_SVG,
            Flash::Alert => ALERT_SVG,
        };
        if let Some(sign) = svg(svg_text.as_bytes(), w, h, None) {
            overlay_rgba(&mut out, &sign, 0, 0);
        }
    }
    out
}

/// Text with a thin dark edge, readable on any picture.
fn outlined(r: &Renderer, img: &mut RgbImage, text: &str, cx: f32, cy: f32, px: f32, c: Color) {
    for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
        r.draw_text_at(img, text, cx + dx, cy + dy, px, Color([0, 0, 0]));
    }
    r.draw_text_at(img, text, cx, cy, px, c);
}

fn overlay_rgba(dst: &mut RgbImage, src: &RgbaImage, x: i64, y: i64) {
    for (sx, sy, p) in src.enumerate_pixels() {
        let (tx, ty) = (x + sx as i64, y + sy as i64);
        if tx < 0 || ty < 0 || tx >= dst.width() as i64 || ty >= dst.height() as i64 {
            continue;
        }
        let a = p.0[3] as f32 / 255.0;
        if a <= 0.0 {
            continue;
        }
        let d = dst.get_pixel_mut(tx as u32, ty as u32);
        *d = Rgb([0, 1, 2].map(|i| (d.0[i] as f32 * (1.0 - a) + p.0[i] as f32 * a).round() as u8));
    }
}

/// The touch strip is 200 × 100; on the round screen it sits in the middle, where it fits.
const STRIP: (u32, u32) = (200, 100);

/// The built-in touch-strip layouts, as items with `key`, `type` and `rect` like a custom one.
pub fn builtin_layout(id: &str) -> Option<Vec<Json>> {
    let item = |key: &str, kind: &str, rect: [i32; 4], extra: Json| {
        let mut m = Map::new();
        m.insert("key".into(), key.into());
        m.insert("type".into(), kind.into());
        m.insert("rect".into(), rect.to_vec().into());
        if let Json::Object(e) = extra {
            m.extend(e);
        }
        Json::Object(m)
    };
    let title = || {
        item(
            "title",
            "text",
            [16, 10, 168, 24],
            serde_json::json!({"alignment": "center", "font": {"size": 16, "weight": 600}}),
        )
    };
    let none = Json::Null;
    Some(match id {
        "$X1" => vec![
            title(),
            item("icon", "pixmap", [76, 40, 48, 48], none.clone()),
        ],
        "$A0" => vec![
            item("full-canvas", "pixmap", [0, 0, 200, 100], none.clone()),
            title(),
        ],
        "$A1" => vec![
            title(),
            item("icon", "pixmap", [16, 40, 48, 48], none.clone()),
            item(
                "value",
                "text",
                [76, 40, 108, 32],
                serde_json::json!({"alignment": "right", "font": {"size": 24}}),
            ),
        ],
        "$B1" | "$B2" => vec![
            title(),
            item("icon", "pixmap", [16, 40, 48, 48], none.clone()),
            item(
                "value",
                "text",
                [76, 40, 108, 32],
                serde_json::json!({"alignment": "right", "font": {"size": 24}}),
            ),
            item(
                "indicator",
                if id == "$B1" { "bar" } else { "gbar" },
                [76, 74, 108, 20],
                none.clone(),
            ),
        ],
        "$C1" => vec![
            title(),
            item("icon1", "pixmap", [16, 45, 24, 24], none.clone()),
            item("indicator1", "bar", [48, 54, 136, 8], none.clone()),
            item("icon2", "pixmap", [16, 73, 24, 24], none.clone()),
            item("indicator2", "bar", [48, 82, 136, 8], none),
        ],
        _ => return None,
    })
}

/// The dial's screen: the layout's items filled in with the plugin's feedback.
pub fn dial(
    r: &Renderer,
    (w, h): (u32, u32),
    items: &[Json],
    feedback: &Map<String, Json>,
    dir: &Path,
) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    let ox = (w as i32 - STRIP.0 as i32) / 2;
    let oy = (h as i32 - STRIP.1 as i32) / 2;
    let mut items: Vec<Json> = items
        .iter()
        .map(|it| {
            let mut it = it.clone();
            let key = it["key"].as_str().unwrap_or("").to_owned();
            match feedback.get(&key) {
                Some(Json::Object(o)) => {
                    if let Json::Object(m) = &mut it {
                        m.extend(o.clone());
                    }
                }
                Some(v) if !v.is_null() => it["value"] = v.clone(),
                _ => {}
            }
            it
        })
        .filter(|it| it["enabled"].as_bool() != Some(false))
        .collect();
    items.sort_by_key(|it| it["zOrder"].as_i64().unwrap_or(0));
    for it in &items {
        let rect: Vec<i32> = it["rect"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_i64().unwrap_or(0) as i32).collect())
            .unwrap_or_default();
        let [x, y, rw, rh] = rect[..] else {
            continue;
        };
        if rw <= 0 || rh <= 0 {
            continue;
        }
        // Nothing outside the strip shows, so nothing larger is drawn: a plugin's rect could
        // otherwise ask for a picture of gigabytes.
        let (rw, rh) = (rw.min(STRIP.0 as i32), rh.min(STRIP.1 as i32));
        let (x, y) = (
            x.clamp(-(STRIP.0 as i32), STRIP.0 as i32),
            y.clamp(-(STRIP.1 as i32), STRIP.1 as i32),
        );
        let (x, y) = (ox + x, oy + y);
        if let Some(bg) = it["background"].as_str().and_then(color) {
            fill(&mut img, x, y, rw, rh, bg);
        }
        let value = &it["value"];
        match it["type"].as_str().unwrap_or("") {
            "pixmap" => {
                if let Some(src) = value.as_str()
                    && let Some(p) = picture(src, dir, rw as u32, rh as u32)
                {
                    overlay_rgba(&mut img, &p, x.into(), y.into());
                }
            }
            "text" => {
                let text = match value {
                    Json::String(s) => s.clone(),
                    Json::Number(n) => n.to_string(),
                    _ => continue,
                };
                let px = it["font"]["size"].as_f64().unwrap_or(16.0).clamp(6.0, 96.0) as f32;
                let c = it["color"]
                    .as_str()
                    .and_then(color)
                    .unwrap_or(Color([255, 255, 255]));
                let align = it["alignment"].as_str().unwrap_or("center");
                text_in_rect(r, &mut img, &text, (x, y, rw, rh), align, px, c);
            }
            "bar" | "gbar" => {
                let v = value.as_f64().unwrap_or(0.0);
                let (min, max) = (
                    it["range"]["min"].as_f64().unwrap_or(0.0),
                    it["range"]["max"].as_f64().unwrap_or(100.0),
                );
                let frac = if max > min {
                    ((v - min) / (max - min)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let track = it["bar_bg_c"]
                    .as_str()
                    .and_then(color)
                    .unwrap_or(Color([52, 56, 64]));
                let fill_c = it["bar_fill_c"]
                    .as_str()
                    .and_then(|s| color(s.split(',').next_back()?.split(':').next_back()?))
                    .unwrap_or(Color([30, 136, 229]));
                let bh = if it["type"] == "gbar" {
                    rh.min(it["bar_h"].as_i64().unwrap_or(12) as i32)
                } else {
                    rh
                };
                let by = y + (rh - bh) / 2;
                fill(&mut img, x, by, rw, bh, track);
                fill(
                    &mut img,
                    x,
                    by,
                    (rw as f64 * frac).round() as i32,
                    bh,
                    fill_c,
                );
            }
            _ => {}
        }
    }
    img
}

fn fill(img: &mut RgbImage, x: i32, y: i32, w: i32, h: i32, c: Color) {
    for yy in y.max(0)..(y + h).min(img.height() as i32) {
        for xx in x.max(0)..(x + w).min(img.width() as i32) {
            img.put_pixel(xx as u32, yy as u32, Rgb(c.0));
        }
    }
}

/// One line in a rectangle, shrunk (then cut short) to fit, aligned left, centre or right.
fn text_in_rect(
    r: &Renderer,
    img: &mut RgbImage,
    text: &str,
    (x, y, w, h): (i32, i32, i32, i32),
    align: &str,
    px: f32,
    c: Color,
) {
    let line = text.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        return;
    }
    let mut px = px.min(h as f32 * 1.1).max(8.0);
    while px > 9.0 && r.measure(line, px).0 > w as f32 {
        px -= 1.0;
    }
    let tw = r.measure(line, px).0.min(w as f32);
    let cx = match align {
        "left" => x as f32 + tw / 2.0,
        "right" => (x + w) as f32 - tw / 2.0,
        _ => x as f32 + w as f32 / 2.0,
    };
    r.draw_text_in(img, line, cx, y as f32 + h as f32 / 2.0, w as f32, px, c);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_pictures() {
        let dir = std::env::temp_dir();
        let svg = r#"data:image/svg+xml;charset=utf8,<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="%23ff0000"/></svg>"#;
        let img = picture(svg, &dir, 72, 72).expect("svg data url");
        assert_eq!(img.get_pixel(36, 36).0, [255, 0, 0, 255]);
        // A 1×1 green PNG.
        let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNg+M8AAAICAQB7CYF4AAAAAElFTkSuQmCC";
        let img = picture(png, &dir, 8, 8).expect("png data url");
        assert_eq!(img.get_pixel(4, 4).0[1], 255);
        assert!(picture("../x.png", &dir, 8, 8).is_none());
        // A multi-byte character right after a % used to split and panic.
        assert!(picture("data:image/png,%a\u{e9}", &dir, 8, 8).is_none());
        assert_eq!(color("#aaaaa\u{e9}a"), None);
        assert_eq!(color("#0a0"), Some(Color([0, 170, 0])));
        assert_eq!(color("#FF000080"), Some(Color([255, 0, 0])));
    }

    #[test]
    fn draws_faces_and_layouts() {
        let Ok(r) = Renderer::new(None) else {
            return;
        };
        let face = key(
            &r,
            (72, 72),
            &KeyLook {
                image: None,
                title: Some("12"),
                align: Align::Middle,
                font_px: 14.0,
                color: Color([255, 255, 255]),
                flash: Some(Flash::Ok),
            },
        );
        assert_eq!(face.dimensions(), (72, 72));
        let items = builtin_layout("$B1").unwrap();
        let mut fb = Map::new();
        fb.insert("title".into(), "Volume".into());
        fb.insert("value".into(), "40".into());
        fb.insert("indicator".into(), 40.into());
        let screen = dial(&r, (240, 240), &items, &fb, &std::env::temp_dir());
        // The indicator bar starts filled.
        assert_eq!(screen.get_pixel(20 + 78, 70 + 84).0, [30, 136, 229]);
        assert!(builtin_layout("$Z9").is_none());
    }
}
