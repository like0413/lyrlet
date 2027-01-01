use super::*;
use crate::lyrics::Word;
use cpui::Context;

fn fixture() -> Sheet {
    Sheet {
        duration_ms: 100000,
        lines: vec![
            Line {
                start: 100,
                end: 900,
                text: "AB".into(),
                translation: Some("译文".into()),
                words: vec![
                    Word {
                        start: 100,
                        end: 400,
                        end_byte: 1,
                    },
                    Word {
                        start: 600,
                        end: 900,
                        end_byte: 2,
                    },
                ],
            },
            Line {
                start: 1400,
                end: 2300,
                text: "很长的第二行歌词用来测试窄面板滚动".into(),
                translation: None,
                words: vec![],
            },
        ],
    }
}

#[test]
fn lyrics_and_track_share_vertical_alignment() {
    for scale in [1., 1.25, 1.5, 1.75, 2.] {
        for (title, artist) in [
            ("月光穿过树梢", "风吹过海面"),
            ("月光穿过", "风吹过海面"),
            ("月光穿过", ""),
        ] {
            let mut ctx = Context::new(cpui::Theme::dark());
            let mut panel = Panel {
                lyrics_style: LyricsStyle {
                    alignment: LyricsAlignment::Left,
                    ..Default::default()
                },
                height: 48.,
                ..Default::default()
            };
            let mut surface = Surface::new(48., scale).unwrap();
            panel.apply(Update::Track(title.into(), artist.into()));
            panel.apply(Update::Playback(Playback::playing_for_test()));
            let now = Instant::now();
            let text_start = (panel.text_left() * scale).round() as usize;
            let bounds = |frame: &Snapshot| {
                let active: Vec<_> = frame
                    .pixels
                    .chunks_exact(frame.width as usize)
                    .enumerate()
                    .filter(|(_, r)| {
                        r[text_start..(130. * scale) as usize]
                            .iter()
                            .any(|c| c & 255 > 100)
                    })
                    .map(|(i, _)| i)
                    .collect();
                let mut edges = vec![active[0], *active.last().unwrap()];
                if !artist.is_empty() {
                    let gap = active.windows(2).max_by_key(|v| v[1] - v[0]).unwrap();
                    assert!(gap[1] > gap[0] + 1);
                    edges.extend_from_slice(gap);
                }
                edges
            };
            surface.render_at(&mut ctx, &mut panel, false, now);
            let track = bounds(surface.snapshot());
            let mut sheet = fixture();
            sheet.lines.truncate(1);
            sheet.lines[0].text = title.into();
            sheet.lines[0].words.clear();
            sheet.lines[0].translation = (!artist.is_empty()).then(|| artist.into());
            panel.apply(Update::Lyrics(Some(sheet)));
            panel.apply(Update::Progress(Timeline {
                position_ms: 0.,
                duration_ms: 100000,
                sampled_at: now,
            }));
            surface.render_at(&mut ctx, &mut panel, false, now);
            surface.render_at(
                &mut ctx,
                &mut panel,
                false,
                now + Duration::from_millis(350),
            );
            let lyrics = bounds(surface.snapshot());
            // 抗锯齿和配色可能使边缘像素的亮度跨过检测阈值。
            assert!(
                track.iter().zip(&lyrics).all(|(a, b)| a.abs_diff(*b) <= 1),
                "{scale} {title} {artist} {track:?} {lyrics:?}"
            );
        }
    }
}

