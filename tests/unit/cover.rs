use super::*;
#[test]
fn rejects_invalid_and_oversized_data() {
    assert!(decode(b"bad").is_none());
    assert!(decode(&vec![0; MAX_BYTES as usize + 1]).is_none());
}
#[test]
fn extreme_aspect_ratios_use_the_center() {
    for (w, h) in [(4096, 2), (2, 4096)] {
        let source = DynamicImage::ImageRgba8(RgbaImage::from_fn(w, h, |x, y| {
            if x.abs_diff(w / 2) <= 2 && y.abs_diff(h / 2) <= 2 {
                image::Rgba([255; 4])
            } else {
                image::Rgba([0; 4])
            }
        }));
        let scaled = center_resize(&source, 512, 256, FilterType::Triangle);
        assert_eq!(scaled.dimensions(), (512, 256));
        assert!(scaled.as_rgba8().unwrap().pixels().all(|p| p[0] == 255));
        let thumbnail = center_thumbnail(&source, 136, 136);
        assert_eq!(thumbnail.dimensions(), (136, 136));
        assert!(thumbnail.to_rgb8().pixels().all(|p| p[0] >= 254));
    }
}
#[test]
fn darkens_only_background() {
    let img = RgbaImage::from_pixel(10, 20, image::Rgba([200, 100, 50, 255]));
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
    let result = decode(buf.get_ref()).unwrap();
    assert!(result.theme.is_some());
    assert_eq!(result.foreground.dimensions(), (68, 68));
    assert_eq!(result.background.dimensions(), (480, 96));
    assert_eq!(result.foreground[(0, 0)].0, [200, 100, 50, 255]);
    assert_eq!(result.background[(0, 0)].0, [120, 60, 30, 255]);
}

#[test]
fn retains_cover_detail_for_desktop_zoom() {
    let img = RgbaImage::from_fn(272, 272, |x, _| {
        image::Rgba([if x % 2 == 0 { 255 } else { 0 }, 0, 0, 255])
    });
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
    assert_eq!(decode(buf.get_ref()).unwrap().foreground, img);
}
