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
        color_mode: ColorMode::Light,
        position: Right,
        taskbar_offset: -20,
        desktop_zoom: 165,
        floating: Some((-1250, 150)),
        width: PanelWidth(325),
        taskbar_first: false,
        progress_top: true,
        progress_gradient: true,
        background: BackgroundStyle::Transparent,
        background_transparency: 82,
        desktop_capsule: false,
        mouse: [
            MouseAction::Settings,
            MouseAction::None,
            MouseAction::Mute,
            MouseAction::Previous,
            MouseAction::Next,
        ],
        rotate_cover: false,
        edge_auto_hide: false,
        tab_width: 9,
        pause_shrink: true,
        click_through: true,
        hide_fullscreen: true,
        lyrics_hidden: true,
        lyrics_style: LyricsStyle {
            alignment: LyricsAlignment::Left,
            size: 20,
            single: true,
        },
    };
    assert_eq!(Layout::read(&key), Layout::default());
    key.set_u32("blurTransparency", 73)?;
    key.set_string("backgroundStyle", "blur")?;
    let adjustable = Layout::read(&key);
    assert_eq!(adjustable.background, BackgroundStyle::Transparent);
    assert_eq!(adjustable.background_transparency, 73);
    key.set_string("backgroundStyle", "transparent")?;
    let legacy = Layout::read(&key);
    assert_eq!(legacy.background, BackgroundStyle::Transparent);
    assert_eq!(legacy.background_transparency, 100);
    let adjusted = Layout {
        background_transparency: 53,
        ..legacy
    };
    adjusted.write(&key, Some(legacy))?;
    assert_eq!(Layout::read(&key), adjusted);
    assert!(key.get_u32("panelWidth").is_err());
    legacy.write(&key, None)?;
    assert_eq!(Layout::read(&key), legacy);
    key.set_u32("lyricsCentered", 1)?;
    assert_eq!(
        Layout::read(&key).lyrics_style.alignment,
        LyricsAlignment::Center
    );
    key.set_u32("mouseDouble", MouseAction::Toggle as u32)?;
    layout.write(&key, Some(legacy))?;
    assert_eq!(Layout::read(&key), layout);
    let custom = Layout {
        position: Left,
        taskbar_offset: 42,
        floating: None,
        ..layout
    };
    let manual = Layout {
        position: Right,
        taskbar_offset: -1662,
        ..custom
    };
    manual.write(&key, None)?;
    assert_eq!(Layout::read(&key), manual);
    custom.write(&key, None)?;
    assert_eq!(Layout::read(&key), custom);
    key.set_string("position", "custom")?;
    key.set_u32("panelOffset", 75000)?;
    let migrated = Layout::read(&key);
    assert_eq!(migrated.position, Right);
    assert!(migrated.taskbar_offset <= 0);
    key.set_u32("panelOffset", FULL_RANGE + 1)?;
    assert_eq!(Layout::read(&key).position, Auto);
    key.set_string("progressStyle", "invalid")?;
    key.set_string("progressPosition", "invalid")?;
    key.set_string("position", "center")?;
    key.set_u32("panelWidth", u32::MAX)?;
    key.set_u32("desktopZoom", u32::MAX)?;
    key.set_string("occlusion", "invalid")?;
    key.set_u32("desktopCapsule", 2)?;
    for (_, name, _) in Gesture::ALL {
        key.set_u32(name, u32::MAX)?;
    }
    key.set_u32("rotateCover", 2)?;
    key.set_u32("edgeAutoHide", 2)?;
    key.set_u32("edgeTabWidth", 0)?;
    key.set_u32("pauseShrink", 2)?;
    key.set_u32("clickThrough", 2)?;
    key.set_u32("hideFullscreen", 2)?;
    key.set_u32("lyricsHidden", 0)?;
    key.set_u32("lyricsCentered", 2)?;
    key.set_string("colorMode", "invalid")?;
    key.set_u32("lyricsFontSize", 999)?;
    key.set_u32("lyricsSingleLine", 2)?;
    key.set_u32("positionLocked", 2)?;
    key.set_u32("widthLocked", 2)?;
    key.set_u32("blurTransparency", 101)?;
    key.set_string("backgroundStyle", "invalid")?;
    assert_eq!(Layout::read(&key), Layout::default());
    Ok(())
}

#[test]
fn settings_choices_are_independent() {
    let mut layout = Layout::default();
    for (p, id) in POSITIONS {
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
    assert_eq!(layout.lyrics_style.alignment, LyricsAlignment::Center);
    layout.select("lyrics-left");
    assert_eq!(layout.lyrics_style.alignment, LyricsAlignment::Left);
    assert!(layout.progress_top);
    layout.select("progress-bottom");
    assert!(!layout.progress_top);
    assert_eq!(layout.position, Right);
    layout.select("progress-top");
    assert!(layout.progress_top);
    for (style, _, id) in BACKGROUNDS {
        layout.select(id);
        assert_eq!(layout.background, style);
    }
    assert_eq!(layout.background, BackgroundStyle::Transparent);
    layout.select("background-cover");
    layout.select("auto");
    layout.select("taskbar");
    layout.select("lyrics-center");
    assert_eq!(layout, Layout::default());
}

#[test]
fn color_mode_follows_system_unless_overridden() {
    let mut layout = Layout::default();
    for system in [true, false] {
        assert_eq!(layout.color_mode.light(system), system);
        layout.select("mode-light");
        assert!(layout.color_mode.light(system));
        layout.select("mode-dark");
        assert!(!layout.color_mode.light(system));
        layout.select("mode-system");
    }
}

#[test]
fn changing_taskbar_position_preserves_desktop_coordinates() {
    for (position, id) in POSITIONS {
        let mut layout = Layout {
            position: if position == Left { Right } else { Left },
            taskbar_offset: -30,
            floating: Some((80, 100)),
            ..Layout::default()
        };
        layout.select(id);
        assert_eq!(layout.floating, Some((80, 100)));
        assert_eq!(layout.position, position);
        assert_eq!(layout.taskbar_offset, 0);
    }
}
