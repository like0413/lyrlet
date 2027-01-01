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
        (-500, 500, -500, 500, None),
    ] {
        let (p, edge) = snap(POINT { x, y }, size, work, 10);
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
    msg.message = WM_MOUSEMOVE;
    // 旧窗口内容区域的滞留消息不应展开细条。
    msg.pt.x = bar.left + 60;
    assert!(!w.pointer(&msg, &mut ctx, &mut panel)?);
    assert_ne!(unsafe { WindowFromPoint(msg.pt) }, w.hwnd);
    msg.pt.x = bar.left + 1;
    assert_eq!(unsafe { WindowFromPoint(msg.pt) }, w.hwnd);
    assert!(w.pointer(&msg, &mut ctx, &mut panel)?);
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
    w.pointer(&msg, &mut ctx, &mut panel)?;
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
    assert!(w.drag.unwrap().moving());
    msg.message = WM_LBUTTONUP;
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