#[test]
fn promotion_keeps_preview_on_first_frame_and_finishes_at_title_size() {
    for scale in [1., 1.25, 1.5, 2.] {
        let mut ctx = Context::new(cpui::Theme::dark());
        let mut panel = Panel {
            height: 48.,
            ..Default::default()
        };
        let mut surface = Surface::new(48., scale).unwrap();
        let mut sheet = fixture();
        sheet.lines[0].translation = None;
        panel.apply(Update::Playback(Playback::playing_for_test()));
        panel.apply(Update::Lyrics(Some(sheet)));
        let now = Instant::now();
        panel.apply(Update::Progress(Timeline {
            position_ms: 0.,
            duration_ms: 100000,
            sampled_at: now,
        }));
        let mut frame = |ms| {
            surface.render_at(&mut ctx, &mut panel, false, now + Duration::from_millis(ms));
            surface.snapshot().pixels.clone()
        };
        frame(0);
        let before = frame(1069);
        assert!(before == frame(1070), "preview changed at scale {scale}");
        let middle = frame(1220);
        let after = frame(1370);
        assert!(before != middle && middle != after);
        assert!(after == frame(1390), "title moved after settling");
    }
}

#[test]
fn second_line_matches_unplayed_title_white_before_and_during_promotion() {
    for scale in [1., 1.25, 1.5, 2.] {
        let mut ctx = Context::new(cpui::Theme::dark());
        let mut panel = Panel {
            height: 48.,
            width: PanelWidth::clamped(300),
            ..Default::default()
        };
        let mut surface = Surface::new(48., scale).unwrap();
        let mut sheet = fixture();
        sheet.lines[0].translation = None;
        panel.apply(Update::Playback(Playback::playing_for_test()));
        panel.apply(Update::Lyrics(Some(sheet)));
        let start = Instant::now();
        panel.apply(Update::Progress(Timeline {
            position_ms: 0.,
            duration_ms: 100000,
            sampled_at: start,
        }));
        let pure_white = |pixels: &[u32]| pixels.iter().any(|p| p & 0xffffff == 0xffffff);
        let mut frame = |ms| {
            surface.render_at(
                &mut ctx,
                &mut panel,
                false,
                start + Duration::from_millis(ms),
            );
            surface.snapshot().pixels.clone()
        };
        frame(0);
        frame(300);
        // 950ms 时第一行已全部变为主题高亮色，纯白只来自第二行预览。
        for ms in [950, 1069, 1070, 1220] {
            assert!(
                pure_white(&frame(ms)),
                "second line should use unplayed title color at scale {scale}, {ms}ms"
            );
        }
    }
}

#[test]
fn fractional_shift_preserves_coverage_and_settles_on_exact_pixels() {
    let mut surface = Surface::new(48., 1.).unwrap();
    let output = &mut surface.output;
    output.width = 12;
    output.height = 48;
    let row = Row {
        pixels: vec![255; 12],
        width: 12,
        ends: vec![],
        baseline_offset: 0.,
    };
    for (offset, expected) in [
        (0., [255, 0]),
        (0.25, [191, 63]),
        (0.5, [127, 127]),
        (1., [0, 255]),
    ] {
        output.pixels.clear();
        output.pixels.resize(48 * 12, 0xff000000);
        Canvas {
            alignment: LyricsAlignment::Left,
            output,
            x: 0,
            width: 12,
            top: 0,
            bottom: 48,
            scale: 1.,
            columns: 0..12,
            colors: Vec::new(),
            alphas: Vec::new(),
            ink: 0xffffff,
        }
        .draw(&row, (TEXT_HEIGHT * 0.5, offset), 0, 0., 0xffffffff, 1.);
        assert_eq!(
            [output.pixels[24 * 12] & 255, output.pixels[25 * 12] & 255],
            expected
        );
    }
}

#[test]
fn horizontal_scroll_moves_both_scanlines_together_and_stops_at_last_pixel() {
    let mut surface = Surface::new(48., 1.).unwrap();
    let output = &mut surface.output;
    output.width = 16;
    output.height = 48;
    let mut row = Row {
        pixels: vec![0; 17 * 2],
        width: 17,
        ends: vec![],
        baseline_offset: 0.,
    };
    for line in row.pixels.chunks_exact_mut(row.width) {
        line[8] = 255;
    }
    for phase in 0..=SUBPIXELS {
        output.pixels.clear();
        output.pixels.resize(48 * 16, 0xff000000);
        Canvas {
            alignment: LyricsAlignment::Left,
            output,
            x: 0,
            width: 16,
            top: 0,
            bottom: 48,
            scale: 1.,
            columns: 0..16,
            colors: Vec::new(),
            alphas: Vec::new(),
            ink: 0xffffff,
        }
        .draw(&row, (TEXT_HEIGHT * 0.5, 0.), phase, 0., 0xffffffff, 1.);
        for y in [24, 25] {
            let pixels = &output.pixels[y * 16..];
            assert_eq!(pixels[7] & 255, 255 * phase / SUBPIXELS);
            assert_eq!(pixels[8] & 255, 255 * (SUBPIXELS - phase) / SUBPIXELS);
        }
    }
}

