use super::*;
use cpui::{Context, Offscreen, Theme};
use image::{Rgba, RgbaImage};

const WIDTH: f32 = 240.;

fn blend_text(dest: &mut [u32], bg: &[u32], mask: &[u32]) {
    for ((out, &color), &ink) in dest.iter_mut().zip(bg).zip(mask) {
        let channel = |shift: u32| {
            let c = (color >> shift) & 255;
            let a = (ink >> shift) & 255;
            (c + ((255 - c) * a + 127) / 255) << shift
        };
        *out = (color & 0xff000000) | channel(0) | channel(8) | channel(16);
    }
}

#[test]
fn tab_progress_keeps_original_cover_color_even_in_light_mode() {
    let mut panel = Panel {
        system_light: true,
        background: BackgroundStyle::Transparent,
        ..Default::default()
    };
    panel.apply(Update::Progress(crate::media::Timeline::test(0.5)));
    for theme in [None, Some(0xffffff), Some(0), Some(0xef4444)] {
        panel.theme = theme;
        assert_eq!(
            panel.tab_progress().unwrap().1,
            theme.unwrap_or(DEFAULT_PROGRESS)
        );
    }
}

#[test]
fn new_theme_recolors_only_the_existing_line() {
    let mut panel = Panel {
        width: PanelWidth::clamped(WIDTH as u32),
        height: 48.,
        ..Default::default()
    };
    let mut ctx = Context::new(Theme::dark());
    let mut surface = Surface::new(48., 1.25).unwrap();
    panel.apply(art(80));
    panel.apply(Update::Progress(crate::media::Timeline::test(0.5)));
    surface.render(&mut ctx, &mut panel, false);
    let original = surface.snapshot().pixels.clone();
    let Update::Art(mut cover) = art(80) else {
        unreachable!()
    };
    cover.theme = Some(0xef4444);
    panel.apply(Update::Art(cover));
    surface.render(&mut ctx, &mut panel, false);
    for (i, &pixel) in surface.snapshot().pixels.iter().enumerate() {
        assert_eq!(
            pixel,
            if i / 300 < 3 && i % 300 < 150 {
                0xffef4444
            } else {
                original[i]
            }
        );
    }
    panel.apply(Update::Progress(crate::media::Timeline::test(0.75)));
    surface.progress(&panel);
    assert_eq!(surface.snapshot().pixels[224], 0xffef4444);
    panel.apply(Update::NoArt);
    surface.render(&mut ctx, &mut panel, false);
    assert_eq!(surface.snapshot().pixels[0], 0xff000000 | DEFAULT_PROGRESS);
}

#[test]
fn progress_only_touches_changed_pixels_and_clears_on_seek_or_track_change() {
    let mut panel = Panel {
        width: PanelWidth::clamped(WIDTH as u32),
        height: 48.,
        ..Default::default()
    };
    panel.apply(Update::Track(
        "很长很长很长的歌曲名字".into(),
        "歌手".into(),
    ));
    panel.playback.playing = true;
    panel.apply(art(80));
    let mut ctx = Context::new(Theme::dark());
    let mut surface = Surface::new(48., 1.25).unwrap();
    surface.render(&mut ctx, &mut panel, false);
    let base = surface.snapshot().pixels.clone();
    panel.apply(Update::Progress(crate::media::Timeline::test(0.5)));
    assert_eq!(surface.progress(&panel), Some([0, 0, 150, 3]));
    panel.apply(Update::Progress(crate::media::Timeline::test(0.501)));
    assert_eq!(surface.progress(&panel), None);
    panel.apply(Update::Progress(crate::media::Timeline::test(0.25)));
    assert_eq!(surface.progress(&panel), Some([75, 0, 150, 3]));
    for (i, &pixel) in surface.snapshot().pixels.iter().enumerate() {
        assert_eq!(
            pixel,
            if i / 300 < 3 && i % 300 < 75 {
                0xff56e4cb
            } else {
                base[i]
            }
        );
    }
    panel.progress_top = false;
    surface.render(&mut ctx, &mut panel, false);
    panel.scroll_tick(Instant::now());
    surface.render(&mut ctx, &mut panel, true);
    assert_eq!(surface.snapshot().pixels[59 * 300 + 74], 0xff56e4cb);
    assert_eq!(
        surface.snapshot().pixels[59 * 300 + 75],
        base[59 * 300 + 75]
    );
    assert_eq!(surface.snapshot().pixels[0], base[0]);
    panel.progress_top = true;
    surface.render(&mut ctx, &mut panel, false);
    panel.apply(Update::Track("下一首".into(), String::new()));
    surface.render(&mut ctx, &mut panel, false);
    assert_eq!(surface.snapshot().pixels[0], base[0]);
    panel.apply(Update::Progress(crate::media::Timeline::test(0.75)));
    panel.apply(Update::Session(None));
    assert_eq!(panel.progress, 0.);
    assert!(panel.progress_top);
}

#[test]
fn integer_blend_matches_full_opacity_for_all_channel_values() {
    let bg: Vec<_> = (0..65536u32)
        .map(|v| 0xff000000 | ((v >> 8) * 0x010101))
        .collect();
    let mask: Vec<_> = (0..65536u32).map(|v| (v & 255) * 0x010101).collect();
    let mut result = vec![0; bg.len()];
    blend_text(&mut result, &bg, &mask);
    for (i, pixel) in result.into_iter().enumerate() {
        let c = bg[i] & 255;
        let a = mask[i] & 255;
        let expected = c + ((255 - c) * a * 255 + 32512) / 65025;
        assert_eq!(pixel, 0xff000000 | (expected * 0x010101));
    }
}

#[test]
fn hover_changes_only_for_interactive_targets() {
    let mut panel = Panel {
        width: PanelWidth::clamped(WIDTH as u32),
        height: 48.,
        ..Default::default()
    };
    panel.playback.enabled = [true, false, true];
    assert_eq!(panel.hover_target(Some((7., 24.))), None);
    for x in [7., 20., 70., 120., 185., 238.] {
        assert_eq!(panel.hover_target(Some((x, 24.))), None);
    }
    assert_eq!(panel.hover_target(Some((153., 24.))), Some(0));
    assert_eq!(panel.hover_target(Some((217., 24.))), Some(2));
    assert_eq!(panel.hover_target(Some((217., 2.))), None);
    panel.apply(Update::Volume {
        percent: 50,
        muted: false,
    });
    assert_eq!(panel.hover_target(Some((217., 24.))), None);
}

