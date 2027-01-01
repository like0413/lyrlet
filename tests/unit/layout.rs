use super::*;

#[test]
fn defaults_match_expected_appearance_and_behavior() {
    let layout = Layout::default();
    assert_eq!(layout.position, Auto);
    assert!(layout.progress_top);
    assert_eq!(layout.background, BackgroundStyle::Cover);
    assert_eq!(layout.lyrics_style.alignment, LyricsAlignment::Center);
    assert_eq!(layout.width, PanelWidth(268));
    assert_eq!(layout.desktop_zoom, 130);
    assert!(layout.taskbar_first && layout.desktop_capsule && layout.rotate_cover);
    assert!(layout.edge_auto_hide && layout.floating.is_none());
    assert!(!layout.progress_gradient && !layout.lyrics_hidden && !layout.lyrics_style.single);
    assert_eq!(layout.lyrics_style.size, 14);
    assert_eq!(layout.color_mode, ColorMode::System);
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
    let width = PanelWidth(240);
    for (position, grip, sign) in [(Left, Grip::ResizeRight, 1), (Right, Grip::ResizeLeft, -1)] {
        let origin = Placement {
            x: position.base(1600, 300),
            width: 300,
            left: 0,
            right: 300,
        };
        let drag = Drag {
            start: 500,
            width,
            grip,
            position,
            offset: 0,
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
        width: PanelWidth(240),
        grip: Grip::Move,
        position: Left,
        offset: 500,
        origin: Placement {
            x: 500,
            width: 300,
            left: 0,
            right: 300,
        },
    };
    let at = |x| drag.target(x, 1.25, 1300).0;
    assert_eq!(at(112), 0);
    assert_eq!(at(1088), 1000);
    assert_eq!(at(602), drag.offset);
    assert_eq!(at(350), 250);
    for (grip, x, expected) in [(Grip::ResizeLeft, 550, 450), (Grip::ResizeRight, 650, 500)] {
        let (offset, width) = Drag { grip, ..drag }.target(x, 1.25, 1300);
        assert_eq!(width, PanelWidth(280));
        assert_eq!(offset, expected);
    }
}

#[test]
fn positions_use_client_and_tray_bounds() {
    assert_eq!(Left.base(1600, 300), 0);
    assert_eq!(Right.base(1600, 300), 1300);
    assert_eq!(Right.base(1920, 300), 1620);
    assert_eq!(Right.base(210, 300), 0);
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

#[test]
fn desktop_corners_keep_opposite_anchor_and_original_minimum() {
    let size = SIZE { cx: 300, cy: 60 };
    for left in [false, true] {
        for top in [false, true] {
            let local = POINT {
                x: if left { 3 } else { 297 },
                y: if top { 3 } else { 57 },
            };
            assert_eq!(Corner::hit(local, size, 1.25), Some((left, top)));
            let origin = RECT {
                left: -800,
                top: 200,
                right: -500,
                bottom: 260,
            };
            let start = POINT {
                x: origin.left + local.x,
                y: origin.top + local.y,
            };
            let corner = Corner {
                left,
                top,
                start,
                origin,
                zoom: 100,
            };
            let dx = if left { -300 } else { 300 };
            let dy = if top { -60 } else { 60 };
            assert_eq!(
                corner.target(POINT {
                    x: start.x + dx,
                    y: start.y + dy
                }),
                200
            );
            assert_eq!(
                corner.target(POINT {
                    x: start.x - dx,
                    y: start.y - dy
                }),
                100
            );
            let p = corner.position(600, 120);
            assert_eq!(p.x, if left { -1100 } else { -800 });
            assert_eq!(p.y, if top { 140 } else { 200 });
        }
    }
    assert!(Corner::hit(POINT { x: 1, y: 30 }, size, 1.25).is_none());
    assert!(Corner::hit(POINT { x: 150, y: 0 }, size, 1.25).is_none());
}

#[test]
fn cover_click_includes_padding_but_stops_before_text() {
    for scale in [1., 1.25, 1.5, 2.] {
        let right = (47_f32 * scale).ceil() as i32;
        let bottom = (48. * scale) as i32;
        let hit = |x, y| cover_hit(POINT { x, y }, 48., scale);
        for x in [0, 1, right - 1] {
            assert!(hit(x, 0) && hit(x, bottom - 1));
            assert!(!hit(x, -1) && !hit(x, bottom));
        }
        assert!(!hit(-1, 10) && !hit(right, 10));
    }
}

#[test]
fn signed_offsets_follow_the_anchor_when_tray_changes() {
    for position in [Left, Right] {
        for offset in [-20, 20] {
            for tray in [1600, 1480] {
                let x = if position == Right {
                    tray - 300 + offset
                } else {
                    offset
                };
                assert_eq!(position.base(tray, 300) + offset, x);
                assert_eq!(position.dragged_offset(x, tray, 300, 1.25), offset);
            }
        }
    }
}

#[test]
fn drop_uses_screen_midpoint_independently_of_tray_width() {
    for initial in [Left, Right, Auto] {
        for tray in [1600, 1800, 1920] {
            for (x, width, expected) in [
                (0, 300, Left),
                (809, 301, Left),
                (810, 300, initial),
                (810, 301, Right),
                (811, 300, Right),
                (tray - 300, 300, Right),
            ] {
                let mut layout = Layout {
                    position: initial,
                    ..Default::default()
                };
                layout.anchor_at(x, tray - width, 2 * x + width - 1920);
                assert_eq!(layout.position, expected);
                assert_eq!(
                    expected.resolve().base(tray, width) + layout.taskbar_offset,
                    x
                );
            }
        }
    }
}

#[test]
fn appearance_changes_do_not_refresh_taskbar_bounds() {
    let original = Layout::default();
    let mut next = original;
    next.background_transparency = 54;
    next.progress_gradient = true;
    next.lyrics_style.size = 18;
    assert!(!original.needs_host_update(&next));
    next.taskbar_offset = 33;
    assert!(original.needs_host_update(&next));
    next.floating = Some((30, 20));
    let mut floating = next;
    floating.edge_auto_hide = !next.edge_auto_hide;
    assert!(next.needs_host_update(&floating));
}