#[test]
fn syllable_progress_respects_silence_and_line_timing() {
    let sheet = fixture();
    let row = Row {
        pixels: vec![],
        width: 30,
        ends: vec![10., 30.],
        baseline_offset: 0.,
    };
    let line = &sheet.lines[0];
    assert_eq!(row.highlight(line, 90), (0., false));
    assert_eq!(row.highlight(line, 250), (5., true));
    assert_eq!(row.highlight(line, 500), (10., false));
    assert_eq!(row.highlight(line, 750), (20., true));
    assert_eq!(row.highlight(&sheet.lines[1], 1270), (0., false));
    assert_eq!(row.highlight(&sheet.lines[1], 1400), (f32::MAX, false));
}

#[test]
fn consecutive_tracks_recover_with_late_timeline_or_lyrics() {
    let mut ctx = Context::new(cpui::Theme::dark());
    let mut panel = Panel {
        height: 48.,
        ..Default::default()
    };
    let mut surface = Surface::new(48., 1.25).unwrap();
    // 连续播放时不会为每次切歌重新发送播放状态。
    panel.apply(Update::Playback(Playback::playing_for_test()));
    let mut now = Instant::now();
    let mut previous = None;
    for (i, duration_ms) in [229189, 222565, 387932, 214253, 276227]
        .into_iter()
        .enumerate()
    {
        panel.apply(Update::Track(i.to_string(), "Artist".into()));
        if let Some(old) = previous {
            panel.apply(Update::Progress(old));
        }
        let sample = Timeline {
            position_ms: 0.,
            duration_ms,
            sampled_at: now,
        };
        let mut sheet = fixture();
        sheet.duration_ms = duration_ms;
        if i % 2 == 0 {
            panel.apply(Update::Lyrics(Some(sheet)));
            surface.render_at(&mut ctx, &mut panel, false, now);
            assert!(!panel.show_lyrics);
            panel.apply(Update::Progress(sample));
            assert!(panel.lyrics_dirty);
            panel.lyrics_dirty = false;
        } else {
            panel.apply(Update::Progress(sample));
            surface.render_at(&mut ctx, &mut panel, false, now);
            assert!(!panel.show_lyrics);
            panel.apply(Update::Lyrics(Some(sheet)));
        }
        surface.render_at(&mut ctx, &mut panel, false, now);
        assert!(panel.show_lyrics, "track {i}");
        previous = Some(sample);
        now += Duration::from_millis(500);
    }
}

