use super::*;
use crate::media::Update;

fn wait_for_taskbar_buttons() {
    let start = std::time::Instant::now();
    loop {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "UIA 查询超时"
        );
        let mut msg = MSG::default();
        unsafe {
            if PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == layout::READY {
                    break;
                }
                DispatchMessageW(&msg);
            } else {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }
}

#[test]
#[ignore = "需要有 Explorer 的 Windows 桌面，验证可见面板的背景样式切换"]
fn backdrop_switch_smoke() -> Result<()> {
    let (instance, _) = initialize()?;
    let mut panel = Panel::default();
    let mut window = Window::attach(instance, &mut panel)?.ok_or("找不到任务栏")?;
    window
        .monitor
        .update(window.hwnd, layout::Layout::default(), true)?;
    wait_for_taskbar_buttons();
    window
        .monitor
        .update(window.hwnd, layout::Layout::default(), false)?;
    panel.apply(Update::Session(Some(1)));
    panel.apply(Update::Track("纯色背景切换测试".into(), "Lyrlet".into()));
    let mut ctx = panel_context(false);
    window.render(&mut ctx, &mut panel, None, true)?;
    unsafe { assert!(IsWindowVisible(window.hwnd).as_bool()) };

    // 可见窗口切换到纯色后，背景只保留设定的透明度。
    panel.background_transparency = 73;
    panel.set_background(layout::BackgroundStyle::Transparent);
    window.render(&mut ctx, &mut panel, None, true)?;
    let frame = window.surface.snapshot();
    let background = frame.pixels[frame.width as usize / 2];
    assert_eq!(background & 0xffffff, 0);
    assert!((background >> 24).abs_diff(69) <= 1);
    unsafe { assert!(IsWindowVisible(window.hwnd).as_bool()) };

    panel.background_transparency = 100;
    window.render(&mut ctx, &mut panel, None, true)?;
    assert!(
        window
            .surface
            .snapshot()
            .pixels
            .iter()
            .any(|p| p >> 24 == 0)
    );
    Ok(())
}

