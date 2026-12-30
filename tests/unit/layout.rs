use super::*;

#[test]
fn preferences_round_trip_and_invalid_values_fall_back() -> windows_registry::Result<()> {
    let tx = windows_registry::Transaction::new()?;
    let key = CURRENT_USER
        .options()
        .read()
        .write()
        .create()
        .transaction(&tx)
        .open(r"Software\LyrletLayoutTest")?;
    let layout = Layout {
        position: Right,
        floating: Some((-1250, 150)),
        width: PanelWidth(325),
        taskbar_first: true,
        progress_top: true,
        background: BackgroundStyle::Blur,
        lyrics_hidden: true,
        locks: DragLocks {
            position: true,
            width: false,
        },
    };
    key.set_u32("dragLocked", 1)?;
    assert_eq!(
        Layout::read(&key).locks,
        DragLocks {
            position: true,
            width: true
        }
    );
    layout.write(&key)?;
    assert_eq!(Layout::read(&key), layout);
    let custom = Layout {
        position: Custom(35791),
        floating: None,
        ..layout
    };
    custom.write(&key)?;
    assert_eq!(Layout::read(&key), custom);
    key.set_u32("panelOffset", FULL_RANGE + 1)?;
    assert_eq!(Layout::read(&key).position, Auto);
    key.set_string("progressPosition", "invalid")?;
    key.set_string("position", "center")?;
    key.set_u32("panelWidth", u32::MAX)?;
    key.set_string("occlusion", "invalid")?;
    key.set_u32("lyricsHidden", 0)?;
    key.set_u32("positionLocked", 2)?;
    key.set_u32("widthLocked", 2)?;
    key.set_string("backgroundStyle", "invalid")?;
    assert_eq!(Layout::read(&key), Layout::default());
    Ok(())
}

#[test]
fn menu_choices_are_independent() {
    let mut layout = Layout::default();
    for (p, id, _) in POSITIONS {
        layout.select(id);
        layout.select("taskbar");
        assert_eq!(layout.position, p);
        assert!(layout.taskbar_first);
        layout.select("component");
        assert_eq!(layout.position, p);
        assert!(!layout.taskbar_first);
    }
    layout.select("lyrics");
    assert!(layout.lyrics_hidden);
    layout.select("lyrics");
    assert!(!layout.lyrics_hidden);
    layout.select("lock-position");
    assert!(layout.locks.position && !layout.locks.width);
    layout.select("lock-width");
    assert!(layout.locks.position && layout.locks.width);
    layout.select("lock-position");
    assert!(!layout.locks.position && layout.locks.width);
    layout.select("lock-width");
    assert_eq!(layout.locks, DragLocks::default());
    assert!(layout.progress_top);
    layout.select("progress-bottom");
    assert!(!layout.progress_top);
    assert_eq!(layout.position, Right);
    layout.select("progress-top");
    assert!(layout.progress_top);
    for (style, _, id, _) in BACKGROUNDS {
        layout.select(id);
        assert_eq!(layout.background, style);
    }
    assert_eq!(layout.background, BackgroundStyle::Blur);
    layout.select("background-cover");
    layout.select("auto");
    assert_eq!(layout, Layout::default());
}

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