#[test]
fn lyrics_switch_and_recover_without_stale_frames() {
    for scale in [1., 1.25, 2.] {
        let mut ctx = Context::new(cpui::Theme::dark());
        let mut panel = Panel {
            height: 48.,
            width: PanelWidth::clamped(190),
            ..Default::default()
        };
        let mut surface = Surface::new(48., scale).unwrap();
        let now = Instant::now();
        let time = |ms| now + Duration::from_millis(ms);
        panel.apply(Update::Track("Test".into(), "Artist".into()));
        panel.apply(Update::Playback(Playback::playing_for_test()));
        panel.apply(Update::Lyrics(Some(fixture())));
        surface.render_at(&mut ctx, &mut panel, false, now);
        assert!(!panel.show_lyrics);
        panel.apply(Update::Progress(Timeline {
            position_ms: 0.,
            duration_ms: 100000,
            sampled_at: now,
        }));
        surface.render_at(&mut ctx, &mut panel, false, now);
        assert!(panel.transitioning);
        surface.render_at(&mut ctx, &mut panel, false, time(300));
        assert!(panel.show_lyrics);
        assert_eq!(panel.next_frame_ms(), Some(33));
        let a = surface.snapshot().pixels.clone();
        surface.render_at(&mut ctx, &mut panel, true, time(500));
        assert_eq!(panel.next_frame_ms(), Some(100));
        assert_ne!(a, surface.snapshot().pixels);
        surface.render_at(&mut ctx, &mut panel, true, time(1100));
        assert_eq!(panel.next_frame_ms(), Some(SHIFT_FRAME_MS));
        surface.render_at(&mut ctx, &mut panel, true, time(1750));
        assert_eq!(panel.next_frame_ms(), Some(SCROLL_FRAME_MS));
        ctx.input.pointer = Some((24., 24.));
        surface.render_at(&mut ctx, &mut panel, false, time(1755));
        assert!(panel.show_lyrics && !panel.transitioning);
        panel.moving = true;
        ctx.input.pointer = None;
        surface.render_at(&mut ctx, &mut panel, false, time(1756));
        assert!(panel.show_lyrics && !panel.transitioning);
        panel.capsule = true;
        ctx.input.pointer = Some((60., 2.));
        surface.render_at(&mut ctx, &mut panel, false, time(1758));
        assert!(panel.show_lyrics && !panel.transitioning);
        panel.moving = false;
        ctx.input.pointer = Some((24., 24.));
        surface.render_at(&mut ctx, &mut panel, false, time(1759));
        assert!(panel.show_lyrics && !panel.transitioning);
        ctx.input.pointer = Some((60., 2.));
        surface.render_at(&mut ctx, &mut panel, false, time(1760));
        assert!(!panel.show_lyrics);
        ctx.input.pointer = Some((24., 24.));
        surface.render_at(&mut ctx, &mut panel, false, time(1765));
        assert!(panel.show_lyrics);
        panel.apply(Update::Volume {
            percent: 25,
            muted: false,
        });
        surface.render_at(&mut ctx, &mut panel, false, time(1770));
        assert!(!panel.transitioning);
        panel.dismiss_volume();
        ctx.input.pointer = None;
        surface.render_at(&mut ctx, &mut panel, false, time(1780));
        assert!(panel.show_lyrics && !panel.transitioning);
        panel.apply(Update::Playback(Playback::default()));
        surface.render_at(&mut ctx, &mut panel, false, time(1790));
        assert!(!panel.show_lyrics);
        panel.apply(Update::Track("Other".into(), "Artist".into()));
        surface.render_at(&mut ctx, &mut panel, false, time(1800));
        assert!(!panel.has_lyrics() && !panel.transitioning);
    }
}

#[test]
fn rejects_invalid_lines_and_degrades_bad_syllables() {
    let mut sheet = fixture();
    sheet.lines.clear();
    assert!(sheet.validated().is_none());
    for invalid in [1, usize::MAX] {
        let mut sheet = fixture();
        sheet.lines[0].text = "甲乙".into();
        sheet.lines[0].words[0].end_byte = invalid;
        sheet.lines[1].end = 0;
        let valid = sheet.validated().unwrap();
        assert_eq!(valid.lines.len(), 1);
        assert!(valid.lines[0].words.is_empty());
    }
}

