//! Turn arbitrary images into the baseline JFIF JPEGs the module firmware accepts.

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageResult};

/// Display sizes per target.
pub const KEY: (u32, u32) = (72, 72);
pub const KEYPAD_SCREEN: (u32, u32) = (480, 272);
pub const DIAL_SCREEN: (u32, u32) = (240, 240);

/// Scale-to-fill and centre-crop to exactly `w`x`h`, then encode as JFIF JPEG.
pub fn to_jpeg(img: &DynamicImage, (w, h): (u32, u32), quality: u8) -> ImageResult<Vec<u8>> {
    let rgb = img.resize_to_fill(w, h, FilterType::Lanczos3).to_rgb8();
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, quality).encode_image(&rgb)?;
    Ok(out)
}

/// Orientation test card: grey background, corner blocks white (top-left), red (top-right),
/// green (bottom-left), blue (bottom-right).
pub fn test_pattern((w, h): (u32, u32)) -> DynamicImage {
    let bw = (w / 4).max(1);
    let bh = (h / 4).max(1);
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        let left = x < bw;
        let right = x >= w - bw;
        let top = y < bh;
        let bottom = y >= h - bh;
        image::Rgb(match (top, bottom, left, right) {
            (true, _, true, _) => [255, 255, 255],
            (true, _, _, true) => [255, 0, 0],
            (_, true, true, _) => [0, 255, 0],
            (_, true, _, true) => [0, 0, 255],
            _ => [60, 60, 60],
        })
    });
    DynamicImage::ImageRgb8(img)
}

pub fn load(path: &std::path::Path) -> ImageResult<DynamicImage> {
    image::open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_jfif_and_sized() {
        let img = DynamicImage::new_rgb8(300, 100);
        let jpeg = to_jpeg(&img, KEY, 60).unwrap();
        assert!(
            misterhub_proto::packet::is_jfif(&jpeg),
            "encoder must emit an APP0/JFIF header"
        );
        let back = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((back.width(), back.height()), KEY);
    }
}
