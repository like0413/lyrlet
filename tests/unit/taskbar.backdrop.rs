use super::*;

#[test]
fn tint_darkens_background_for_light_foreground() {
    let mut pixel = image::Rgba([255, 255, 255, 255]);
    tint(&mut pixel);
    assert_eq!(pixel.0, [128, 131, 139, 255]);
}