#[test]
fn marquee_fades_only_the_glyphs() {
    let mut panel = Panel {
        width: PanelWidth::clamped(WIDTH as u32),
        height: 48.,
        ..Default::default()
    };
    panel.apply(Update::Art(crate::cover::Cover {
        theme: None,
        foreground: RgbaImage::new(68, 68),
        background: RgbaImage::from_fn(480, 96, |x, y| {
            Rgba([x as u8, (2 * y) as u8, (x + y) as u8, 255])
        }),
    }));
    let mut ctx = Context::new(Theme::dark());
    let mut target = Surface::new(48., 1.25).unwrap();
    panel.apply(Update::Track(" ".into(), "歌手".into()));
    target.render(&mut ctx, &mut panel, false);
    let clean = target.snapshot().pixels.clone();
    // 两侧均为无笔画的空格，中间的字应当可见。
    panel.apply(Update::Track("　　 歌　　　　　名".into(), "歌手".into()));
    panel.marquee.pixels = 10;
    target.render(&mut ctx, &mut panel, false);
    assert!(panel.marquee.interval_ms.is_some());
    let actual = &target.snapshot().pixels;
    assert!(clean != *actual);
    for y in 7..33 {
        for x in (67..77).chain(163..173) {
            let i = y * 300 + x;
            assert_eq!(clean[i], actual[i], "background changed at {x},{y}");
        }
    }
}

#[test]
fn scrolling_keeps_glyphs_rigid() {
    for scale in [1.25_f32, 1., 1.5, 1.75, 2.] {
        let mut panel = Panel {
            width: PanelWidth::clamped(WIDTH as u32),
            height: 48.,
            ..Default::default()
        };
        panel.apply(Update::Track(
            "这是一首很长的歌 Live 2026".into(),
            "歌手".into(),
        ));
        panel.playback.playing = true;
        let mut ctx = Context::new(Theme::dark());
        ctx.set_text_antialias(cpui::TextAntialias::Subpixel(cpui::SubpixelOrder::Rgb));
        let mut target = Surface::new(48., scale).unwrap();
        let stride = (WIDTH * scale) as usize;
        let mut last = Vec::new();
        let mut first = Vec::new();
        let mut now = Instant::now();
        for tick in 0..500 {
            if tick > 0 {
                now += Duration::from_millis([31, 30, 32, 47, 29][tick % 5]);
                panel.scroll_tick(now);
            }
            target.render(&mut ctx, &mut panel, tick > 0);
            let frame = &target.snapshot().pixels;
            if tick == 0 {
                first.clone_from(frame);
            }
            if tick > 0 && panel.marquee.pixels == 0 {
                assert!(first == *frame, "loop seam at scale {scale}");
                assert_eq!(panel.next_frame_ms(), Some((37.5 / scale).round() as u32));
                panel.scroll_tick(now + Duration::from_millis(31));
                target.render(&mut ctx, &mut panel, false);
                assert_eq!(panel.marquee.pixels, 1);
                break;
            }
            if tick > 0 {
                assert_eq!(panel.marquee.pixels as usize, tick);
                // 排除两端渐隐，平移对齐后逐行比较笔画像素。
                for y in (7. * scale) as usize..(26. * scale) as usize {
                    let a = y * stride + ((panel.text_left() + 9.) * scale) as usize;
                    let b = y * stride + (128. * scale) as usize;
                    assert!(
                        last[a + 1..b + 1] == frame[a..b],
                        "scale {scale}, tick {tick}, row {y}"
                    );
                }
            }
            last.clone_from(frame);
        }
        assert_eq!(panel.marquee.pixels, 1);
    }
}

#[test]
fn cover_has_equal_margins() {
    for (height, scale) in [(40., 1.), (48., 1.25), (48., 1.5), (52., 2.)] {
        let mut panel = Panel {
            height,
            ..Default::default()
        };
        panel.apply(Update::Art(crate::cover::Cover {
            theme: None,
            foreground: RgbaImage::from_pixel(68, 68, Rgba([255, 255, 255, 255])),
            background: RgbaImage::from_pixel(480, 96, Rgba([0, 0, 0, 255])),
        }));
        let mut surface = Surface::new(height, scale).unwrap();
        surface.render(&mut Context::new(Theme::dark()), &mut panel, false);
        let frame = surface.snapshot();
        let edge = |x: usize, y: usize| frame.pixels[y * frame.width as usize + x] & 255 > 128;
        let h = frame.height as usize;
        let left = (0..h).find(|&x| edge(x, h / 2)).unwrap();
        let top = (0..h).find(|&y| edge(h / 2, y)).unwrap();
        let bottom = (0..h).find(|&y| edge(h / 2, h - 1 - y)).unwrap();
        assert!(
            left.abs_diff(top) <= 1 && left.abs_diff(bottom) <= 1,
            "{height} {scale}: {left} {top} {bottom}"
        );
    }
}

#[test]
fn cover_keeps_light_ink_while_other_backgrounds_follow_color_mode() {
    let render = |background, system_light, background_transparency| {
        let mut panel = Panel {
            height: 48.,
            width: PanelWidth::clamped(240),
            background,
            background_transparency,
            system_light,
            ..Default::default()
        };
        panel.apply(Update::Track("Lyrlet".into(), "歌手".into()));
        let mut ctx = Context::new(if panel.light_theme() {
            Theme::light()
        } else {
            Theme::dark()
        });
        let mut surface = Surface::new(48., 1.25).unwrap();
        surface.render(&mut ctx, &mut panel, false);
        assert_eq!(
            surface.is_transparent(),
            background != BackgroundStyle::Cover
        );
        surface.snapshot().pixels.clone()
    };
    let ink = |pixels: &[u32], alpha: u32| -> Vec<u32> {
        pixels
            .iter()
            .filter(|&&p| p >> 24 != 0)
            .map(|&p| (p >> alpha) & 255)
            .collect()
    };

    let cover_dark = render(BackgroundStyle::Cover, false, 50);
    let cover_light = render(BackgroundStyle::Cover, true, 50);
    assert_eq!(cover_dark, cover_light);
    assert!(cover_dark.iter().all(|p| p >> 24 == 255));

    let solid_dark = render(BackgroundStyle::Transparent, false, 50);
    let solid_light = render(BackgroundStyle::Transparent, true, 50);
    assert_ne!(solid_dark, solid_light);
    assert!(solid_dark.iter().any(|p| p >> 24 > 0 && p >> 24 < 255));
    assert_eq!(ink(&solid_dark, 0).into_iter().max(), Some(255));

    // 透明背景在深色系统使用浅色字，在浅色系统使用深色字。
    let transparent_dark = render(BackgroundStyle::Transparent, false, 100);
    let transparent_light = render(BackgroundStyle::Transparent, true, 100);
    assert_ne!(transparent_dark, transparent_light);
    for pixels in [&transparent_dark, &transparent_light] {
        assert!(
            pixels.iter().any(|p| p >> 24 == 0),
            "transparent area expected"
        );
        assert!(pixels.iter().any(|p| p >> 24 == 255), "glyphs expected");
    }
    assert_eq!(ink(&transparent_dark, 0).into_iter().max(), Some(255));
    assert!(
        ink(&transparent_light, 0)
            .into_iter()
            .max()
            .is_some_and(|value| value <= 0x30)
    );
}

