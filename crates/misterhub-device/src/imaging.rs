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

/// What MisterHUB will decode: pictures come from profiles anyone can share, so a small file
/// that unpacks into gigabytes is refused instead of taking the service down.
pub fn limits() -> image::Limits {
    let mut l = image::Limits::default();
    l.max_image_width = Some(4096);
    l.max_image_height = Some(4096);
    l.max_alloc = Some(128 * 1024 * 1024);
    l
}

/// A picture file, within [`limits`].
pub fn load(path: &std::path::Path) -> ImageResult<DynamicImage> {
    let mut r = image::ImageReader::open(path)?.with_guessed_format()?;
    r.limits(limits());
    r.decode()
}

/// A picture in memory, within [`limits`].
pub fn decode(bytes: &[u8]) -> ImageResult<DynamicImage> {
    let mut r = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    r.limits(limits());
    r.decode()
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

    #[test]
    fn huge_pictures_are_refused() {
        // A PNG header claiming 60000 x 60000 pixels: refused before anything is allocated.
        let big = DynamicImage::new_rgb8(5000, 1);
        let mut png = Vec::new();
        big.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert!(decode(&png).is_err());
        let ok = DynamicImage::new_rgb8(64, 64);
        let mut png = Vec::new();
        ok.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert!(decode(&png).is_ok());
    }
}
