use super::*;

#[test]
fn track_contrasts_with_the_background() {
    for (bg, track) in [(0., LIGHT), (1., DARK)] {
        let samples = [bg; 7];
        assert_eq!(track_color(&samples, DARK), track);
        assert_eq!(track_color(&samples, LIGHT), track);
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
}

#[test]
fn sample_stays_inside_panel_and_outside_tab_on_all_edges() {
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        for thickness in [1, 12] {
            let tab = edge.rect(300, 48, thickness);
            let glow = edge.inner_strip(tab, 0, 6);
            let sample = edge.inner_strip(tab, 7, 1);
            assert!(
                sample.left >= glow.right
                    || sample.right <= glow.left
                    || sample.top >= glow.bottom
                    || sample.bottom <= glow.top
            );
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

#[test]
fn halo_adapts_to_background_and_uses_premultiplied_alpha() {
    let mut colors = Colors {
        track: DARK,
        played: 0xff56e4cb,
    };
    let on_white = colors.halo(0.2, 1.);
    colors.track = LIGHT;
    let on_black = colors.halo(0.2, 1.);
    assert_eq!(on_black >> 24, on_white >> 24);
    assert!((on_black & 255) > (on_white & 255));
    for theme in [0xff000000, 0xffffffff, 0xffff5500] {
        colors.played = theme;
        for i in 0..=100 {
            for played in [0., 0.5, 1.] {
                let p = colors.halo(i as f32 / 100., played);
                for shift in [0, 8, 16] {
                    assert!((p >> shift) & 255 <= p >> 24);
                }
            }
        }
    }
    assert_eq!(colors.halo(1., 1.), 0);
}