#[test]
fn transparent_scrolling_title_keeps_theme_ink_and_alpha() {
    let render = |system_light| {
        let mut panel = Panel {
            height: 48.,
            width: PanelWidth::clamped(190),
            background: BackgroundStyle::Transparent,
            background_transparency: 100,
            system_light,
            ..Default::default()
        };
        panel.apply(Update::Track(
            "这是一首很长的歌曲名字用来触发滚动".into(),
            "歌手".into(),
        ));
        panel.playback.playing = true;
        let mut ctx = Context::new(if system_light {
            Theme::light()
        } else {
            Theme::dark()
        });
        let mut surface = Surface::new(48., 1.25).unwrap();
        surface.render(&mut ctx, &mut panel, false);
        assert!(panel.marquee.mask.is_some());
        surface.snapshot().pixels.clone()
    };
    let dark = render(false);
    let light = render(true);
    assert_ne!(dark, light);
    for pixels in [&dark, &light] {
        assert!(pixels.iter().any(|p| p >> 24 == 0));
        for &pixel in pixels {
            let alpha = pixel >> 24;
            assert!((pixel >> 16) & 255 <= alpha);
            assert!((pixel >> 8) & 255 <= alpha);
            assert!(pixel & 255 <= alpha);
        }
    }
    assert_eq!(dark.iter().map(|p| p & 255).max(), Some(255));
    assert!(
        light
            .iter()
            .map(|p| p & 255)
            .max()
            .is_some_and(|v| v <= 0x30)
    );
}

#[test]
fn transparent_volume_indicator_uses_theme_ink() {
    for system_light in [false, true] {
        let mut panel = Panel {
            height: 48.,
            width: PanelWidth::clamped(240),
            background: BackgroundStyle::Transparent,
            background_transparency: 100,
            system_light,
            ..Default::default()
        };
        panel.apply(Update::Volume {
            percent: 48,
            muted: false,
        });
        let mut ctx = Context::new(if system_light {
            Theme::light()
        } else {
            Theme::dark()
        });
        let mut surface = Surface::new(48., 1.25).unwrap();
        surface.render(&mut ctx, &mut panel, false);
        let pixels = &surface.snapshot().pixels;
        let host = (10 * 300 + 120) as usize;
        assert!(pixels.iter().any(|p| p >> 24 > 0 && p >> 24 < 255));
        if system_light {
            // 浅色任务栏上的音量面板使用近白底和深色图标、文字。
            assert!(pixels[host] >> 24 > 180);
            assert!((pixels[host] & 255) > 180);
            assert!(pixels.iter().any(|&p| {
                let alpha = p >> 24;
                alpha > 0 && (p >> 16) & 255 < 80 && (p >> 8) & 255 < 80 && (p & 255) < 80
            }));
        } else {
            assert!(pixels.iter().any(|&p| p >> 24 == 255 && p & 255 == 255));
        }
    }
}

#[test]
fn resizing_reflows_title_controls_and_progress_at_fractional_dpi() {
    let mut panel = Panel {
        height: 48.,
        ..Default::default()
    };
    panel.apply(Update::Track(
        "一首稍微有些长的歌曲".into(),
        "测试歌手".into(),
    ));
    panel.playback.playing = true;
    panel.playback.enabled = [true; 3];
    panel.apply(art(110));
    panel.progress = 0.5;
    let mut ctx = Context::new(Theme::dark());
    let mut surface = Surface::new(48., 1.25).unwrap();
    for width in [190, 480, 247, 479, 240] {
        panel.controls = controls::Motion::default();
        panel.width = PanelWidth::clamped(width);
        surface.render(&mut ctx, &mut panel, false);
        let pixels = panel.width.pixels(1.25) as u32;
        assert_eq!(surface.snapshot().width, pixels);
        assert_eq!(surface.line_width, pixels.div_ceil(2));
        assert_eq!(panel.scroll_bounds().is_some(), width < 479);
        let frame = surface.snapshot();
        assert_eq!(frame.pixels.len(), (pixels * frame.height) as usize);
        for row in frame.pixels.chunks_exact(pixels as usize) {
            assert_eq!(row[row.len() - 1] & 0xffffff, 0x6e6e6e, "width={width}");
        }
        ctx.input.pointer = Some((width as f32 - 23., 24.));
        ctx.input.pressed = true;
        ctx.input.down = true;
        surface.render(&mut ctx, &mut panel, false);
        ctx.input.down = false;
        ctx.input.released = true;
        surface.render(&mut ctx, &mut panel, false);
        assert_eq!(panel.clicked.take(), Some(Action::Next));
    }
}

#[test]
fn slider_tracks_pointer_until_release() {
    let mut panel = Panel {
        width: PanelWidth::clamped(WIDTH as u32),
        height: 48.,
        ..Default::default()
    };
    panel.apply(Update::Session(Some(1)));
    assert!(!panel.slider_hit(117., 24.));
    panel.apply(Update::Volume {
        percent: 70,
        muted: false,
    });
    assert!(!panel.slider_hit(117., 5.));
    assert!(panel.slider_hit(117., 24.));
    assert_eq!(panel.slide(117., true), Some(50));
    assert_eq!(panel.slide(117.2, true), None);
    panel.advance(Instant::now() + Duration::from_secs(3));
    assert!(panel.sliding());
    assert_eq!(panel.next_frame_ms(), None);
    assert_eq!(panel.slide(-1., true), Some(0));
    assert_eq!(panel.slide(270., false), Some(100));
    assert!(!panel.sliding());
    assert!(panel.next_frame_ms().is_some());
    assert!(panel.dismiss_volume());
    assert!(!panel.showing_volume());
}

