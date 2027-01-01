use super::*;
use crate::media::Update;

#[test]
fn only_button_down_dismisses() {
    for flags in [1, 4, 16, 64, 256] {
        assert!(mouse_down(flags));
    }
    for flags in [0, 2, 8, 32, 128, 512, 1024, 2048] {
        assert!(!mouse_down(flags));
    }
}

#[test]
fn desktop_zoom_fits_work_area() {
    let work = RECT {
        left: -1280,
        top: 0,
        right: 0,
        bottom: 960,
    };
    assert_eq!(
        zoom_limit(work, layout::PanelWidth::clamped(240), 48., 1.25),
        400
    );
    assert_eq!(zoom_limit(work, layout::PanelWidth::MAX, 48., 1.5), 177);
    assert_eq!(zoom_limit(work, layout::PanelWidth::MAX, 48., 3.), 100);
}

#[test]
fn snap_edges_and_screen_centers_independently() {
    let screen = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 1080,
    };
    let work = RECT {
        bottom: 1040,
        ..screen
    };
    let size = SIZE { cx: 240, cy: 48 };
    for (x, y, a, b, edge) in [
        (-1086, 522, -1080, 516, None),
        (-1079, 211, -1080, 211, None),
        (-400, 511, -400, 516, None),
        (-1913, 512, -1920, 516, Some(Edge::Left)),
        (-1073, 985, -1080, 992, Some(Edge::Bottom)),
        (-247, 3, -240, 0, Some(Edge::Top)),
        (-1069, 505, -1069, 505, None),
    ] {
        for moving in [true, false] {
            let (p, e) = snap(POINT { x, y }, size, work, screen, 10, moving);
            assert_eq!((p.x, p.y, e), (a, b, edge));
        }
    }
    // 跨屏拖动不能被原屏边界截住。
    let outside = POINT { x: -100, y: 300 };
    assert_eq!(snap(outside, size, work, screen, 10, true).0.x, -100);
    assert_eq!(snap(outside, size, work, screen, 10, false).0.x, -240);
}

#[test]
fn snap_to_nearest_work_edge() {
    let work = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 1040,
    };
    let size = SIZE { cx: 240, cy: 48 };
    for (x, y, a, b, e) in [
        (-1912, 300, -1920, 300, Some(Edge::Left)),
        (-100, 300, -240, 300, Some(Edge::Right)),
        (-500, -20, -500, 0, Some(Edge::Top)),
        (-500, 990, -500, 992, Some(Edge::Bottom)),
        (-500, 500, -500, 496, None),
        (-500, 470, -500, 470, None),
    ] {
        let (p, edge) = snap(POINT { x, y }, size, work, work, 10, false);
        assert_eq!((p.x, p.y, edge), (a, b, e));
    }
}