#[test]
fn partial_updates_match_full_redraw_and_cover_every_changed_pixel() {
    for (scale, lyrics_alignment) in [1., 1.25, 1.5, 1.95, 2.]
        .into_iter()
        .flat_map(|scale| [LyricsAlignment::Left, LyricsAlignment::Center].map(|a| (scale, a)))
    {
        let mut ctx = Context::new(cpui::Theme::dark());
        let mut panel = Panel {
            lyrics_style: LyricsStyle {
                alignment: lyrics_alignment,
                ..Default::default()
            },
            height: 48.,
            width: PanelWidth::clamped(190),
            ..Default::default()
        };
        let mut surface = Surface::new(48., scale).unwrap();
        let start = Instant::now();
        panel.apply(Update::Playback(Playback::playing_for_test()));
        panel.apply(Update::Lyrics(Some(fixture())));
        panel.apply(Update::Progress(Timeline {
            position_ms: 0.,
            duration_ms: 100000,
            sampled_at: start,
        }));
        surface.render_at(&mut ctx, &mut panel, false, start);
        for ms in [
            100, 130, 199, 280, 400, 520, 700, 875, 1010, 1071, 1161, 1237, 1380, 1410, 1760, 1810,
        ] {
            let time = start + Duration::from_millis(ms);
            let previous = surface.snapshot().pixels.clone();
            let rect = surface.render_at(&mut ctx, &mut panel, true, time).unwrap();
            let frame = surface.snapshot();
            let width = frame.width as usize;
            for (i, (&old, &new)) in previous.iter().zip(&frame.pixels).enumerate() {
                if old != new {
                    let x = (i % width) as f32;
                    let y = (i / width) as f32;
                    assert!(x >= (rect.x * scale).floor() && x < (rect.right() * scale).ceil());
                    assert!(
                        y >= (rect.y * scale).floor() && y < ((rect.y + rect.h) * scale).ceil()
                    );
                }
            }
            if ms == 520 {
                assert_eq!(rect.w, 0.);
            }
            let partial = frame.pixels.clone();
            surface.render_at(&mut ctx, &mut panel, false, time);
            assert!(
                partial == surface.snapshot().pixels,
                "scale={scale} ms={ms}"
            );
        }
    }
}

#[test]
fn adaptive_backgrounds_match_full_redraw_and_keep_premultiplied_alpha() {
    for (background_transparency, system_light) in
        [(100, false), (100, true), (50, false), (50, true)]
    {
        for scale in [1., 1.25, 2.] {
            let light = system_light;
            let mut ctx = Context::new(if light {
                cpui::Theme::light()
            } else {
                cpui::Theme::dark()
            });
            let mut panel = Panel {
                height: 48.,
                width: PanelWidth::clamped(190),
                background: BackgroundStyle::Transparent,
                background_transparency,
                system_light,
                ..Default::default()
            };
            let mut surface = Surface::new(48., scale).unwrap();
            let start = Instant::now();
            panel.apply(Update::Playback(Playback::playing_for_test()));
            panel.apply(Update::Lyrics(Some(fixture())));
            panel.apply(Update::Progress(Timeline {
                position_ms: 0.,
                duration_ms: 100000,
                sampled_at: start,
            }));
            surface.render_at(&mut ctx, &mut panel, false, start);
            for ms in [
                100, 130, 280, 520, 700, 950, 1071, 1161, 1237, 1380, 1410, 1810,
            ] {
                let time = start + Duration::from_millis(ms);
                surface.render_at(&mut ctx, &mut panel, true, time);
                let partial = surface.snapshot().pixels.clone();
                for &pixel in &partial {
                    let alpha = pixel >> 24;
                    assert!(
                        (pixel >> 16) & 255 <= alpha
                            && (pixel >> 8) & 255 <= alpha
                            && pixel & 255 <= alpha,
                        "not premultiplied: {pixel:#010x}, transparency={background_transparency}, light={system_light}, scale={scale}, ms={ms}"
                    );
                }
                surface.render_at(&mut ctx, &mut panel, false, time);
                assert!(
                    partial == surface.snapshot().pixels,
                    "transparency={background_transparency} light={system_light} scale={scale} ms={ms}"
                );
            }
        }
    }
}