#[test]
fn volume_temporarily_replaces_song() {
    let mut panel = Panel {
        height: 48.,
        width: PanelWidth::clamped(247),
        ..Default::default()
    };
    panel.apply(Update::Session(Some(1)));
    assert_eq!(panel.width, PanelWidth::clamped(247));
    panel.apply(Update::Track(
        "很长很长的歌曲名称需要滚动显示".into(),
        "歌手".into(),
    ));
    panel.playback.playing = true;
    panel.apply(art(100));
    let mut ctx = Context::new(Theme::dark());
    let mut target = Surface::new(48., 1.25).unwrap();
    target.render(&mut ctx, &mut panel, false);
    let original = target.snapshot().pixels.clone();
    assert!(panel.scroll_bounds().is_some());
    panel.apply(Update::Volume {
        percent: 48,
        muted: false,
    });
    target.render(&mut ctx, &mut panel, false);
    assert!(target.snapshot().pixels != original);
    assert!(panel.scroll_bounds().is_none());
    assert!(panel.next_frame_ms().unwrap() > 100);
    panel.scroll_tick(Instant::now());
    assert_eq!(panel.marquee.pixels, 0);
    panel.advance(Instant::now() + Duration::from_secs(2));
    target.render(&mut ctx, &mut panel, false);
    assert!(panel.scroll_bounds().is_some());
    assert!(target.snapshot().pixels == original);
    panel.apply(Update::Volume {
        percent: 0,
        muted: true,
    });
    panel.apply(Update::Session(None));
    assert!(panel.volume.is_none());
}

#[test]
fn long_title_scrolls_inside_its_row_and_pauses() {
    let mut panel = Panel {
        width: PanelWidth::clamped(WIDTH as u32),
        height: 48.,
        ..Default::default()
    };
    panel.playback.playing = true;
    panel.playback.enabled = [true; 3];
    panel.apply(art(100));
    let mut ctx = Context::new(Theme::dark());
    let mut target = Surface::new(48., 1.25).unwrap();
    let start = Instant::now();
    let mut draw = |panel: &mut Panel, ms| {
        panel.advance(start + Duration::from_millis(ms));
        target.render_at(&mut ctx, panel, false, start + Duration::from_millis(ms));
        target.snapshot().pixels.clone()
    };
    panel.apply(Update::Track(
        "短标题".into(),
        "歌手名称很长也不会滚动".into(),
    ));
    draw(&mut panel, 0);
    assert_eq!(panel.next_frame_ms(), None);
    panel.apply(Update::Track(
        "如果这首歌的名字很长很长 (Live 2026)".into(),
        "歌手名称很长也不会滚动".into(),
    ));
    let first = draw(&mut panel, 100);
    assert_eq!(panel.next_frame_ms(), Some(30));
    panel.scroll_tick(start + Duration::from_millis(130));
    // 普通重绘不应额外移动文字。
    let before = draw(&mut panel, 3090);
    let moving = draw(&mut panel, 3100);
    assert!(before == moving);
    assert!(panel.scroll_bounds().is_some());
    assert_eq!(panel.next_frame_ms(), Some(30));
    assert!(first != moving);
    for (i, (a, b)) in first.iter().zip(&moving).enumerate() {
        if a != b {
            assert!(
                ((panel.text_left() * 1.25).floor() as usize..172).contains(&(i % 300))
                    && i / 300 < 33,
                "unexpected change at {},{}",
                i % 300,
                i / 300
            );
        }
    }
    panel.playback.playing = false;
    draw(&mut panel, 3200);
    assert_eq!(panel.next_frame_ms(), Some(16));
    draw(&mut panel, 3400);
    assert_eq!(panel.next_frame_ms(), None);
    panel.scroll_tick(start + Duration::from_millis(3300));
    assert_eq!(panel.marquee.pixels, 1);
    panel.playback.playing = true;
    draw(&mut panel, 9700);
    assert_eq!(moving, draw(&mut panel, 10000));
    panel.apply(art(150));
    assert!(panel.scroll_bounds().is_none());
    assert_eq!(panel.next_frame_ms(), Some(16));
    draw(&mut panel, 11000);
    assert_eq!(panel.next_frame_ms(), Some(30));
    panel.apply(Update::Track("新曲".into(), String::new()));
    draw(&mut panel, 12000);
    assert_eq!(panel.next_frame_ms(), None);
}

#[test]
fn marquee_returns_to_start_after_title_and_gap() {
    let mut marquee = Marquee {
        pixels: 150,
        ..Default::default()
    };
    marquee.layout(120., 90., 1.25);
    assert_eq!(marquee.pixels, 150);
    marquee.pixels += 30;
    marquee.layout(120., 90., 1.25);
    assert_eq!(marquee.pixels, 0);
    assert_eq!(marquee.interval_ms, Some(30));
}

fn art(value: u8) -> Update {
    let color = Rgba([value, value, value, 255]);
    Update::Art(crate::cover::Cover {
        theme: None,
        foreground: RgbaImage::from_pixel(68, 68, color),
        background: RgbaImage::from_pixel(480, 96, color),
    })
}

#[test]
fn background_waits_for_art_and_crossfades_without_a_dark_frame() {
    let mut panel = Panel {
        width: PanelWidth::clamped(WIDTH as u32),
        height: 48.,
        ..Default::default()
    };
    let mut ctx = Context::new(Theme::dark());
    let mut target = Offscreen::new(WIDTH, 48., 1.25).unwrap().with_threads(1);
    let mut draw = |panel: &mut Panel| {
        ctx.frame(&mut target, panel);
        (target.snapshot().pixels[0] & 255) as u8
    };
    panel.apply(art(80));
    panel.apply(Update::Track("下一首".into(), String::new()));
    assert_eq!(draw(&mut panel), 80);
    panel.apply(art(200));
    let start = panel.fade.as_ref().unwrap().start;
    let mut last = draw(&mut panel);
    assert_eq!(last, 80);
    let begin = Instant::now();
    for i in 1..=18 {
        assert_eq!(panel.advance(start + FADE * i / 18), i < 18);
        let value = draw(&mut panel);
        assert!(
            value >= last && value <= 200,
            "frame {i}: {last} -> {value}"
        );
        if i == 9 {
            assert!((125..=165).contains(&value), "midpoint {value}");
        }
        last = value;
    }
    println!("18 offscreen frames: {:?}", begin.elapsed());
    assert_eq!(last, 200);
    panel.apply(art(200));
    assert!(panel.fade.is_none());
    panel.apply(art(80));
    panel.advance(panel.fade.as_ref().unwrap().start + FADE / 2);
    let mid = draw(&mut panel);
    panel.apply(art(230));
    assert!(draw(&mut panel).abs_diff(mid) <= 2);
    panel.apply(Update::NoArt);
    panel.advance(Instant::now() + FADE);
    assert_eq!(draw(&mut panel), 0x38);
}

