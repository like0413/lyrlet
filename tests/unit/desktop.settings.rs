use super::*;
use cpui_desktop::{Acquired, SingleInstance};

#[test]
#[ignore = "在 Windows 桌面短暂显示设置窗口，不写入用户配置"]
fn settings_window_smoke() -> Result<()> {
    let Acquired::Held(instance) =
        SingleInstance::acquire(&format!("lyrlet.settings.test.{}", std::process::id())).unwrap()
    else {
        panic!()
    };
    let wake = Waker::new(|| {});
    let mut desktop = Desktop {
        instance,
        wake: wake.clone(),
        updater: crate::update::Updater::new(wake),
        tray: None,
        tray_retry: None,
        enabled: true,
        layout: Layout::default(),
    };
    let handle = || WINDOW.with_borrow(|s| s.as_ref().unwrap().hwnd);
    show(&desktop)?;
    let hwnd = handle();
    show(&desktop)?;
    assert_eq!(handle(), hwnd);
    let paint = || unsafe {
        let _ = UpdateWindow(hwnd);
    };
    let click = |x: f32, y: f32| {
        paint();
        let point = WINDOW.with_borrow(|s| {
            let w = s.as_ref().unwrap();
            let x = (x * w.scale) as isize;
            let y = (y * w.scale) as isize;
            LPARAM(x | (y << 16))
        });
        unsafe {
            SendMessageW(hwnd, WM_LBUTTONDOWN, None, Some(point));
            SendMessageW(hwnd, WM_LBUTTONUP, None, Some(point));
        }
        paint();
    };
    paint();
    let preview = |name: &str| {
        if std::env::var_os("LYRLET_SETTINGS_PREVIEW").is_some() {
            // 等待 CPUI 标签页切换动画结束后再截图。
            for _ in 0..24 {
                std::thread::sleep(std::time::Duration::from_millis(16));
                WINDOW.with_borrow(|s| s.as_ref().unwrap().refresh());
                paint();
            }
            WINDOW.with_borrow(|s| {
                let snap = s.as_ref().unwrap().renderer.snapshot();
                let image = image::RgbImage::from_fn(snap.width, snap.height, |x, y| {
                    let c = snap.pixels[(y * snap.width + x) as usize];
                    image::Rgb([(c >> 16) as u8, (c >> 8) as u8, c as u8])
                });
                image.save(format!("target/settings-{name}.png")).unwrap();
            });
        }
    };
    preview("preview");
    let hit = |x: f32, y: f32| unsafe {
        let scale = WINDOW.with_borrow(|s| s.as_ref().unwrap().scale);
        let mut p = POINT {
            x: (x * scale) as i32,
            y: (y * scale) as i32,
        };
        let _ = ClientToScreen(hwnd, &mut p);
        SendMessageW(
            hwnd,
            WM_NCHITTEST,
            None,
            Some(LPARAM((p.x as u16 as isize) | ((p.y as isize) << 16))),
        )
        .0
    };
    assert_eq!(hit(222., 20.), HTCAPTION as isize);
    assert_eq!(hit(356., 20.), HTCLIENT as isize);
    for x in [74., 132., 190., 248., 306.] {
        assert_eq!(hit(x, 64.), HTCLIENT as isize);
    }
    desktop.layout.floating = Some((80, 100));
    desktop.layout.position = crate::layout::Position::Right;
    sync(&desktop);
    paint();
    preview("floating");
    click(320., 164.);
    assert!(
        matches!(take_events().as_slice(),[Event::Tray(TrayEvent::Menu(id))] if id=="background-transparent")
    );
    desktop.layout.select("background-transparent");
    desktop.layout.background_transparency = 73;
    sync(&desktop);
    paint();
    preview("transparent");
    click(250., 219.);
    assert!(matches!(
        take_events().last(),
        Some(Event::BackgroundTransparency(1..=99))
    ));
    // 采样面板左侧的文字列，避开滚动条和鼠标悬停效果。
    let text_column = || {
        WINDOW.with_borrow(|s| {
            let w = s.as_ref().unwrap();
            let frame = w.renderer.snapshot();
            let x = (40. * w.scale) as usize;
            (120..500)
                .map(|y| frame.pixels[(y as f32 * w.scale) as usize * frame.width as usize + x])
                .collect::<Vec<_>>()
        })
    };
    let wheel = |delta: i16| unsafe {
        let mut pt = POINT { x: 100, y: 300 };
        let _ = ClientToScreen(hwnd, &mut pt);
        SendMessageW(
            hwnd,
            WM_MOUSEWHEEL,
            Some(WPARAM((delta as u16 as usize) << 16)),
            Some(LPARAM((pt.x as u16 as isize) | ((pt.y as isize) << 16))),
        );
        // 测试没有运行消息循环，手动推进滚轮缓动帧后再点击目标控件。
        let mut frames = Vec::new();
        for _ in 0..12 {
            std::thread::sleep(std::time::Duration::from_millis(16));
            SendMessageW(hwnd, WM_TIMER, Some(WPARAM(1)), None);
            paint();
            frames.push(text_column());
        }
        frames.dedup();
        frames.len()
    };
    assert!(wheel(-240) >= 3, "滚轮应产生连续的中间帧");
    preview("blur-scroll");
    click(321., 627.);
    assert!(
        matches!(take_events().as_slice(),[Event::Tray(TrayEvent::Menu(id))] if id=="edge-auto-hide")
    );
    wheel(-480);
    preview("desktop-behavior");
    for (y, expected) in [
        (517., "pause-shrink"),
        (572., "click-through"),
        (627., "hide-fullscreen"),
    ] {
        click(321., y);
        assert!(
            matches!(take_events().as_slice(),[Event::Tray(TrayEvent::Menu(id))] if id==expected),
            "{expected}"
        );
    }
    wheel(720);
    desktop.layout.select("background-cover");
    sync(&desktop);
    paint();
    click(265., 572.);
    assert!(
        matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="desktop-default")
    );
    desktop.layout.select("desktop-default");
    assert!(!desktop.layout.desktop_capsule);
    sync(&desktop);
    paint();
    preview("desktop-default");
    click(321., 627.);
    assert!(
        matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="edge-auto-hide")
    );
    click(321., 572.);
    assert!(
        matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="desktop-capsule")
    );
    desktop.layout.select("desktop-capsule");
    assert!(desktop.layout.desktop_capsule && !desktop.layout.lyrics_style.single);
    sync(&desktop);
    paint();
    click(319., 368.);
    assert!(take_events().is_empty());
    click(265., 368.);
    assert!(matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="left"));
    desktop.layout.position = crate::layout::Position::Right;
    desktop.layout.taskbar_offset = -20;
    sync(&desktop);
    paint();
    preview("custom");
    sync_taskbar_offset(-123);
    paint();
    click(328., 423.);
    assert!(matches!(
        take_events().as_slice(),
        [Event::TaskbarOffset(-122)]
    ));
    click(270., 423.);
    let key = |msg, code| {
        unsafe {
            SendMessageW(hwnd, msg, Some(WPARAM(code)), None);
        }
        paint();
    };
    key(WM_KEYDOWN, VK_HOME.0 as usize);
    for _ in 0..4 {
        key(WM_KEYDOWN, VK_DELETE.0 as usize);
    }
    take_events();
    for c in "-45".bytes() {
        key(WM_CHAR, c as usize);
    }
    key(WM_KEYDOWN, VK_RETURN.0 as usize);
    assert!(matches!(
        take_events().last(),
        Some(Event::TaskbarOffset(-45))
    ));
    click(315., 368.);
    assert!(take_events().is_empty());
    desktop.layout = Layout::default();
    sync(&desktop);
    paint();
    click(302., 219.);
    assert!(
        matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="progress-gradient")
    );
    assert!(desktop.layout.floating.is_none());
    click(265., 572.);
    assert!(
        matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="desktop-default")
    );
    click(321., 627.);
    assert!(
        matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="rotate-cover")
    );
    wheel(-120);
    click(321., 627.);
    assert!(
        matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="edge-auto-hide")
    );
    wheel(-480);
    preview("docked-behavior");
    click(328., 462.);
    assert!(matches!(take_events().as_slice(), [Event::TabWidth(3)]));
    for (y, expected) in [
        (517., "pause-shrink"),
        (572., "click-through"),
        (627., "hide-fullscreen"),
    ] {
        click(321., y);
        assert!(
            matches!(take_events().as_slice(),[Event::Tray(TrayEvent::Menu(id))] if id==expected),
            "{expected}"
        );
    }
    wheel(600);
    desktop.layout.select("progress-gradient");
    sync(&desktop);
    paint();
    preview("gradient-settings");
    click(320., 313.);
    assert!(matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="right"));
    click(190., 64.);
    preview("lyrics");
    click(254., 180.);
    assert!(
        matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="lyrics-left")
    );
    desktop.layout.lyrics_style.alignment = crate::layout::LyricsAlignment::Center;
    sync(&desktop);
    paint();
    preview("center");
    click(281., 235.);
    assert!(
        matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="lyrics-single")
    );
    click(328., 290.);
    assert!(matches!(take_events().as_slice(), [Event::LyricsSize(15)]));
    click(280., 290.);
    WINDOW.with_borrow_mut(|s| s.as_mut().unwrap().ctx.input.push_key(Key::SelectAll));
    unsafe {
        for digit in b"20" {
            SendMessageW(hwnd, WM_CHAR, Some(WPARAM(*digit as usize)), None);
        }
    }
    assert!(matches!(take_events().last(), Some(Event::LyricsSize(20))));
    desktop.layout.select("lyrics-single");
    desktop.layout.lyrics_style.size = 20;
    sync(&desktop);
    paint();
    preview("single");
    click(323., 235.);
    assert!(
        matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="lyrics-double")
    );
    click(248., 64.);
    preview("mouse");
    click(260., 219.);
    preview("select");
    click(260., 258.);
    assert!(matches!(
        take_events().as_slice(),
        [Event::Mouse(
            crate::layout::Gesture::Click,
            crate::layout::MouseAction::None
        )]
    ));
    click(306., 64.);
    preview("about");
    click(238., 333.);
    assert_eq!(
        WINDOW.with_borrow(|s| s.as_ref().unwrap().app.changelog),
        Some(0)
    );
    preview("changelog");
    click(190., HEIGHT - 22.);
    assert!(
        matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="changelog")
    );
    wheel(-240);
    click(332., 65.);
    click(280., 144.);
    assert_eq!(
        WINDOW.with_borrow(|s| s.as_ref().unwrap().app.changelog),
        Some(1)
    );
    preview("history");
    click(46., 65.);
    assert_eq!(
        WINDOW.with_borrow(|s| s.as_ref().unwrap().app.changelog),
        None
    );
    click(238., 333.);
    key(WM_KEYDOWN, VK_ESCAPE.0 as usize);
    assert_eq!(
        WINDOW.with_borrow(|s| s.as_ref().unwrap().app.changelog),
        None
    );
    click(243., 277.);
    assert!(matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="github"));
    click(74., 64.);
    preview("general");
    click(321., 125.);
    assert!(
        matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="mode-light")
    );
    desktop.layout.select("mode-light");
    sync(&desktop);
    paint();
    preview("light");
    click(321., 180.);
    assert!(
        matches!(take_events().as_slice(), [Event::Tray(TrayEvent::Menu(id))] if id=="startup")
    );
    unsafe {
        SendMessageW(hwnd, WM_CLOSE, None, None);
    }
    assert!(WINDOW.with_borrow(Option::is_none));
    desktop.toggle_settings();
    assert!(is_open());
    desktop.toggle_settings();
    assert!(!is_open());
    show(&desktop)?;
    drop(desktop);
    assert!(WINDOW.with_borrow(Option::is_none));
    Ok(())
}
