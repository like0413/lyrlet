use super::*;
use image::{DynamicImage, Rgba, RgbaImage};

fn color(rgb: u32) -> Rgba<u8> {
    let [_, r, g, b] = rgb.to_be_bytes();
    Rgba([r, g, b, 255])
}

#[test]
fn palette_hues_keep_their_original_colors() {
    for rgb in PALETTE {
        let img = RgbaImage::from_pixel(10, 10, color(rgb));
        assert_eq!(extract(&DynamicImage::ImageRgba8(img)), Some(rgb));
    }
}

#[test]
fn dominant_hue_wins_over_smaller_accents_and_transparent_pixels() {
    let img = RgbaImage::from_fn(60, 60, |x, _| match x {
        0..=39 => Rgba([255, 0, 0, 10]),
        40..=54 => color(0x3b82f6),
        _ => color(0xec4899),
    });
    assert_eq!(extract(&DynamicImage::ImageRgba8(img)), Some(0x3b82f6));
}

#[test]
fn gray_covers_use_accents_then_muted_hues_or_fall_back() {
    let mut img = RgbaImage::from_fn(32, 32, |x, _| {
        color(if x < 16 { 0x777777 } else { 0xffffff })
    });
    assert_eq!(extract(&DynamicImage::ImageRgba8(img.clone())), None);
    let (a, b) = chromaticity(0x90, 0x78, 0x78);
    assert!((0.01..0.05).contains(&a.hypot(b)));
    for x in 0..16 {
        img.put_pixel(x, 0, color(0x907878));
    }
    assert!(extract(&DynamicImage::ImageRgba8(img.clone())).is_some());
    img.put_pixel(0, 1, color(0x22c55e));
    assert_eq!(extract(&DynamicImage::ImageRgba8(img)), Some(0x22c55e));
}