#[test]
fn pause_bars_have_equal_pixel_width() {
    let mut panel = Panel {
        width: PanelWidth::clamped(WIDTH as u32),
        height: 48.,
        ..Default::default()
    };
    panel.playback.playing = true;
    panel.playback.enabled = [true; 3];
    for scale in [1., 1.25, 1.5, 1.75, 2.] {
        let mut target = Offscreen::new(WIDTH, 48., scale).unwrap();
        Context::new(Theme::dark()).frame(&mut target, &mut panel);
        let frame = target.snapshot();
        let mid = (frame.height / 2 * frame.width) as usize;
        let row = &frame.pixels[mid + (169. * scale) as usize..mid + (201. * scale) as usize];
        let bars: Vec<_> = row
            .split(|pixel| pixel & 0xffffff != 0xffffff)
            .filter(|run| !run.is_empty())
            .map(<[_]>::len)
            .collect();
        assert_eq!(bars.len(), 2, "scale {scale}");
        assert_eq!(bars[0], bars[1], "scale {scale}");
    }
}

#[test]
fn panel_layout_and_controls() {
    let mut panel = Panel {
        width: PanelWidth::clamped(WIDTH as u32),
        height: 48.,
        ..Default::default()
    };
    panel.apply(Update::Session(Some(1)));
    panel.apply(Update::Track("沙漠蝴蝶".into(), "正在进行石头".into()));
    panel.apply(Update::Art(crate::cover::Cover {
        theme: None,
        foreground: RgbaImage::from_pixel(68, 68, Rgba([227, 210, 181, 255])),
        background: RgbaImage::from_pixel(480, 96, Rgba([119, 107, 95, 255])),
    }));
    panel.playback.enabled = [true; 3];
    let mut ctx = Context::new(Theme::dark());
    let mut target = Offscreen::new(WIDTH, 48., 1.25).unwrap();
    ctx.frame(&mut target, &mut panel);
    let frame = target.snapshot();
    assert_eq!((frame.width, frame.height), (300, 60));
    assert_eq!(frame.pixels[0] & 0xffffff, 0x776b5f);
    assert_eq!(frame.pixels[30 * 300 + 30] & 0xffffff, 0xe3d2b5);
    ctx.input.pointer = Some((185., 24.));
    ctx.frame(&mut target, &mut panel);
    assert_ne!(
        target.snapshot().pixels[30 * 300 + 216] & 0xffffff,
        0x776b5f
    );
    let corner = 15 * 300 + 216;
    assert_ne!(target.snapshot().pixels[corner] & 0xffffff, 0x776b5f);
    panel.capsule = true;
    ctx.frame(&mut target, &mut panel);
    assert_eq!(target.snapshot().pixels[corner] & 0xffffff, 0x776b5f);
    assert_ne!(
        target.snapshot().pixels[30 * 300 + 216] & 0xffffff,
        0x776b5f
    );
    panel.capsule = false;
    for (x, action) in [
        (153., Some(Action::Previous)),
        (185., Some(Action::Toggle)),
        (217., Some(Action::Next)),
        (90., None),
        (185., None),
    ] {
        if action.is_none() {
            panel.playback.enabled = [false; 3];
        }
        ctx.input.pointer = Some((x, 24.));
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut target, &mut panel);
        ctx.input.released = true;
        ctx.input.down = false;
        ctx.frame(&mut target, &mut panel);
        assert_eq!(panel.clicked.take(), action);
    }
    panel.apply(Update::Track("下一首".into(), String::new()));
    assert!(panel.art.is_some());
    panel.apply(Update::Session(None));
    assert!(panel.art.is_none());
    assert!(panel.title.is_empty());
}
#[test]
#[ignore = "Release 离屏滚动耗时对比"]
fn scroll_cost() {
    let mut panel = Panel {
        height: 48.,
        ..Default::default()
    };
    panel.apply(art(110));
    panel.playback.playing = true;
    let mut ctx = Context::new(Theme::dark());
    ctx.set_text_antialias(cpui::TextAntialias::Subpixel(cpui::SubpixelOrder::Rgb));
    let mut target = Surface::new(48., 1.25).unwrap();
    for title in [
        "短歌",
        "如果这首歌的名字很长很长 (Live 2026)",
        &"超长歌曲名称".repeat(16),
    ] {
        panel.apply(Update::Track(title.into(), "歌手".into()));
        target.render(&mut ctx, &mut panel, false);
        let start = Instant::now();
        for _ in 0..2000 {
            panel.scroll_tick(Instant::now());
            target.render(&mut ctx, &mut panel, true);
            std::hint::black_box(target.snapshot());
        }
        println!(
            "{} chars, {:?}/frame",
            title.chars().count(),
            start.elapsed() / 2000
        );
    }
}

#[test]
#[ignore = "Release 离屏拖动耗时对比"]
fn resize_cost() {
    let mut panel = Panel {
        height: 48.,
        ..Default::default()
    };
    panel.apply(art(110));
    panel.apply(Update::Track(
        "如果这首歌的名字很长很长 (Live 2026)".into(),
        "歌手".into(),
    ));
    panel.playback.playing = true;
    let mut ctx = Context::new(Theme::dark());
    for reuse in [false, true] {
        let mut surface = Surface::new(48., 1.25).unwrap();
        let start = Instant::now();
        for i in 0..160 {
            panel.width = PanelWidth::clamped(200 + i);
            if !reuse {
                surface = Surface::new(48., 1.25).unwrap();
            }
            surface.render(&mut ctx, &mut panel, false);
            std::hint::black_box(surface.snapshot());
        }
        println!("reuse={reuse}: {:?}/frame", start.elapsed() / 160);
    }
}
#[test]
#[ignore = "Release 封面处理与渐变耗时"]
fn cover_cost() {
    let mut panel = Panel {
        height: 48.,
        ..Default::default()
    };
    let mut ctx = Context::new(Theme::dark());
    let mut surface = Surface::new(48., 1.25).unwrap();
    panel.apply(art(80));
    let start = Instant::now();
    for i in 0..25 {
        panel.apply(art(100 + i));
        let now = Instant::now();
        for j in 1..=18 {
            panel.advance(now + Duration::from_millis(16 * j));
            surface.render(&mut ctx, &mut panel, false);
            std::hint::black_box(surface.snapshot());
        }
    }
    println!("fade {:?}/frame", start.elapsed() / 450);
    let mut image = std::io::Cursor::new(Vec::new());
    let generated = image::RgbImage::from_fn(800, 800, |x, y| {
        image::Rgb([x as u8, y as u8, (x + y) as u8])
    });
    generated
        .write_to(&mut image, image::ImageFormat::Jpeg)
        .unwrap();
    let start = Instant::now();
    for _ in 0..15 {
        std::hint::black_box(crate::cover::decode(image.get_ref()).unwrap());
    }
    println!("800px jpeg {:?}/cover", start.elapsed() / 15);
}