#[test]
fn hover_transition_matches_full_redraw_in_both_directions() {
    let mut ctx = Context::new(cpui::Theme::dark());
    let mut panel = Panel {
        height: 48.,
        ..Default::default()
    };
    let mut surface = Surface::new(48., 1.25).unwrap();
    let start = Instant::now();
    panel.apply(Update::Playback(Playback::playing_for_test()));
    panel.apply(Update::Lyrics(Some(fixture())));
    panel.apply(Update::Progress(Timeline {
        position_ms: 0.,
        duration_ms: 100000,
        sampled_at: start,
    }));
    surface.render_at(&mut ctx, &mut panel, false, start);
    for (ms, point) in [(100, Some((60., 2.))), (500, None)] {
        ctx.input.pointer = point;
        surface.render_at(
            &mut ctx,
            &mut panel,
            false,
            start + Duration::from_millis(ms),
        );
        for offset in [16, 98, 182, 270, 300] {
            let time = start + Duration::from_millis(ms + offset);
            surface.render_at(&mut ctx, &mut panel, true, time);
            let partial = surface.snapshot().pixels.clone();
            surface.render_at(&mut ctx, &mut panel, false, time);
            assert!(
                partial == surface.snapshot().pixels,
                "hover={point:?} offset={offset}"
            );
        }
    }
}

#[test]
#[ignore = "仅用模拟歌词测量连续换行的离屏合成耗时"]
fn shift_frame_cost() {
    let mut ctx = Context::new(cpui::Theme::dark());
    let mut panel = Panel {
        height: 48.,
        width: PanelWidth::clamped(300),
        ..Default::default()
    };
    let mut surface = Surface::new(48., 1.25).unwrap();
    let sheet = Sheet {
        duration_ms: 200000,
        lines: (0..200)
            .map(|i| Line {
                start: i * 1000,
                end: i * 1000 + 900,
                text: format!("第{i}行模拟歌词用于测试文字换行动画"),
                translation: None,
                words: vec![],
            })
            .collect(),
    };
    panel.apply(Update::Playback(Playback::playing_for_test()));
    panel.apply(Update::Lyrics(Some(sheet)));
    let now = Instant::now();
    let mut costs = Vec::new();
    for i in 0..190 {
        let start = now + Duration::from_millis(i * 1000);
        panel.apply(Update::Progress(Timeline {
            position_ms: (i * 1000) as f64,
            duration_ms: 200000,
            sampled_at: start,
        }));
        surface.render_at(&mut ctx, &mut panel, false, start);
        for ms in (670..970).step_by(10) {
            let t = Instant::now();
            surface.render_at(
                &mut ctx,
                &mut panel,
                true,
                start + Duration::from_millis(ms),
            );
            std::hint::black_box(surface.snapshot());
            if i >= 10 {
                costs.push(t.elapsed());
            }
        }
        assert!(
            panel
                .lyrics
                .as_ref()
                .unwrap()
                .rows
                .as_ref()
                .unwrap()
                .previous
                .is_some()
        );
    }
    costs.sort_unstable();
    println!(
        "median={:?} p95={:?} mean={:?}",
        costs[costs.len() / 2],
        costs[costs.len() * 95 / 100],
        costs.iter().sum::<Duration>() / costs.len() as u32
    );
}

#[test]
#[ignore = "离屏基准，仅使用合成数据"]
fn lyric_frame_cost() {
    let mut ctx = Context::new(cpui::Theme::dark());
    let mut panel = Panel {
        height: 48.,
        ..Default::default()
    };
    let mut surface = Surface::new(48., 1.25).unwrap();
    let mut sheet = fixture();
    let line = &mut sheet.lines[0];
    line.text = "多行文字渲染性能测试".into();
    line.words = vec![Word {
        start: 100,
        end: 900,
        end_byte: line.text.len(),
    }];
    panel.apply(Update::Playback(Playback::playing_for_test()));
    panel.apply(Update::Lyrics(Some(sheet)));
    let now = Instant::now();
    panel.apply(Update::Progress(Timeline {
        position_ms: 0.,
        duration_ms: 100000,
        sampled_at: now,
    }));
    surface.render_at(&mut ctx, &mut panel, false, now);
    for _ in 0..3 {
        let start = Instant::now();
        for i in 0..2000 {
            surface.render_at(
                &mut ctx,
                &mut panel,
                true,
                now + Duration::from_millis(100 + (i % 24) * 33),
            );
            std::hint::black_box(surface.snapshot());
        }
        let highlight = start.elapsed() / 2000;
        let start = Instant::now();
        for i in 0..10 {
            ctx.input.pointer = (i % 2 == 0).then_some((60., 2.));
            for frame in 0..19 {
                let partial = frame != 0 && panel.scroll_bounds().is_some();
                surface.render_at(
                    &mut ctx,
                    &mut panel,
                    partial,
                    now + Duration::from_millis(frame * 16),
                );
                std::hint::black_box(surface.snapshot());
            }
        }
        println!(
            "highlight={highlight:?} transition={:?}",
            start.elapsed() / 190
        );
    }
}

