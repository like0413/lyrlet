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
        desktop_zoom: 165,
        floating: Some((-1250, 150)),
        width: PanelWidth(325),
        taskbar_first: true,
        progress_top: true,
        background: BackgroundStyle::Blur,
        edge_auto_hide: false,
        lyrics_hidden: true,
        lyrics_centered: true,
        locks: DragLocks {
            position: true,
            width: false,
        },
    };
    assert!(Layout::read(&key).edge_auto_hide);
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
    key.set_u32("desktopZoom", u32::MAX)?;
    key.set_string("occlusion", "invalid")?;
    key.set_u32("edgeAutoHide", 2)?;
    key.set_u32("lyricsHidden", 0)?;
    key.set_u32("lyricsCentered", 2)?;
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
    assert!(layout.edge_auto_hide);
    layout.select("edge-auto-hide");
    assert!(!layout.edge_auto_hide);
    layout.select("edge-auto-hide");
    layout.select("lyrics");
    assert!(layout.lyrics_hidden);
    layout.select("lyrics");
    assert!(!layout.lyrics_hidden);
    layout.select("lyrics-center");
    assert!(layout.lyrics_centered);
    layout.select("lyrics-left");
    assert!(!layout.lyrics_centered);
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