#[test]
#[ignore = "需要 Explorer 桌面，短暂显示测试面板"]
fn floating_smoke() -> Result<()> {
    let (instance, _) = initialize()?;
    let mut panel = Panel::default();
    panel.apply(Update::Session(Some(1)));
    let mut w = Window::attach(instance, &mut panel)?.unwrap();
    let original = w.height;
    for scale in [1., 1.5, 2., 1.25 * 1.37, 2.75, 3.99, 5., w.bar_scale] {
        w.rescale(scale)?;
        w.surface
            .render(&mut panel_context(false), &mut panel, false);
        assert_eq!(w.surface.snapshot().height as i32, w.height);
        assert_eq!(w.surface.snapshot().width as i32, panel.width.pixels(scale));
    }
    assert_eq!(w.height, original);
    let layout = layout::Layout {
        // 直接按原始尺寸拖动，任务栏按钮的异步查询由 desktop_smoke 单独验证。
        position: layout::Position::Left,
        taskbar_first: false,
        desktop_zoom: 100,
        desktop_capsule: false,
        ..Default::default()
    };
    w.monitor.update(w.hwnd, layout, true)?;
    let mut ctx = panel_context(false);
    w.render(&mut ctx, &mut panel, None, true)?;
    let bar = w.monitor.bar_rect()?;
    let grip = (panel.height * 0.5 * w.scale).round() as i32;
    let mut rect = RECT::default();
    unsafe {
        GetWindowRect(w.hwnd, &mut rect)?;
    }
    let mut msg = MSG {
        message: WM_LBUTTONDOWN,
        hwnd: w.hwnd,
        pt: POINT {
            x: rect.left + grip,
            y: rect.top + original / 2,
        },
        lParam: LPARAM(((original as isize / 2) << 16) + grip as isize),
        ..Default::default()
    };
    w.pointer(&msg, &mut ctx, &mut panel)?;
    msg.message = WM_MOUSEMOVE;
    msg.pt = POINT {
        x: bar.left + 180,
        y: bar.top - 180,
    };
    w.pointer(&msg, &mut ctx, &mut panel)?;
    w.render(&mut ctx, &mut panel, None, true)?;
    assert!(w.shadow.is_some());
    let popup = w.hwnd;
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        GetMonitorInfoW(
            MonitorFromWindow(popup, MONITOR_DEFAULTTONEAREST),
            &mut info,
        )
        .ok()?;
    }
    let r = info.rcMonitor;
    let center = POINT {
        x: centered(r.left, r.right, panel.width.pixels(w.scale)),
        y: centered(r.top, r.bottom, w.height),
    };
    for (dx, dy, v, h) in [
        (4, 60, true, false),
        (60, 4, false, true),
        (4, 4, true, true),
        (60, 60, false, false),
    ] {
        let p = POINT {
            x: center.x + dx,
            y: center.y + dy,
        };
        w.float_to(p, p, panel.width, Placement::Dragging)?;
        assert_eq!(
            (
                w.behavior.vertical.is_some(),
                w.behavior.horizontal.is_some()
            ),
            (v, h)
        );
        assert_eq!(unsafe { GetCapture() }, popup);
    }
    w.float_to(center, center, panel.width, Placement::Dragging)?;
    w.float_to(center, center, panel.width, Placement::Released)?;
    assert!(w.behavior.vertical.is_none() && w.behavior.horizontal.is_none());
    panel.apply(Update::Playback(media::Playback::default()));
    panel.apply(Update::Session(Some(2)));
    panel.apply(Update::Track("自动切歌".into(), "歌手".into()));
    w.render(&mut ctx, &mut panel, None, true)?;
    assert_eq!(w.hwnd, popup);
    assert!(unsafe { IsWindowVisible(popup).as_bool() });
    assert_eq!(w.float.as_ref().unwrap().edge, None);
    msg.pt = POINT {
        x: bar.left + grip,
        y: bar.top - 180,
    };
    w.pointer(&msg, &mut ctx, &mut panel)?;
    assert_ne!(w.hwnd, w.child);
    w.render(&mut ctx, &mut panel, None, true)?;
    assert_eq!(unsafe { GetCapture() }, w.hwnd);
    msg.hwnd = w.hwnd;
    msg.message = WM_LBUTTONUP;
    w.pointer(&msg, &mut ctx, &mut panel)?;
    w.render(&mut ctx, &mut panel, None, true)?;
    assert_eq!(w.float.as_ref().unwrap().edge, Some(Edge::Left));
    let mut saved = layout;
    saved.floating = Some(w.float.as_ref().unwrap().position);
    drop(w);
    let mut w = Window::attach(instance, &mut panel)?.unwrap();
    saved.edge_auto_hide = false;
    assert!(w.sync_host(saved, panel.width)?);
    w.render(&mut ctx, &mut panel, None, true)?;
    assert_eq!(w.float.as_ref().unwrap().edge, Some(Edge::Left));
    assert!(!w.collapsed() && !w.hide_if_idle());
    let initial_height = w.height;
    let zoom = saved.desktop_zoom;
    saved.desktop_zoom += 10;
    assert!(w.sync_host(saved, panel.width)?);
    assert!(w.height > initial_height);
    saved.desktop_zoom = zoom;
    assert!(w.sync_host(saved, panel.width)?);
    assert_eq!(w.height, initial_height);
    drop(w);
    let mut w = Window::attach(instance, &mut panel)?.unwrap();
    saved.edge_auto_hide = true;
    w.sync_host(saved, panel.width)?;
    w.render(&mut ctx, &mut panel, None, true)?;
    msg.hwnd = w.hwnd;
    assert_eq!(Some(w.float.as_ref().unwrap().position), saved.floating);
    assert!(w.float.as_ref().unwrap().hidden);
    panel.apply(Update::Session(Some(2)));
    panel.apply(Update::Track("新曲目".into(), "歌手".into()));
    w.render(&mut ctx, &mut panel, None, true)?;
    assert!(w.float.as_ref().unwrap().hidden);
    assert!(w.slide_offset().is_none());
    panel.apply(Update::Progress(media::Timeline::test(0.5)));
    w.sync_tab_progress(&panel, &msg)?;
    assert!(w.behavior.tab_watch.as_ref().unwrap().glow.is_some());
    w.layer
        .verify_edge_progress(w.height, w.behavior.tab_colors, true);
    w.sync_progress_timer(&panel)?;
    assert!(!w.progress_timer && w.collapsed());
    panel.apply(Update::Track("无进度".into(), "歌手".into()));
    w.sync_tab_progress(&panel, &msg)?;
    assert!(w.behavior.tab_watch.as_ref().unwrap().glow.is_some());
    w.layer
        .verify_edge_progress(w.height, w.behavior.tab_colors, false);
    msg.message = WM_MOUSEMOVE;
    // 旧窗口内容区域的滞留消息不应展开细条。
    msg.pt.x = bar.left + 60;
    assert!(!w.pointer(&msg, &mut ctx, &mut panel)?);
    assert_ne!(unsafe { WindowFromPoint(msg.pt) }, w.hwnd);
    msg.pt.x = bar.left + 1;
    assert_eq!(unsafe { WindowFromPoint(msg.pt) }, w.hwnd);
    saved.tab_width = 8;
    assert!(w.sync_host(saved, panel.width)?);
    assert_eq!(w.tab_size(), (8. * w.desktop_dpi).round() as i32);
    assert_eq!(
        unsafe {
            WindowFromPoint(POINT {
                x: bar.left + w.tab_size() - 1,
                y: msg.pt.y,
            })
        },
        w.hwnd
    );
    assert!(w.pointer(&msg, &mut ctx, &mut panel)?);
    assert!(!w.collapsed());
    w.sync_tab_progress(&panel, &msg)?;
    assert!(w.behavior.tab_watch.is_none());
    w.render(&mut ctx, &mut panel, None, true)?;
    assert!(!w.float.as_ref().unwrap().hidden);
    let animate = |w: &mut Window| -> Result<()> {
        assert!(w.slide_offset().is_some());
        while w.slide_offset().is_some() {
            std::thread::sleep(std::time::Duration::from_millis(15));
            w.advance_slide()?;
        }
        Ok(())
    };
    animate(&mut w)?;
    assert!(w.hide_if_idle());
    saved.edge_auto_hide = false;
    assert!(w.sync_host(saved, panel.width)?);
    w.render(&mut ctx, &mut panel, None, true)?;
    animate(&mut w)?;
    assert!(!w.collapsed());
    msg.message = MOUSE_LEAVE;
    w.pointer(&msg, &mut ctx, &mut panel)?;
    assert!(!w.hide_if_idle());
    panel.apply(Update::Track("保持展开".into(), "歌手".into()));
    w.render(&mut ctx, &mut panel, None, true)?;
    assert!(!w.collapsed());
    assert_eq!(Some(w.float.as_ref().unwrap().position), saved.floating);
    saved.edge_auto_hide = true;
    assert!(w.sync_host(saved, panel.width)?);
    msg.message = MOUSE_LEAVE;
    w.pointer(&msg, &mut ctx, &mut panel)?;
    let start = std::time::Instant::now();
    loop {
        let mut timer = MSG::default();
        if unsafe {
            PeekMessageW(&mut timer, Some(w.hwnd), WM_TIMER, WM_TIMER, PM_REMOVE).as_bool()
        } && timer.wParam.0 == HIDE
        {
            break;
        }
        assert!(start.elapsed().as_secs() < 3);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(start.elapsed() >= std::time::Duration::from_millis(650));
    assert!(w.hide_if_idle());
    animate(&mut w)?;
    unsafe {
        assert_eq!(
            WindowFromPoint(POINT {
                x: bar.left + 1,
                y: msg.pt.y
            }),
            w.hwnd
        );
        assert_ne!(
            WindowFromPoint(POINT {
                x: bar.left + w.tab_size(),
                y: msg.pt.y
            }),
            w.hwnd
        );
    }
    msg.message = WM_MOUSEMOVE;
    assert!(w.pointer(&msg, &mut ctx, &mut panel)?);
    w.render(&mut ctx, &mut panel, None, true)?;
    assert!(!w.float.as_ref().unwrap().hidden);
    animate(&mut w)?;
    assert_eq!(
        unsafe {
            WindowFromPoint(POINT {
                x: bar.left + 60,
                y: msg.pt.y,
            })
        },
        w.hwnd
    );
    saved.desktop_capsule = true;
    assert!(w.sync_host(saved, panel.width)?);
    w.render(&mut ctx, &mut panel, None, true)?;
    assert!(panel.capsule && !panel.lyrics_style.single);
    // 静态内容只启动进度计时器，已有动画帧和暂停时不再额外唤醒。
    panel.apply(Update::Playback(media::Playback::playing_for_test()));
    panel.apply(Update::Progress(media::Timeline::test(0.25)));
    w.render(&mut ctx, &mut panel, None, true)?;
    w.sync_progress_timer(&panel)?;
    assert!(!w.progress_timer && w.frame_ms.is_some());
    std::thread::sleep(std::time::Duration::from_millis(230));
    w.render(&mut ctx, &mut panel, None, true)?;
    w.sync_progress_timer(&panel)?;
    assert!(w.progress_timer && w.frame_ms.is_none());
    std::thread::sleep(std::time::Duration::from_millis(100));
    let mut tick = MSG::default();
    assert!(unsafe {
        PeekMessageW(&mut tick, Some(w.hwnd), WM_TIMER, WM_TIMER, PM_REMOVE).as_bool()
    });
    assert_eq!(tick.wParam.0, PROGRESS_TIMER);
    assert!(panel.advance_progress(std::time::Instant::now()));
    w.progress(&panel)?;
    panel.apply(Update::Playback(media::Playback::default()));
    w.sync_progress_timer(&panel)?;
    assert!(!w.progress_timer);
    // 从右上角放大，回到任务栏后再拖出，检查两个宿主的实际像素尺寸。
    let (x, y) = w.float.as_ref().unwrap().position;
    let width = panel.width.pixels(w.scale);
    let height = w.height;
    msg.message = WM_LBUTTONDOWN;
    let arc = height / 5;
    msg.lParam = LPARAM(((arc as isize) << 16) + (width - arc) as isize);
    msg.pt = POINT {
        x: x + width - arc,
        y: y + arc,
    };
    w.pointer(&msg, &mut ctx, &mut panel)?;
    assert!(w.drag.unwrap().corner().is_some());
    msg.message = WM_MOUSEMOVE;
    msg.pt.x += width;
    msg.pt.y -= height;
    w.pointer(&msg, &mut ctx, &mut panel)?;
    w.render(&mut ctx, &mut panel, None, true)?;
    assert_eq!(w.desktop_zoom, 200);
    assert_eq!(w.surface.snapshot().width as i32, width * 2);
    assert_eq!(w.surface.snapshot().height as i32, height * 2);
    assert_eq!(w.float.as_ref().unwrap().position, (x, y - height));
    msg.message = WM_LBUTTONUP;
    w.pointer(&msg, &mut ctx, &mut panel)?;
    w.render(&mut ctx, &mut panel, None, true)?;
    let (x, y) = w.float.as_ref().unwrap().position;
    msg.message = WM_LBUTTONDOWN;
    msg.lParam = LPARAM(((height as isize) << 16) + (grip * 2) as isize);
    msg.pt = POINT {
        x: x + grip * 2,
        y: y + height,
    };
    w.pointer(&msg, &mut ctx, &mut panel)?;
    let docking = w.drag.unwrap();
    assert!(docking.moving());
    msg.message = WM_LBUTTONUP;
    assert!(w.monitor.taskbar_offset().is_none());
    assert!(w.monitor.clip().highlight);
    msg.pt = POINT {
        x: bar.left + 160,
        y: bar.top + 10,
    };
    w.pointer(&msg, &mut ctx, &mut panel)?;
    w.render(&mut ctx, &mut panel, None, true)?;
    assert_eq!(w.hwnd, w.child);
    assert!(w.shadow.is_none());
    assert!(!panel.capsule && !panel.lyrics_style.single);
    unsafe {
        GetWindowRect(w.hwnd, &mut rect)?;
    }
    assert_eq!(w.height, original);
    assert_eq!(w.scale, w.bar_scale);
    assert_eq!(rect.top, bar.top);
    assert!((rect.left + grip - msg.pt.x).abs() <= 1);
    assert_eq!(w.monitor.taskbar_offset().unwrap(), rect.left - bar.left);
    assert!(!w.monitor.clip().highlight);
    let dropped = w
        .monitor
        .finish_drag(docking, layout::Layout::default(), panel.width);
    assert_eq!(dropped.position, layout::Position::Left);
    assert_eq!(dropped.taskbar_offset, rect.left - bar.left);
    msg.hwnd = w.hwnd;
    msg.message = WM_LBUTTONDOWN;
    msg.lParam = LPARAM(((original as isize / 2) << 16) + grip as isize);
    msg.pt = POINT {
        x: rect.left + grip,
        y: rect.top + original / 2,
    };
    w.pointer(&msg, &mut ctx, &mut panel)?;
    msg.message = WM_MOUSEMOVE;
    msg.pt.y -= original * 4;
    w.pointer(&msg, &mut ctx, &mut panel)?;
    assert_eq!(w.height, original * 2);
    assert_eq!(w.desktop_zoom, 200);
    msg.message = WM_LBUTTONUP;
    w.pointer(&msg, &mut ctx, &mut panel)?;
    w.render(&mut ctx, &mut panel, None, true)?;
    assert_eq!(w.surface.snapshot().height as i32, original * 2);
    assert!(panel.capsule);
    w.layer.verify_capsule(w.surface.snapshot().width as usize);
    saved.desktop_capsule = false;
    saved.desktop_zoom = w.desktop_zoom;
    assert!(w.sync_host(saved, panel.width)?);
    w.render(&mut ctx, &mut panel, None, true)?;
    assert!(!panel.capsule);
    Ok(())
}