#[test]
#[ignore = "需要有 Explorer 的 Windows 桌面，创建隐藏子窗口并只读访问媒体会话"]
fn desktop_smoke() -> Result<()> {
    let (instance, _) = initialize()?;
    let mut panel = Panel::default();
    let mut window = Window::attach(instance, &mut panel)?.ok_or("找不到任务栏")?;
    window
        .monitor
        .update(window.hwnd, layout::Layout::default(), true)?;
    // SAFETY: 此测试只读取本线程创建的窗口。
    unsafe {
        assert!(!IsWindowVisible(window.hwnd).as_bool());
        let mut rect = RECT::default();
        GetClientRect(window.hwnd, &mut rect)?;
        println!(
            "child {} x {}, scale {}",
            rect.right, rect.bottom, window.scale
        );
    }
    // 在隐藏窗口验证真实 Explorer 按钮查询、裁剪与恢复，等待期间处理 UIA 消息。
    let mut layout = layout::Layout::default();
    layout.select("taskbar");
    window.monitor.update(window.hwnd, layout, true)?;
    wait_for_taskbar_buttons();
    for id in ["left", "right", "component", "auto"] {
        layout.select(id);
        window.monitor.update(window.hwnd, layout, false)?;
        let mut rect = RECT::default();
        unsafe {
            GetWindowRect(window.hwnd, &mut rect)?;
        }
        assert_eq!(rect.right - rect.left, panel.width.pixels(window.scale));
        println!(
            "{id}: x={}, visible={}",
            rect.left,
            window.monitor.visible()
        );
    }
    assert!(window.monitor.visible());
    for id in ["left", "right"] {
        layout.select(id);
        window.monitor.update(window.hwnd, layout, false)?;
        let mut before = RECT::default();
        unsafe {
            GetWindowRect(window.hwnd, &mut before)?;
        }
        let end = before.right - before.left - 1;
        let (grip, fixed, delta) = if id == "left" {
            (end, 0, 50)
        } else {
            (0, end, -50)
        };
        let hit = |x| {
            window.monitor.drag_at(
                POINT {
                    x,
                    y: window.height / 2,
                },
                panel.height,
                500,
                panel.width,
                window.scale,
            )
        };
        assert_eq!(hit(fixed).map(|d| d.moving()), (fixed == 0).then_some(true));
        let mut ctx = panel_context(false);
        let mut msg = MSG {
            hwnd: window.hwnd,
            message: WM_LBUTTONDOWN,
            lParam: LPARAM(grip as isize),
            pt: POINT { x: 500, y: 0 },
            ..Default::default()
        };
        window.pointer(&msg, &mut ctx, &mut panel)?;
        assert!(window.drag.is_some() && !ctx.input.pressed);
        msg.pt.x += delta;
        msg.message = WM_MOUSEMOVE;
        assert!(window.pointer(&msg, &mut ctx, &mut panel)?);
        window.render(&mut ctx, &mut panel, None, false)?;
        msg.message = WM_LBUTTONUP;
        window.pointer(&msg, &mut ctx, &mut panel)?;
        assert!(window.drag.is_none() && !ctx.input.released);
        let mut after = RECT::default();
        unsafe {
            GetWindowRect(window.hwnd, &mut after)?;
        }
        assert_eq!(after.right - after.left, panel.width.pixels(window.scale));
        assert!(after.right - after.left > end + 1);
        if id == "left" {
            assert_eq!(before.left, after.left);
        } else {
            assert_eq!(before.right, after.right);
        }
        panel.width = layout.width;
        window.render(&mut ctx, &mut panel, None, false)?;
    }
    // 模拟从左侧移到自定义位置，两侧都能调宽，拖动封面仍能继续移动。
    layout.select("left");
    window.monitor.update(window.hwnd, layout, false)?;
    let mut ctx = panel_context(false);
    let handle = (panel.height / 2. * window.scale).round() as i32;
    let mut msg = MSG {
        hwnd: window.hwnd,
        message: WM_LBUTTONDOWN,
        lParam: LPARAM(((window.height as isize / 2) << 16) + handle as isize),
        pt: POINT {
            x: window.monitor.bar_rect()?.left + 100,
            y: window.monitor.bar_rect()?.top + 1,
        },
        ..Default::default()
    };
    for y in [0, window.height - 1] {
        assert!(
            window
                .monitor
                .drag_at(
                    POINT { x: handle, y },
                    panel.height,
                    100,
                    panel.width,
                    window.scale,
                )
                .is_some_and(|d| d.moving())
        );
    }
    let edge = panel.width.pixels(window.scale) - 1;
    let hit = |x| {
        window
            .monitor
            .drag_at(
                POINT {
                    x,
                    y: window.height / 2,
                },
                panel.height,
                100,
                panel.width,
                window.scale,
            )
            .map(|d| d.moving())
    };
    assert_eq!(hit(handle), Some(true));
    assert_eq!(hit(edge), Some(false));
    window.pointer(&msg, &mut ctx, &mut panel)?;
    let drag = window.drag.unwrap();
    assert!(drag.moving() && panel.moving);
    let mut before = RECT::default();
    unsafe {
        GetWindowRect(window.hwnd, &mut before)?;
    }
    msg.message = WM_MOUSEMOVE;
    msg.pt.x += 80;
    assert!(!window.pointer(&msg, &mut ctx, &mut panel)?);
    let mut after = RECT::default();
    unsafe {
        GetWindowRect(window.hwnd, &mut after)?;
    }
    assert_eq!(after.left - before.left, 80);
    assert_eq!(window.monitor.taskbar_offset().unwrap(), 80);
    assert_eq!(after.right - before.right, 80);
    msg.message = WM_LBUTTONUP;
    window.pointer(&msg, &mut ctx, &mut panel)?;
    assert!(!panel.moving && window.drag.is_none());
    let custom = window.monitor.finish_drag(drag, layout, panel.width);
    assert_ne!(custom, layout);
    window.monitor.update(window.hwnd, custom, false)?;
    let hit = |x| {
        window
            .monitor
            .drag_at(
                POINT {
                    x,
                    y: window.height / 2,
                },
                panel.height,
                0,
                panel.width,
                window.scale,
            )
            .unwrap()
            .moving()
    };
    assert!(!hit(0));
    assert!(hit(handle));
    assert!(!hit(after.right - after.left - 1));
    let mut offset = window.monitor.taskbar_offset().unwrap();
    assert_eq!(custom.position, layout.position);
    assert_eq!(offset, custom.taskbar_offset);
    offset += 1;
    let mut adjusted = custom;
    adjusted.taskbar_offset = offset;
    window.monitor.update(window.hwnd, adjusted, false)?;
    assert_eq!(window.monitor.taskbar_offset(), Some(offset));
    for position in [layout::Position::Left, layout::Position::Right] {
        adjusted.position = position;
        adjusted.taskbar_offset = 0;
        window.monitor.update(window.hwnd, adjusted, false)?;
        let mut anchor = RECT::default();
        unsafe {
            GetWindowRect(window.hwnd, &mut anchor)?;
        }
        for delta in [-15, 15] {
            adjusted.taskbar_offset = delta;
            window.monitor.update(window.hwnd, adjusted, false)?;
            unsafe {
                GetWindowRect(window.hwnd, &mut after)?;
            }
            assert_eq!(after.left - anchor.left, delta);
            assert_eq!(window.monitor.taskbar_offset(), Some(delta));
        }
    }
    // 松手前仍显示相对原基准的偏移，松手后按实际落点换算。
    adjusted.position = layout::Position::Right;
    adjusted.taskbar_offset = 0;
    window.monitor.update(window.hwnd, adjusted, false)?;
    let right_drag = window
        .monitor
        .drag_at(
            POINT {
                x: handle,
                y: window.height / 2,
            },
            panel.height,
            100,
            panel.width,
            window.scale,
        )
        .unwrap();
    unsafe {
        GetWindowRect(window.hwnd, &mut after)?;
    }
    let span = after.left - before.left;
    window.monitor.drag_to(right_drag, 100 - span, window.scale);
    window
        .monitor
        .place(window.hwnd, after.right - after.left, false)?;
    assert_eq!(window.monitor.taskbar_offset(), Some(-span));
    let dropped = window
        .monitor
        .finish_drag(right_drag, adjusted, panel.width);
    assert_eq!(dropped.position, layout::Position::Left);
    assert_eq!(dropped.taskbar_offset, 0);
    assert_eq!(window.monitor.taskbar_offset(), Some(0));
    window.monitor.update(window.hwnd, layout, false)?;
    let (tx, rx) = mpsc::channel();
    tx.send(Event::Stop)?;
    let (updates, queue) = mpsc::channel();
    std::thread::spawn(move || media::run(true, tx, rx, |data| updates.send(data).unwrap()))
        .join()
        .unwrap()?;
    let mut art = false;
    for update in queue {
        match &update {
            Update::Track(name, _) => println!("title available: {}", !name.is_empty()),
            Update::Art(_) => art = true,
            Update::Playback(state) => println!("controls: {:?}", state.enabled),
            _ => {}
        }
        panel.apply(update);
    }
    println!("session: {}, cover: {}", panel.session.is_some(), art);
    {
        let target = &mut window.surface;
        target.render(&mut panel_context(false), &mut panel, false);
        let frame = target.snapshot();
        assert_eq!(frame.width, panel.width.pixels(window.scale) as u32);
        assert!(!frame.pixels.is_empty());
    }
    // 隐藏窗口验证渐变定时器正常启停，不向实际播放器发送命令。
    panel.apply(Update::Session(None));
    panel.apply(Update::Session(Some(1)));
    let mut ctx = panel_context(false);
    for shade in [60, 180] {
        let color = image::Rgba([shade, shade, shade, 255]);
        panel.apply(Update::Art(crate::cover::Cover {
            theme: None,
            foreground: image::RgbaImage::from_pixel(68, 68, color),
            background: image::RgbaImage::from_pixel(480, 96, color),
        }));
    }
    window.render(&mut ctx, &mut panel, None, true)?;
    assert!(window.frame_ms.is_some());
    window.render(&mut ctx, &mut panel, None, false)?;
    assert!(window.frame_ms.is_none());
    window.render(&mut ctx, &mut panel, None, true)?;
    assert!(window.frame_ms.is_some());
    panel.advance(std::time::Instant::now() + std::time::Duration::from_secs(1));
    window.render(&mut ctx, &mut panel, None, true)?;
    assert!(window.frame_ms.is_none());
    for top in [true, false] {
        panel.progress_top = top;
        window.render(&mut ctx, &mut panel, None, true)?;
        for fraction in [1., 0.99, 0.01, 0.] {
            panel.apply(Update::Progress(crate::media::Timeline::test(fraction)));
            window.progress(&panel)?;
        }
    }
    if std::env::var_os("LYRLET_BENCH").is_some() {
        measure_panel(&mut window, panel)?;
    }
    Ok(())
}

