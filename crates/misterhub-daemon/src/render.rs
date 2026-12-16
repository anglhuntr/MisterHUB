//! Drawing key faces and screens.

use std::path::{Path, PathBuf};

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};
use anyhow::{Context, bail};
use image::{DynamicImage, Rgb, RgbImage, imageops};

use crate::config::Color;

/// System fonts tried, in order, when the config names none.
const DEFAULT_FONTS: &[&str] = &[
    r"C:\Windows\Fonts\segoeuib.ttf",
    r"C:\Windows\Fonts\segoeui.ttf",
    r"C:\Windows\Fonts\arialbd.ttf",
    r"C:\Windows\Fonts\arial.ttf",
];

pub struct Renderer {
    font: FontVec,
}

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
                return Ok(Self { font });
            }
        }
        bail!("no font found (tried {candidates:?}); set `font = ...` in the config")
    }

    /// A key face: background colour, optional image (cropped to fill), optional label on top.
    pub fn key_face(
        &self,
        (w, h): (u32, u32),
        bg: Color,
        image: Option<&DynamicImage>,
        label: Option<&str>,
        fg: Color,
    ) -> RgbImage {
        let mut img = RgbImage::from_pixel(w, h, Rgb(bg.0));
        if let Some(src) = image {
            let fitted = src
                .resize_to_fill(w, h, imageops::FilterType::Lanczos3)
                .to_rgb8();
            imageops::overlay(&mut img, &fitted, 0, 0);
        }
        if let Some(text) = label.filter(|t| !t.trim().is_empty()) {
            let pad = (w.min(h) / 12) as f32;
            if image.is_some() {
                // Darken the image under the label so the text stays readable.
                for p in img.pixels_mut() {
                    p.0 = p.0.map(|c| (c as u16 * 3 / 5) as u8);
                }
            }
            self.draw_text_fit(
                &mut img,
                text,
                w as f32 - 2.0 * pad,
                h as f32 - 2.0 * pad,
                40.0,
                fg,
            );
        }
        img
    }

    /// The dial's volume screen: a ring filled clockwise from the top, the level in the middle.
    pub fn volume_screen(&self, (w, h): (u32, u32), level: u8, muted: bool) -> RgbImage {
        let bg = Rgb([16, 18, 22]);
        let track = Rgb([52, 56, 64]);
        let fill = if muted {
            Rgb([120, 124, 132])
        } else {
            Rgb([30, 136, 229])
        };
        let mut img = RgbImage::from_pixel(w, h, bg);
        let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
        let outer = w.min(h) as f32 / 2.0 - 6.0;
        let inner = outer - 16.0;
        let frac = level as f32 / 100.0;
        for (x, y, p) in img.enumerate_pixels_mut() {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let r = (dx * dx + dy * dy).sqrt();
            // Anti-aliased ring edges.
            let cover = (r - inner + 0.5).clamp(0.0, 1.0) * (outer - r + 0.5).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let angle = dx.atan2(-dy).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
            let c = if angle <= frac { fill } else { track };
            *p = blend(*p, c, cover);
        }
        let fg = Color(if muted {
            [150, 154, 162]
        } else {
            [255, 255, 255]
        });
        let number = format!("{level}");
        self.draw_text_at(&mut img, &number, cx, cy - 8.0, 84.0, fg);
        let caption = if muted { "MUTED" } else { "VOLUME" };
        self.draw_text_at(
            &mut img,
            caption,
            cx,
            cy + 48.0,
            22.0,
            Color([150, 154, 162]),
        );
        img
    }

    /// Width and height of `text` (lines split on `\n`) at `px` pixels.
    fn measure(&self, text: &str, px: f32) -> (f32, f32) {
        let f = self.font.as_scaled(PxScale::from(px));
        let lines: Vec<&str> = text.lines().collect();
        let width = lines.iter().map(|l| line_width(&f, l)).fold(0.0, f32::max);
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
        let mut px = max_px;
        while px > 8.0 {
            let (w, h) = self.measure(text, px);
            if w <= max_w && h <= max_h {
                break;
            }
            px -= 1.0;
        }
        let (cx, cy) = (img.width() as f32 / 2.0, img.height() as f32 / 2.0);
        self.draw_text_at(img, text, cx, cy, px, fg);
    }

    /// Draw `text` centred on (`cx`, `cy`), each line centred horizontally.
    fn draw_text_at(&self, img: &mut RgbImage, text: &str, cx: f32, cy: f32, px: f32, fg: Color) {
        let f = self.font.as_scaled(PxScale::from(px));
        let (_, total_h) = self.measure(text, px);
        let line_h = f.ascent() - f.descent() + f.line_gap();
        let mut baseline = cy - total_h / 2.0 + f.ascent();
        for line in text.lines() {
            let mut x = cx - line_width(&f, line) / 2.0;
            let mut prev = None;
            for ch in line.chars() {
                let id = f.glyph_id(ch);
                if let Some(p) = prev {
                    x += f.kern(p, id);
                }
                let glyph = id.with_scale_and_position(px, point(x, baseline));
                x += f.h_advance(id);
                prev = Some(id);
                if let Some(outline) = self.font.outline_glyph(glyph) {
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

fn line_width<F: Font, S: ScaleFont<F>>(f: &S, line: &str) -> f32 {
    let mut w = 0.0;
    let mut prev = None;
    for ch in line.chars() {
        let id = f.glyph_id(ch);
        if let Some(p) = prev {
            w += f.kern(p, id);
        }
        w += f.h_advance(id);
        prev = Some(id);
    }
    w
}

fn blend(under: Rgb<u8>, over: Rgb<u8>, alpha: f32) -> Rgb<u8> {
    let a = alpha.clamp(0.0, 1.0);
    Rgb([0, 1, 2].map(|i| (under.0[i] as f32 * (1.0 - a) + over.0[i] as f32 * a).round() as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn volume_ring_fills_clockwise() {
        let Some(r) = renderer() else { return };
        let img = r.volume_screen((240, 240), 25, false);
        // 25 %: the ring is filled at 3 o'clock but not at 9 o'clock.
        let ring_mid = 120.0 - 6.0 - 8.0;
        let right = img.get_pixel((120.0 + ring_mid) as u32, 110);
        let left = img.get_pixel((120.0 - ring_mid) as u32, 121);
        assert!(right.0[2] > 200, "{right:?}");
        assert!(left.0[2] < 100, "{left:?}");
    }
}
