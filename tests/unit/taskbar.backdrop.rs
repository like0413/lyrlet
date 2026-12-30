use super::*;

#[test]
fn tint_darkens_background_for_light_foreground() {
    let mut pixel = image::Rgba([255, 255, 255, 255]);
    tint(&mut pixel);
    assert_eq!(pixel.0, [128, 131, 139, 255]);
}

#[test]
fn negative_and_cross_screen_bounds() {
    let screen = RECT {
        left: -1920,
        top: -480,
        right: 1920,
        bottom: 1080,
    };
    let rect = RECT {
        left: -300,
        top: -475,
        right: 90,
        bottom: -420,
    };
    assert_eq!(
        bounds(rect, screen, 24),
        Some(RECT {
            left: -324,
            top: -480,
            right: 114,
            bottom: -396
        })
    );
    assert!(
        bounds(
            RECT {
                left: -1930,
                ..rect
            },
            screen,
            24
        )
        .is_none()
    );
}
