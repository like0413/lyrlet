use super::*;

#[test]
fn solid_colors_contrast_with_the_background_and_each_other() {
    for (bg, track) in [(0., LIGHT), (1., DARK)] {
        let samples = [bg; 7];
        assert_eq!(track_color(&samples, DARK), track);
        assert_eq!(track_color(&samples, LIGHT), track);
        for theme in [0, 0xffffff, 0x56e4cb, 0xfa9715, 0x318ef0, track] {
            let rgb = played_color(theme, track, &samples);
            assert_eq!(rgb >> 24, 255);
            assert!(contrast(luminance(rgb), bg) >= 3.);
            assert!(contrast(luminance(rgb), luminance(track)) >= 3.);
        }
    }
}

#[test]
fn stable_background_retains_colors_and_ignores_outliers() {
    let gray = ((luminance(DARK) + 0.05) * (luminance(LIGHT) + 0.05)).sqrt() - 0.05;
    for previous in [DARK, LIGHT] {
        assert_eq!(track_color(&[gray; 7], previous), previous);
    }
    assert_eq!(track_color(&[0., 0., 0., 1., 0., 0., 0.], DARK), LIGHT);
    assert_eq!(track_color(&[1., 1., 1., 0., 1., 1., 1.], LIGHT), DARK);
    assert_eq!(played_color(0x888888, DARK, &[1.; 7]), 0xff888888);
}

#[test]
fn sample_stays_inside_panel_and_outside_tab_on_all_edges() {
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        for thickness in [1, 12] {
            let tab = edge.rect(300, 48, thickness);
            let sample = edge.sample_rect(tab);
            assert!(
                sample.left >= 0 && sample.top >= 0 && sample.right <= 300 && sample.bottom <= 48
            );
            assert!(
                sample.left >= tab.right
                    || sample.right <= tab.left
                    || sample.top >= tab.bottom
                    || sample.bottom <= tab.top
            );
            assert_eq!(
                (sample.right - sample.left) * (sample.bottom - sample.top),
                edge.tab_length(300, 48)
            );
        }
    }
}