#[test]
#[ignore = "长歌词横向滚动，仅测量离屏绘制"]
fn lyric_scroll_cost() {
    for scale in [1.25, 2.] {
        let mut ctx = Context::new(cpui::Theme::dark());
        let mut panel = Panel {
            height: 48.,
            width: PanelWidth::clamped(240),
            ..Default::default()
        };
        let mut surface = Surface::new(48., scale).unwrap();
        let mut sheet = fixture();
        let line = &mut sheet.lines[0];
        line.text = "这是一行需要连续横向滚动的模拟歌词用于测试平滑度".into();
        line.translation = Some("这一行在滚动期间保持静止".into());
        line.words = vec![Word {
            start: 100,
            end: 900,
            end_byte: line.text.len(),
        }];
        panel.apply(Update::Playback(Playback::playing_for_test()));
        panel.apply(Update::Lyrics(Some(sheet)));
        let now = Instant::now();
        panel.apply(Update::Progress(Timeline {
            position_ms: 0.,
            duration_ms: 100000,
            sampled_at: now,
        }));
        surface.render_at(&mut ctx, &mut panel, false, now);
        surface.render_at(
            &mut ctx,
            &mut panel,
            false,
            now + Duration::from_millis(325),
        );
        let interval = panel.next_frame_ms().unwrap();
        for _ in 0..3 {
            let start = Instant::now();
            for i in 0..3000 {
                let time = now + Duration::from_millis(330 + (i * u64::from(interval)) % 470);
                std::hint::black_box(surface.render_at(&mut ctx, &mut panel, true, time));
            }
            println!(
                "scale={scale} interval={interval}ms cost={:?}",
                start.elapsed() / 3000
            );
        }
    }
}

#[test]
fn long_line_has_visible_tail_beyond_canvas() {
    let mut renderer = Renderer::offscreen(2048., 20., 1., Color::hex(0))
        .unwrap()
        .with_threads(1);
    let row = Row::new(
        &mut renderer,
        &"W".repeat(330),
        None,
        1.,
        LyricsStyle::default(),
    )
    .unwrap();
    assert!(row.width > 2048);
    assert!(
        row.pixels
            .chunks_exact(row.width)
            .any(|r| r[row.width - 10..].iter().any(|&v| v != 0))
    );
}

#[test]
fn sparse_progress_keeps_lyrics_between_polls() {
    for scale in [1.25, 1.95] {
        let mut ctx = Context::new(cpui::Theme::dark());
        let mut panel = Panel {
            height: 48.,
            ..Default::default()
        };
        let mut surface = Surface::new(48., scale).unwrap();
        let mut playback = Playback::playing_for_test();
        playback.extrapolate = true;
        panel.apply(Update::Playback(playback));
        let start = Instant::now();
        for n in 0..4 {
            let elapsed = Duration::from_millis(n * 3100);
            panel.apply(Update::Progress(Timeline {
                sampled_at: start + elapsed,
                position_ms: elapsed.as_millis() as f64,
                duration_ms: 100000,
            }));
            if n == 0 {
                panel.apply(Update::Lyrics(Some(fixture())));
            }
            for delay in [0, 2001, 2500, 3099] {
                surface.render_at(
                    &mut ctx,
                    &mut panel,
                    false,
                    start + elapsed + Duration::from_millis(delay),
                );
                assert!(panel.show_lyrics, "scale={scale} poll={n} delay={delay}");
            }
        }
        surface.render_at(&mut ctx, &mut panel, false, start + Duration::from_secs(16));
        assert!(!panel.show_lyrics);
    }
}

