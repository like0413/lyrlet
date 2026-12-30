use super::*;

#[test]
fn defaults_match_expected_appearance_and_behavior() {
    let layout = Layout::default();
    assert_eq!(layout.position, Auto);
    assert!(layout.progress_top);
    assert_eq!(layout.background, BackgroundStyle::Cover);
    assert!(!layout.locks.position && !layout.locks.width);
}

#[test]
fn only_the_visible_screen_left_edge_is_square() {
    for (x, left, square) in [
        (0, 0, true),
        (0, 20, false),
        (80, 0, false),
        (1300, 0, false),
    ] {
        let placement = Placement {
            x,
            width: 300,
            left,
            right: 300,
        };
        assert_eq!(placement.clip().square_left, square);
    }
}

#[test]
fn dragging_tracks_the_exposed_edge_at_fractional_dpi() {
    let width = PanelWidth::default();
    for (position, grip, sign) in [(Left, Grip::ResizeRight, 1), (Right, Grip::ResizeLeft, -1)] {
        let origin = Placement {
            x: position.x(1920, 1600, 300),
            width: 300,
            left: 0,
            right: 300,
        };
        let drag = Drag {
            start: 500,
            width,
            grip,
            position,
            origin,
        };
        let at = |delta| drag.target(500 + delta * sign, 1.25, 1600).1;
        assert_eq!(at(50), PanelWidth(280));
        assert_eq!(at(-500), PanelWidth(190));
        assert_eq!(at(500), PanelWidth(480));
        let clipped = Drag {
            origin: Placement {
                left: 25,
                right: 275,
                ..origin
            },
            ..drag
        };
        assert_eq!(clipped.target(500, 1.25, 1600).1, width);
        assert_eq!(
            clipped.target(500 - 25 * sign, 1.25, 1600).1,
            PanelWidth(200)
        );
    }
}

#[test]
fn moving_snaps_and_resizing_keeps_the_opposite_edge_fixed() {
    let drag = Drag {
        start: 600,
        width: PanelWidth::default(),
        grip: Grip::Move,
        position: Custom(FULL_RANGE / 2),
        origin: Placement {
            x: 500,
            width: 300,
            left: 0,
            right: 300,
        },
    };
    let at = |x| drag.target(x, 1.25, 1300).0;
    assert_eq!(at(112), Left);
    assert_eq!(at(1088), Right);
    assert_eq!(at(602), drag.position);
    assert_eq!(at(350), Custom(FULL_RANGE / 4));
    assert_eq!(at(350).x(2400, 2300, 300), 500);
    for (grip, x, expected) in [(Grip::ResizeLeft, 550, 450), (Grip::ResizeRight, 650, 500)] {
        let (position, width) = Drag { grip, ..drag }.target(x, 1.25, 1300);
        assert_eq!(width, PanelWidth(280));
        assert_eq!(position.x(1920, 1300, width.pixels(1.25)), expected);
    }
}

#[test]
fn positions_use_client_and_tray_bounds() {
    assert_eq!(Left.x(1920, 1600, 300), 0);
    assert_eq!(Right.x(1920, 1600, 300), 1300);
    assert_eq!(Right.x(1920, 1920, 300), 1620);
    assert_eq!(Right.x(320, 210, 300), 0);
}

#[test]
fn clip_preserves_anchor_and_merges_overlaps() {
    let mut ranges = [(240, 280), (100, 121), (160, 185), (115, 135)];
    assert_eq!(Left.clip(100, 200, &mut ranges), (35, 60));
    assert_eq!(Right.clip(100, 200, &mut ranges), (180, 200));
    assert_eq!(Left.clip(100, 200, &mut [(0, 400)]), (0, 0));
    assert_eq!(Right.clip(100, 200, &mut []), (0, 200));
    assert_eq!(Right.clip(100, 200, &mut [(270, 320)]), (0, 170));
}