#[test]
#[ignore = "在 Windows 桌面测量旋转开销，使用 release 和单测试线程运行"]
fn capsule_rotation_perf() -> Result<()> {
    use std::time::{Duration, Instant};
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    fn cpu() -> windows::core::Result<f64> {
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        unsafe {
            GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user)?;
        }
        let ticks = |t: &FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
        Ok((ticks(kernel) + ticks(user)) as f64 * 1e-7)
    }

    let (instance, _) = initialize()?;
    let mut panel = Panel::default();
    panel.apply(Update::Session(Some(1)));
    panel.apply(Update::Track("封面旋转测试".into(), "Lyrlet".into()));
    panel.apply(Update::Art(crate::cover::Cover {
        foreground: image::RgbaImage::from_fn(272, 272, |x, y| {
            image::Rgba([x as u8, y as u8, 185, 255])
        }),
        background: image::RgbaImage::from_pixel(480, 96, image::Rgba([44, 40, 65, 255])),
        theme: Some(0xffbc81),
    }));
    let mut w = Window::attach(instance, &mut panel)?.unwrap();
    let mut ctx = panel_context(false);
    let cores = std::thread::available_parallelism()?.get() as f64;
    for zoom in [100, 200] {
        w.sync_host(
            layout::Layout {
                desktop_capsule: true,
                desktop_zoom: zoom,
                floating: Some((80, 100)),
                edge_auto_hide: false,
                ..Default::default()
            },
            panel.width,
        )?;
        for words in [false, true] {
            let text = "旋转封面性能测试";
            panel.apply(Update::Lyrics(words.then(|| crate::lyrics::Sheet {
                duration_ms: 60000,
                lines: vec![crate::lyrics::Line {
                    start: 0,
                    end: 60000,
                    text: text.into(),
                    translation: None,
                    words: vec![crate::lyrics::Word {
                        start: 0,
                        end: 60000,
                        end_byte: text.len(),
                    }],
                }],
            })));
            let mut playback = media::Playback::playing_for_test();
            playback.extrapolate = true;
            panel.apply(Update::Playback(playback));
            for spin in [false, true] {
                panel.rotate_cover = spin;
                let sample = |ms| {
                    Update::Progress(media::Timeline {
                        position_ms: ms,
                        duration_ms: 60000,
                        sampled_at: Instant::now(),
                    })
                };
                panel.apply(sample(10000.));
                w.render(&mut ctx, &mut panel, None, true)?;
                std::thread::sleep(Duration::from_millis(320));
                w.render(&mut ctx, &mut panel, None, true)?;
                let mut frames = Vec::new();
                let mut msg = MSG::default();
                let started = Instant::now();
                let before = cpu()?;
                const SAMPLE: usize = 922;
                unsafe {
                    assert_ne!(SetTimer(Some(w.hwnd), SAMPLE, 500, None), 0);
                }
                while started.elapsed() < Duration::from_secs(6) {
                    assert!(unsafe { GetMessageW(&mut msg, None, 0, 0).0 } > 0);
                    if msg.message != WM_TIMER || msg.hwnd != w.hwnd {
                        unsafe {
                            DispatchMessageW(&msg);
                        }
                        continue;
                    }
                    if msg.wParam.0 == SAMPLE {
                        panel.apply(sample(10320. + started.elapsed().as_secs_f64() * 1000.));
                        w.progress(&panel)?;
                    } else if msg.wParam.0 == FRAME_TIMER {
                        let now = Instant::now();
                        let region = panel.scroll_bounds();
                        panel.scroll_tick(now);
                        if panel.advance_progress(now) && !panel.rotating_cover() {
                            w.progress(&panel)?;
                        }
                        w.render(&mut ctx, &mut panel, region, true)?;
                        frames.push(now.elapsed().as_secs_f64() * 1e6);
                    }
                }
                let used = cpu()? - before;
                let elapsed = started.elapsed().as_secs_f64();
                unsafe {
                    KillTimer(Some(w.hwnd), SAMPLE)?;
                }
                frames.sort_by(f64::total_cmp);
                let n = frames.len();
                println!(
                    "zoom={zoom} scale={} words={words} spin={spin} n={n} fps={:.1} mean_us={:.1} p95_us={:.1} cpu_ms={:.2} machine_pct={:.4}",
                    w.scale,
                    n as f64 / elapsed,
                    frames.iter().sum::<f64>() / n.max(1) as f64,
                    frames.get(n * 95 / 100).copied().unwrap_or_default(),
                    used * 1000.,
                    used * 100. / elapsed / cores
                );
            }
            panel.apply(Update::Playback(media::Playback::default()));
            w.render(&mut ctx, &mut panel, None, true)?;
            std::thread::sleep(Duration::from_millis(650));
            w.render(&mut ctx, &mut panel, None, true)?;
            assert_eq!(w.frame_ms, None);
        }
    }
    Ok(())
}