#[test]
fn tall_panel_keeps_text_inside_bounds() {
    let mut panel = Panel {
        height: 144.,
        width: PanelWidth::clamped(190),
        ..Default::default()
    };
    panel.apply(Update::Track("test".repeat(15), "artist".into()));
    assert!(panel.text_width() > 0.);
    let mut target = Surface::new(panel.height, 1.).unwrap();
    target.render(&mut Context::new(Theme::dark()), &mut panel, false);
}

#[test]
fn smooth_progress_stops_when_pushes_expire() {
    let mut panel = Panel::default();
    let now = Instant::now();
    let mut state = Playback::playing_for_test();
    let mut sample = crate::media::Timeline {
        position_ms: 1000.,
        duration_ms: 10000,
        sampled_at: now,
    };
    panel.apply(Update::Playback(state));
    panel.apply(Update::Progress(sample));
    assert!(panel.advance_progress(now + Duration::from_millis(500)));
    assert_eq!(panel.progress, 0.15);
    assert_eq!(panel.next_frame_ms(), None);
    let next = now + Duration::from_secs(2);
    assert!(panel.advance_progress(next));
    assert!(!panel.needs_progress_tick(now + Duration::from_secs(4)));
    state.extrapolate = true;
    state.rate_milli = 1500;
    panel.apply(Update::Playback(state));
    panel.apply(Update::Track("test".into(), String::new()));
    panel.apply(Update::Progress(sample));
    assert!(panel.advance_progress(next));
    assert_eq!(panel.progress, 0.4);
    sample.position_ms = 500.;
    sample.sampled_at = next;
    panel.apply(Update::Progress(sample));
    assert_eq!(panel.progress, 0.05);
    state.playing = false;
    panel.apply(Update::Playback(state));
    assert!(!panel.advance_progress(next + Duration::from_secs(1)));
    assert_eq!(panel.progress, 0.05);
    panel.apply(Update::Session(Some(2)));
    assert!(!panel.advance_progress(next));
    assert_eq!(panel.progress, 0.);
}

#[test]
fn capsule_rounds_art_and_draws_clockwise_progress_without_changing_preferences() {
    for scale in [1., 1.25, 2., 3.5] {
        let mut panel = Panel {
            height: 48.,
            capsule: true,
            progress_gradient: true,
            ..Default::default()
        };
        panel.apply(Update::Art(crate::cover::Cover {
            theme: None,
            foreground: RgbaImage::from_pixel(68, 68, Rgba([255, 255, 255, 255])),
            background: RgbaImage::from_pixel(480, 96, Rgba([0, 0, 0, 255])),
        }));
        let mut surface = Surface::new(48., scale).unwrap();
        let mut ctx = Context::new(Theme::dark());
        surface.render(&mut ctx, &mut panel, false);
        let corner = |surface: &Surface| {
            let i = (11. * scale) as usize;
            let frame = surface.snapshot();
            frame.pixels[i * frame.width as usize + i] & 255
        };
        // 角落可能经过半透明的未播放底轨。
        assert!(corner(&surface) <= 42, "scale {scale}");
        assert!(!surface.lyrics_style.single && !panel.lyrics_style.single);
        let original = surface.snapshot().pixels.clone();
        panel.progress = 0.25;
        let [left, top, right, bottom] = surface.progress(&panel).unwrap();
        let h = surface.snapshot().height;
        assert!(left < h / 2 && top < h / 4 && right <= h && bottom > h / 2);
        assert!(surface.progress(&panel).is_none());
        panel.progress = 1.;
        let [left, _, right, bottom] = surface.progress(&panel).unwrap();
        assert!(left < h / 4 && right <= h && bottom > h * 3 / 4);
        panel.progress = 0.;
        surface.progress(&panel).unwrap();
        assert_eq!(surface.snapshot().pixels, original);
        panel.capsule = false;
        surface.render(&mut ctx, &mut panel, true);
        assert!(!surface.lyrics_style.single);
        assert!(corner(&surface) > 235);
    }
}

#[test]
fn gradient_fills_height_and_restores_after_capsule_and_seek() {
    let mut panel = Panel {
        height: 48.,
        progress_gradient: true,
        ..Default::default()
    };
    let mut surface = Surface::new(48., 1.25).unwrap();
    let mut ctx = Context::new(Theme::dark());
    surface.render(&mut ctx, &mut panel, false);
    let initial = surface.snapshot().pixels.clone();
    panel.progress = 0.5;
    assert!(surface.gradient_changed(&panel));
    surface.render(&mut ctx, &mut panel, false);
    let half = surface.snapshot().pixels.clone();
    let width = surface.snapshot().width as usize;
    for y in [0, surface.snapshot().height as usize - 1] {
        let edge = y * width + width.div_ceil(2);
        assert_ne!(half[edge - 2], initial[edge - 2]);
        assert_ne!(half[edge - 2], half[edge - width / 4]);
        assert_eq!(half[edge], initial[edge]);
    }
    assert!(!surface.gradient_changed(&panel));
    panel.capsule = true;
    surface.render(&mut ctx, &mut panel, false);
    assert_eq!(surface.snapshot().pixels[width / 3], initial[width / 3]);
    panel.capsule = false;
    surface.render(&mut ctx, &mut panel, false);
    assert_eq!(surface.snapshot().pixels, half);
    panel.progress = 0.;
    surface.render(&mut ctx, &mut panel, false);
    assert_eq!(surface.snapshot().pixels, initial);
}