#[test]
fn switching_alignment_centers_each_line_and_restores_left_frame() {
    let mut ctx = Context::new(cpui::Theme::dark());
    let mut panel = Panel {
        lyrics_style: LyricsStyle {
            alignment: LyricsAlignment::Left,
            ..Default::default()
        },
        height: 48.,
        ..Default::default()
    };
    let mut surface = Surface::new(48., 1.25).unwrap();
    let mut sheet = fixture();
    sheet.lines[0].translation = Some("较长的翻译文字".into());
    let start = Instant::now();
    panel.apply(Update::Playback(Playback::playing_for_test()));
    panel.apply(Update::Lyrics(Some(sheet)));
    panel.apply(Update::Progress(Timeline {
        sampled_at: start,
        position_ms: 0.,
        duration_ms: 100000,
    }));
    let now = start + Duration::from_millis(350);
    surface.render_at(&mut ctx, &mut panel, false, start);
    surface.render_at(&mut ctx, &mut panel, false, now);
    let left = surface.snapshot().pixels.clone();
    panel.lyrics_style.alignment = LyricsAlignment::Center;
    surface.render_at(&mut ctx, &mut panel, true, now);
    let frame = surface.snapshot();
    let width = frame.width as usize;
    let x = (panel.text_left() * surface.scale).round() as usize;
    let end = width - (RIGHT_PAD * surface.scale).round() as usize;
    for rows in [6..29, 32..54] {
        let visible = |i: usize| {
            rows.clone()
                .any(|y| frame.pixels[y * width + i] & 255 > 100)
        };
        let first = (x..end).find(|&i| visible(i)).unwrap();
        let last = (x..end).rfind(|&i| visible(i)).unwrap();
        assert!((first - x).abs_diff(end - 1 - last) <= 4);
    }
    panel.lyrics_style.alignment = LyricsAlignment::Left;
    surface.render_at(&mut ctx, &mut panel, true, now);
    assert!(left == surface.snapshot().pixels);
}

#[test]
fn style_changes_rebuild_rows() {
    let mut ctx = Context::new(cpui::Theme::dark());
    let mut panel = Panel {
        height: 48.,
        ..Default::default()
    };
    let mut surface = Surface::new(48., 1.25).unwrap();
    let start = Instant::now();
    panel.apply(Update::Playback(Playback::playing_for_test()));
    panel.apply(Update::Lyrics(Some(fixture())));
    panel.apply(Update::Progress(Timeline {
        position_ms: 0.,
        duration_ms: 100000,
        sampled_at: start,
    }));
    let time = |ms| start + Duration::from_millis(ms);
    surface.render_at(&mut ctx, &mut panel, false, start);
    surface.render_at(&mut ctx, &mut panel, false, time(400));
    let rows = |panel: &Panel| {
        let r = panel.lyrics.as_ref().unwrap().rows.as_ref().unwrap();
        (r.second.is_some(), r.primary.width)
    };
    let (second, width) = rows(&panel);
    assert!(second);
    panel.capsule = true;
    surface.render_at(&mut ctx, &mut panel, true, time(450));
    assert!(rows(&panel).0);
    panel.lyrics_style.single = true;
    panel.lyrics_style.size = 10;
    surface.render_at(&mut ctx, &mut panel, true, time(500));
    assert!(!rows(&panel).0 && rows(&panel).1 < width);
    panel.lyrics_style.size = 20;
    surface.render_at(&mut ctx, &mut panel, true, time(600));
    assert!(rows(&panel).1 > width);
    panel.lyrics_style.single = false;
    surface.render_at(&mut ctx, &mut panel, true, time(700));
    assert!(rows(&panel).0);
    panel.capsule = false;
    surface.render_at(&mut ctx, &mut panel, true, time(750));
    assert!(rows(&panel).0);
}