#[test]
fn top_tab_is_twice_as_long_as_side_tabs() {
    for h in [48, 61, 120] {
        let w = 5 * h;
        let top = Edge::Top.tab_length(w, h);
        assert_eq!(top, 2 * Edge::Left.tab_length(w, h));
        assert_eq!(top, 2 * Edge::Right.tab_length(w, h));
        assert_eq!(Edge::Bottom.tab_length(w, h), h);
    }
    assert_eq!(Edge::Top.tab_length(90, 60), 90);
}

#[test]
fn fullscreen_requires_the_whole_panel_monitor() {
    let screen = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 1080,
    };
    assert!(covers_monitor(screen, screen));
    assert!(!covers_monitor(
        RECT {
            bottom: 1040,
            ..screen
        },
        screen
    ));
    assert!(!covers_monitor(RECT { top: 30, ..screen }, screen));
    assert!(!covers_monitor(
        RECT {
            left: 0,
            right: 1920,
            ..screen
        },
        screen
    ));
}

#[test]
#[ignore = "需要 Explorer 桌面，短暂显示测试面板"]
fn behavior_floating_smoke() -> Result<()> {
    let (instance, _) = initialize()?;
    let mut panel = Panel::default();
    panel.apply(Update::Session(Some(1)));
    let mut w = Window::attach(instance, &mut panel)?.unwrap();
    let mut ctx = panel_context(false);
    let mut l = layout::Layout {
        floating: Some((160, 180)),
        click_through: true,
        pause_shrink: true,
        taskbar_first: false,
        ..Default::default()
    };
    let event = MSG::default();
    w.sync_host(l, panel.width)?;
    assert!(w.sync_behavior(l, &mut panel, &mut ctx, &event, true)?);
    assert!(w.behavior.waiting && !w.edge_auto_hide);
    assert_ne!(
        unsafe { GetWindowLongW(w.hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0,
        0
    );
    let shrink = MSG {
        hwnd: w.hwnd,
        message: WM_TIMER,
        wParam: WPARAM(SHRINK),
        ..Default::default()
    };
    assert!(w.sync_behavior(l, &mut panel, &mut ctx, &shrink, false)?);
    w.render(&mut ctx, &mut panel, None, true)?;
    let full = panel.width.pixels(w.scale);
    assert_eq!(w.visible_width(), full);
    let step = |w: &mut Window, ms| -> Result<()> {
        w.behavior.fold.as_mut().unwrap().start -= std::time::Duration::from_millis(ms);
        w.advance_fold().map(|_| ())
    };
    step(&mut w, 45)?;
    assert!(w.visible_width() > w.height && w.visible_width() < full);
    w.layer
        .verify_centered_capsule(full as usize, w.visible_width() as usize);
    step(&mut w, 180)?;
    assert!(w.behavior.fold.is_none());
    w.render(&mut ctx, &mut panel, None, true)?;
    assert!(panel.cover_only);
    w.layer
        .verify_centered_capsule(full as usize, w.height as usize);
    assert_eq!(w.fold_offset(), (full - w.height) / 2);
    let compact_width = w.visible_width();
    assert!(w.behavior.compact && compact_width == w.height && w.frame_ms.is_none());
    let pos = w.float.as_ref().unwrap().position;
    panel.apply(Update::Playback(media::Playback::playing_for_test()));
    assert!(w.sync_behavior(l, &mut panel, &mut ctx, &event, false)?);
    w.render(&mut ctx, &mut panel, None, true)?;
    assert!(!panel.cover_only);
    assert_eq!(w.visible_width(), compact_width);
    step(&mut w, 45)?;
    assert!(w.visible_width() > compact_width && w.visible_width() < full);
    step(&mut w, 180)?;
    assert!(w.behavior.fold.is_none());
    assert_eq!(w.visible_width(), panel.width.pixels(w.scale));
    assert_eq!(w.float.as_ref().unwrap().position, pos);
    panel.apply(Update::Playback(media::Playback::default()));
    w.sync_behavior(l, &mut panel, &mut ctx, &event, false)?;
    w.sync_behavior(l, &mut panel, &mut ctx, &shrink, false)?;
    assert!(w.behavior.compact);
    step(&mut w, 45)?;
    let midway = w.visible_width();
    l.click_through = false;
    l.edge_auto_hide = false;
    w.sync_host(l, panel.width)?;
    w.sync_behavior(l, &mut panel, &mut ctx, &event, true)?;
    assert_eq!(
        unsafe { GetWindowLongW(w.hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0,
        0
    );
    ctx.input.pointer = Some((12., 12.));
    assert!(w.sync_behavior(l, &mut panel, &mut ctx, &event, false)?);
    assert!(!w.behavior.compact);
    assert_eq!(w.visible_width(), midway);
    step(&mut w, 180)?;
    assert_eq!(w.visible_width(), full);
    w.render(&mut ctx, &mut panel, None, true)?;
    w.set_fullscreen_hidden(true, &mut ctx)?;
    assert!(w.shadow.is_none() && !unsafe { IsWindowVisible(w.hwnd).as_bool() });
    w.set_fullscreen_hidden(false, &mut ctx)?;
    w.render(&mut ctx, &mut panel, None, true)?;
    assert!(unsafe { IsWindowVisible(w.hwnd).as_bool() });
    l.hide_fullscreen = true;
    w.sync_behavior(l, &mut panel, &mut ctx, &event, true)?;
    assert!(w.behavior.watching);
    l.floating = None;
    w.sync_host(l, panel.width)?;
    assert!(!w.behavior.watching && !w.behavior.hidden && !w.behavior.compact);
    Ok(())
}