#[test]
fn disc_rotates_only_the_cover_and_resumes_from_pause() {
    let mut panel = Panel {
        height: 48.,
        capsule: true,
        rotate_cover: true,
        progress: 0.5,
        ..Default::default()
    };
    let mut ctx = Context::new(Theme::dark());
    let mut surface = Surface::new(48., 1.25).unwrap();
    let now = Instant::now();
    panel.apply(Update::Playback(Playback::playing_for_test()));
    assert_eq!(panel.next_frame_ms(), None);
    panel.apply(Update::Art(crate::cover::Cover {
        foreground: RgbaImage::from_fn(128, 128, |x, _| {
            Rgba([if x < 64 { 255 } else { 0 }, 0, 0, 255])
        }),
        background: RgbaImage::from_pixel(480, 96, Rgba([44, 40, 65, 255])),
        theme: None,
    }));
    surface.render_at(&mut ctx, &mut panel, false, now);
    assert_eq!(panel.next_frame_ms(), Some(30));
    assert_eq!(panel.scroll_bounds().unwrap().w, COVER_SIZE);
    let start = surface.snapshot().pixels.clone();
    let w = surface.snapshot().width as usize;
    assert_eq!(start[30 * w + 20] >> 16 & 255, 255);
    surface.render_at(&mut ctx, &mut panel, true, now + Duration::from_secs(5));
    let quarter = surface.snapshot().pixels.clone();
    assert_eq!(quarter[40 * w + 20] >> 16 & 255, 0);
    assert_eq!(quarter[20 * w + 40] >> 16 & 255, 255);
    for (i, (&a, &b)) in start.iter().zip(&quarter).enumerate() {
        if !(8..52).contains(&(i % w)) || !(8..52).contains(&(i / w)) {
            assert_eq!(a, b);
        }
    }
    panel.apply(Update::Playback(Playback::default()));
    surface.render_at(&mut ctx, &mut panel, false, now + Duration::from_secs(6));
    assert_eq!(panel.next_frame_ms(), Some(16));
    surface.render_at(
        &mut ctx,
        &mut panel,
        false,
        now + Duration::from_millis(6250),
    );
    assert_eq!(panel.next_frame_ms(), Some(30));
    surface.render_at(
        &mut ctx,
        &mut panel,
        true,
        now + Duration::from_millis(6600),
    );
    let stopped = surface.snapshot().pixels.clone();
    let cover = |pixels: &[u32]| {
        pixels
            .chunks_exact(w)
            .flat_map(|r| r[..60].iter().copied())
            .collect::<Vec<_>>()
    };
    assert_ne!(cover(&stopped), cover(&quarter));
    assert_eq!(panel.next_frame_ms(), None);
    panel.apply(Update::Playback(Playback::playing_for_test()));
    surface.render_at(&mut ctx, &mut panel, false, now + Duration::from_secs(9));
    assert!(cover(&surface.snapshot().pixels) == cover(&stopped));
    surface.render_at(
        &mut ctx,
        &mut panel,
        false,
        now + Duration::from_millis(23700),
    );
    assert!(cover(&surface.snapshot().pixels) == cover(&start));
    panel.capsule = false;
    surface.render_at(&mut ctx, &mut panel, false, now + Duration::from_secs(25));
    assert_eq!(panel.next_frame_ms(), None);
}

#[test]
fn background_transparency_uses_neutral_colors_and_preserves_foreground() {
    for light in [false, true] {
        let mut panel = Panel {
            height: 48.,
            background: BackgroundStyle::Transparent,
            system_light: light,
            ..Default::default()
        };
        let mut ctx = Context::new(Theme::dark());
        let mut surface = Surface::new(48., 1.).unwrap();
        panel.apply(Update::Art(crate::cover::Cover {
            foreground: RgbaImage::from_pixel(68, 68, Rgba([255, 0, 130, 255])),
            background: RgbaImage::from_pixel(480, 96, Rgba([0, 55, 255, 255])),
            theme: Some(0xff0080),
        }));
        for capsule in [false, true] {
            panel.capsule = capsule;
            for value in 0..=100 {
                panel.background_transparency = value;
                surface.render(&mut ctx, &mut panel, false);
                let frame = surface.snapshot();
                let alpha = ((100 - value) * 255 + 50) / 100;
                for &pixel in &frame.pixels[48..frame.width as usize - 30] {
                    let a = pixel >> 24;
                    assert!(a.abs_diff(alpha) <= 1, "value={value}, pixel={pixel:x}");
                    assert_eq!(pixel & 0xffffff, if light { a * 0x010101 } else { 0 });
                }
                assert_eq!(frame.pixels[24 * frame.width as usize + 24], 0xffff0082);
            }
        }
    }
}

#[test]
fn art_fades_from_last_visible_cover_for_both_shapes() {
    for capsule in [false, true] {
        let mut panel = Panel {
            height: 48.,
            capsule,
            background: BackgroundStyle::Transparent,
            ..Default::default()
        };
        let mut ctx = Context::new(Theme::dark());
        let mut surface = Surface::new(48., 1.25).unwrap();
        panel.apply(Update::Playback(Playback::playing_for_test()));
        panel.apply(art(40));
        surface.render(&mut ctx, &mut panel, false);
        panel.apply(art(220));
        let start = panel.fade.as_ref().unwrap().start;
        for (step, expected) in [(0, 40), (1, 130), (2, 220)] {
            let now = start + FADE * step / 2;
            panel.advance(now);
            surface.render_at(&mut ctx, &mut panel, false, now);
            let f = surface.snapshot();
            let c = f.pixels[(30 * f.width + 30) as usize] & 255;
            assert!(c.abs_diff(expected) <= 2, "{c} {expected}");
        }
    }
}

#[test]
fn playback_morph_settles() {
    let mut m = controls::Motion::default();
    let start = Instant::now();
    let t = |ms| start + Duration::from_millis(ms);
    assert_eq!(m.playback(false, start), 0.);
    assert_eq!(m.playback(true, start), 0.);
    assert!((m.playback(true, t(90)) - 0.5).abs() < 0.01);
    assert_eq!(m.playback(true, t(210)), 1.);
    assert!(!m.active());
}