fn measure_panel(window: &mut Window, mut panel: Panel) -> Result<()> {
    use std::time::Instant;
    let mut ctx = panel_context(false);
    panel.apply(Update::Track(
        "一首很长很长的歌曲用于测量滚动性能 (Live 2026)".into(),
        "歌手".into(),
    ));
    panel.apply(Update::Playback(media::Playback::playing_for_test()));
    window.render(&mut ctx, &mut panel, None, true)?;
    for _ in 0..3 {
        let start = Instant::now();
        for _ in 0..1500 {
            panel.scroll_tick(Instant::now());
            let region = panel.scroll_bounds();
            assert!(region.is_some());
            window.render(&mut ctx, &mut panel, region, true)?;
        }
        let scroll = start.elapsed() / 1500;
        let start = Instant::now();
        let mut draws = 0;
        for i in 0..500 {
            let msg = MSG {
                message: WM_MOUSEMOVE,
                lParam: LPARAM((30 << 16) + 70 + i % 100),
                ..Default::default()
            };
            if window.pointer(&msg, &mut ctx, &mut panel)? {
                draws += 1;
                window.render(&mut ctx, &mut panel, None, true)?;
            }
        }
        let hover = start.elapsed() / 500;
        let start = Instant::now();
        for i in 0..500 {
            panel.apply(Update::Progress(crate::media::Timeline::test(
                (i % 300) as f64 / 300.,
            )));
            window.progress(&panel)?;
        }
        println!(
            "scroll={scroll:?}, hover={hover:?} ({draws} draws), progress={:?}",
            start.elapsed() / 500
        );
    }
    Ok(())
}