#[test]
#[ignore = "本地测量复用动画帧推进进度的成本"]
fn animated_progress_cost() {
    for capsule in [false, true] {
        let mut panel = Panel {
            height: 48.,
            capsule,
            ..Default::default()
        };
        panel.apply(Update::Playback(Playback::playing_for_test()));
        let mut ctx = Context::new(Theme::dark());
        let mut surface = Surface::new(48., 2.5).unwrap();
        surface.render(&mut ctx, &mut panel, false);
        let start = Instant::now();
        let mut changes = 0;
        for second in 0..180 {
            let at = start + Duration::from_secs(second);
            panel.apply(Update::Progress(crate::media::Timeline {
                position_ms: second as f64 * 1000.,
                duration_ms: 180000,
                sampled_at: at,
            }));
            for frame in 0..30 {
                panel.advance_progress(at + Duration::from_millis(frame * 33));
                if std::hint::black_box(surface.progress(&panel)).is_some() {
                    changes += 1;
                }
            }
        }
        let elapsed = start.elapsed();
        assert_eq!(panel.next_frame_ms(), None);
        println!("capsule={capsule}, 5400 samples, {changes} changed, {elapsed:?}");
    }
}

#[test]
fn pause_and_hover_share_center_at_fractional_dpi() {
    for scale in [1., 1.25, 1.5, 1.625, 1.75, 2., 2.5] {
        let mut panel = Panel {
            height: 48.,
            capsule: true,
            ..Default::default()
        };
        panel.apply(art(0));
        panel.apply(Update::Playback(Playback::playing_for_test()));
        let mut ctx = Context::new(Theme::dark());
        let mut surface = Surface::new(48., scale).unwrap();
        surface.render(&mut ctx, &mut panel, false);
        let center = panel.buttons_left() + BUTTON * 1.5;
        ctx.input.pointer = Some((center, 24.));
        surface.render(&mut ctx, &mut panel, false);
        let f = surface.snapshot();
        let bounds = |low| {
            let mut x0 = f.width;
            let mut y0 = f.height;
            let mut x1 = 0;
            let mut y1 = 0;
            for y in 0..f.height {
                for x in
                    ((center - 16.) * scale).round() as u32..((center + 16.) * scale).round() as u32
                {
                    if f.pixels[(y * f.width + x) as usize] & 255 > low {
                        x0 = x0.min(x);
                        x1 = x1.max(x);
                        y0 = y0.min(y);
                        y1 = y1.max(y);
                    }
                }
            }
            assert!(x1 > x0 && y1 > y0);
            (x0 + x1, y0 + y1)
        };
        let icon = bounds(150);
        let hover = bounds(12);
        assert!(
            icon.0.abs_diff(hover.0) <= 1 && icon.1.abs_diff(hover.1) <= 1,
            "scale={scale}, {icon:?} {hover:?}"
        );
    }
}

#[test]
fn uneven_samples_are_smoothed_without_masking_seeks() {
    let mut p = Panel::default();
    p.apply(Update::Playback(Playback::playing_for_test()));
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let sample = |ms, position_ms| {
        Update::Progress(crate::media::Timeline {
            position_ms,
            duration_ms: 100000,
            sampled_at: at(ms),
        })
    };
    p.apply(sample(0, 10000.));
    for (t, position) in [(850, 11000.), (2150, 12000.), (2990, 13000.)] {
        p.advance_progress(at(t));
        let before = p.progress;
        p.apply(sample(t, position));
        assert!((p.progress - before).abs() < 1e-8);
        p.advance_progress(at(t + 50));
        assert!((0.00045..0.00055).contains(&(p.progress - before)));
    }
    p.apply(sample(3100, 2500.));
    assert_eq!(p.progress, 0.025);
    p.apply(Update::Playback(Playback::default()));
    assert!(!p.needs_progress_tick(at(3200)));
}

#[test]
fn mute_only_changes_the_cover_and_resets_on_session_change() {
    let mut panel = Panel {
        height: 48.,
        ..Default::default()
    };
    panel.apply(Update::Session(Some(1)));
    panel.apply(art(100));
    let mut ctx = Context::new(Theme::dark());
    let mut surface = Surface::new(48., 1.25).unwrap();
    surface.render(&mut ctx, &mut panel, false);
    let original = surface.snapshot().pixels.clone();
    panel.apply(Update::Muted(true));
    assert!(!panel.showing_volume());
    surface.render(&mut ctx, &mut panel, false);
    let shot = surface.snapshot();
    assert_ne!(shot.pixels, original);
    for (i, (&a, &b)) in shot.pixels.iter().zip(&original).enumerate() {
        if a != b {
            assert!(i % (shot.width as usize) < 52);
        }
    }
    panel.apply(Update::Muted(false));
    surface.render(&mut ctx, &mut panel, false);
    assert!(surface.snapshot().pixels == original);
    panel.apply(Update::Muted(true));
    panel.apply(Update::Session(Some(2)));
    assert!(!panel.muted);
}

#[test]
fn ring_incremental_update_matches_full_redraw_after_seeks() {
    for scale in [1.25, 2.5] {
        let mut panel = Panel {
            height: 48.,
            capsule: true,
            ..Default::default()
        };
        let mut ctx = Context::new(Theme::dark());
        let mut surface = Surface::new(48., scale).unwrap();
        surface.render(&mut ctx, &mut panel, false);
        for progress in [0.001, 0.26, 0.261, 0.62, 0.58, 0.995, 1., 0.4, 0.] {
            panel.progress = progress;
            surface.progress(&panel);
            let partial = surface.snapshot().pixels.clone();
            surface.render(&mut ctx, &mut panel, false);
            assert!(
                partial == surface.snapshot().pixels,
                "scale={scale}, progress={progress}"
            );
        }
    }
}

#[test]
fn capsule_lights_controls_but_preserves_cover_colors() {
    for rotate_cover in [false, true] {
        let mut panel = Panel {
            height: 48.,
            capsule: true,
            rotate_cover,
            ..Default::default()
        };
        panel.playback.enabled.fill(true);
        panel.apply(Update::Art(crate::cover::Cover {
            theme: None,
            foreground: RgbaImage::from_pixel(68, 68, Rgba([112, 112, 112, 255])),
            background: RgbaImage::from_pixel(480, 96, Rgba([112, 112, 112, 255])),
        }));
        let mut surface = Surface::new(48., 2.).unwrap();
        let mut ctx = Context::new(Theme::dark());
        surface.render(&mut ctx, &mut panel, false);
        let frame = surface.snapshot();
        let sample = |x: u32, y: u32| frame.pixels[(y * frame.width + x) as usize] & 255;
        assert_eq!(sample(48, 15), sample(48, 48));
        assert_eq!(sample(48, 48), sample(48, 80));
        for offset in [46, 110, 174] {
            let x = frame.width - offset;
            assert!(sample(x, 27) > sample(x, 68), "offset {offset}");
        }
        let original = frame.pixels.clone();
        surface.render(&mut ctx, &mut panel, true);
        assert_eq!(surface.snapshot().pixels, original);
    }
}
