use super::*;

#[test]
fn slides_clip_without_copying_padding() {
    for (x, y, expected) in [
        (-1, 0, [2, 3, 0, 4, 6, 7, 0, 8]),
        (1, 0, [0, 1, 2, 4, 0, 5, 6, 8]),
        (0, -1, [5, 6, 7, 8, 0, 0, 0, 0]),
        (0, 1, [0, 0, 0, 0, 1, 2, 3, 4]),
    ] {
        let mut pixels = [1, 2, 3, 4, 5, 6, 7, 8];
        slide_pixels(&mut pixels, 4, 3, 2, POINT { x, y });
        assert_eq!(pixels, expected);
    }
}

#[test]
fn corners_are_premultiplied_and_clipped() {
    let clip = Clip {
        left: 0,
        right: 300,
        highlight: false,
        capsule: false,
        square_left: true,
    };
    let white = 0xffffffff;
    for radius in [5., 6., 7.5, 9., 12.] {
        assert_eq!(shade(white, 0, 0, clip, radius), white);
        assert_eq!(shade(white, 299, 0, clip, radius), 0);
        let clipped = Clip {
            left: 12,
            right: 240,
            highlight: false,
            capsule: false,
            square_left: false,
        };
        assert_eq!(shade(white, 11, 20, clipped, radius), 0);
        assert_eq!(shade(white, 240, 20, clipped, radius), 0);
        assert_eq!(shade(white, 12, 0, clipped, radius), 0);
        assert!((0..14).any(|x| {
            let pixel = shade(white, 12 + x, 0, clipped, radius);
            assert_eq!(pixel, shade(white, 239 - x, 0, clipped, radius));
            assert_eq!(pixel, (pixel >> 24) * 0x01010101);
            pixel != white && pixel != 0
        }));
    }
}

#[test]
fn transparent_corners_scale_premultiplied_channels_and_alpha() {
    let clip = Clip {
        left: 12,
        right: 300,
        highlight: false,
        capsule: false,
        square_left: false,
    };
    let semi = 0x80808080;
    assert_eq!(shade_alpha(semi, 150, 30, clip, 9.), semi);
    assert_eq!(shade_alpha(semi, 11, 30, clip, 9.), 0);
    assert_eq!(shade_alpha(0, 150, 0, clip, 9.), 0);
    let corner = shade_alpha(semi, 17, 0, clip, 9.);
    assert_ne!(corner, 0);
    assert_ne!(corner, semi);
    let alpha = corner >> 24;
    assert!(alpha < semi >> 24);
    for shift in [0, 8, 16] {
        let channel = (corner >> shift) & 255;
        assert!(channel <= alpha);
        assert!(channel.abs_diff(alpha) <= 1);
    }
    assert_eq!(shade_alpha(0x01000000, 150, 30, clip, 9.), 0x01000000);
}

// 验证最终提交给 Windows 的预乘像素，而非未裁切的 CPUI 底图。
impl Layer {
    pub(crate) fn verify_capsule(&self, width: usize) {
        self.verify_centered_capsule(width, width);
    }
    pub(crate) fn verify_centered_capsule(&self, full: usize, width: usize) {
        assert!(full <= self.stride);
        let left = (full - width) / 2;
        // SAFETY: 测试在窗口线程读取，位图在 Layer 销毁前有效。
        let pixels = unsafe { std::slice::from_raw_parts(self.bits, self.stride * self.height) };
        let pixel = |x: usize, y: usize| pixels[y * self.stride + x];
        for x in (0..left).chain(left + width..full) {
            assert_eq!(pixel(x, self.height / 2), 0);
        }
        for x in [left, left + width - 1] {
            assert_eq!(pixel(x, self.height / 5), 0);
            assert!(pixel(x, self.height / 2) >> 24 > 200);
        }
    }
}

#[test]
fn rim_is_subtle_and_preserves_transparency() {
    assert_eq!(highlight(0, 48), 0);
    assert_eq!(highlight(0x80000000, 48), 0x80181818);
    assert_eq!(highlight(0xffffffff, 48), 0xffffffff);
    assert_eq!(glow(0., 22.), 0);
    assert_eq!(glow(1., 22.), 0);
    assert!(glow(0.42, 22.) > glow(0.65, 22.));
    assert_eq!(glow(0.42, 0.), 0);
}

#[test]
fn edge_transition_blends_the_tab_without_touching_padding() {
    let size = SIZE { cx: 4, cy: 2 };
    let tab = RECT {
        left: 1,
        top: 0,
        right: 3,
        bottom: 1,
    };
    for visible in [0., 0.4, 1.] {
        let mut pixels = [0xff000000; 10];
        let slide = EdgeTransition {
            offset: POINT::default(),
            tab: Tab::new(tab, 0., Colors::default()),
            visible,
        };
        blend_tab(&mut pixels, 5, size, &slide);
        assert_eq!(pixels[4], 0xff000000);
        assert_eq!(pixels[9], 0xff000000);
        if visible == 0. {
            assert_eq!(pixels[1], Colors::default().track);
            assert_eq!(pixels[0], 0);
            assert_eq!(pixels[6], 0);
        } else if visible == 1. {
            assert_eq!(pixels, [0xff000000; 10]);
        } else {
            assert_eq!(pixels[0] >> 24, 128);
            assert_eq!(pixels[1] >> 24, 255);
            assert!((pixels[1] & 255) > 0 && (pixels[1] & 255) < (Colors::default().track & 255));
        }
    }
}

#[test]
fn edge_progress_matches_slide_for_both_orientations() {
    let size = SIZE { cx: 12, cy: 12 };
    for (width, height) in [(8, 2), (2, 8)] {
        let rect = RECT {
            left: 2,
            top: 2,
            right: 2 + width,
            bottom: 2 + height,
        };
        let make = |p| Tab::new(rect, p, Colors::default());
        assert!(make(0.25) == make(0.26));
        for count in [0, 2, 8] {
            let tab = make(count as f64 / 8.);
            let mut pixels = [0xff000000; 144];
            let slide = EdgeTransition {
                offset: POINT::default(),
                tab,
                visible: 0.,
            };
            blend_tab(&mut pixels, 12, size, &slide);
            for y in 0..height {
                for x in 0..width {
                    let played = if width > height {
                        x < count
                    } else {
                        y >= height - count
                    };
                    let expected = if played {
                        0xff56e4cb
                    } else {
                        Colors::default().track
                    };
                    assert_eq!(pixels[((y + 2) * 12 + x + 2) as usize], expected);
                }
            }
        }
    }
}

impl Layer {
    pub(crate) fn verify_edge_progress(&self, height: i32, colors: Colors, playing: bool) {
        // SAFETY: 测试在提交细条的窗口线程读取有效位图，左侧细条从底部填充。
        let pixels = unsafe { std::slice::from_raw_parts(self.bits, self.stride * self.height) };
        assert_eq!(pixels[0], colors.track);
        assert_eq!(
            pixels[(height as usize - 1) * self.stride],
            if playing { colors.played } else { colors.track }
        );
        assert_eq!(pixels[self.stride / 2], 0);
    }
}

#[test]
#[ignore = "短暂显示黑白测试色块，检查桌面取色"]
fn tab_sampling_smoke() -> super::super::Result<()> {
    super::super::initialize()?;
    let rect = RECT {
        left: 0,
        top: 0,
        right: 32,
        bottom: 32,
    };
    let patch = Guide {
        hwnd: overlay_window(32, 32)?,
        rect,
    };
    let layer = Layer::new(32, 32)?;
    let mut watch = super::super::tab::Watch::new(patch.hwnd);
    let mut colors = Colors::default();
    let strip = RECT {
        left: 4,
        top: 5,
        right: 28,
        bottom: 6,
    };
    for (i, color) in [0xff000000, 0xffffffff].into_iter().enumerate() {
        unsafe {
            std::slice::from_raw_parts_mut(layer.bits, 32 * 32).fill(color);
            layer.submit(patch.hwnd, SIZE { cx: 32, cy: 32 }, None)?;
            SetWindowPos(
                patch.hwnd,
                Some(HWND_TOPMOST),
                200,
                100,
                32,
                32,
                SWP_SHOWWINDOW | SWP_NOACTIVATE,
            )?;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        let msg = MSG {
            hwnd: patch.hwnd,
            message: WM_TIMER,
            wParam: WPARAM(super::super::tab::TIMER),
            ..Default::default()
        };
        watch.update(&msg, strip, &mut colors.track);
        assert_eq!(colors.track, [0xffdadada, 0xff252525][i]);
        assert_eq!(colors.played, 0xff56e4cb);
    }
    Ok(())
}

#[test]
fn both_halos_fade_inward_and_follow_seeks_on_all_edges() {
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        let rect = edge.rect(160, 48, 2);
        let bounds = edge.inner_strip(rect, 0, 6);
        let w = bounds.right - bounds.left;
        let h = bounds.bottom - bounds.top;
        let mut pixels = vec![0; (w * h) as usize];
        let at = |along: i32, depth: i32| match edge {
            Edge::Left => ((h - 1 - along) * w + depth) as usize,
            Edge::Right => ((h - 1 - along) * w + w - 1 - depth) as usize,
            Edge::Top => (depth * w + along) as usize,
            Edge::Bottom => ((h - 1 - depth) * w + along) as usize,
        };
        for fraction in [1., 0.5, 0.] {
            paint_halo(
                &mut pixels,
                w,
                h,
                edge,
                Tab::new(rect, fraction, Colors::default()),
            );
            let end = edge.tab_length(160, 48) - 1;
            for (along, played) in [(0, fraction > 0.), (end, fraction == 1.)] {
                let expected = Colors::default().halo(0.5 / 6., if played { 1. } else { 0. });
                assert_ne!(expected, 0);
                assert_eq!(pixels[at(along, 0)], expected);
                for d in 1..6 {
                    assert!(pixels[at(along, d - 1)] >> 24 > pixels[at(along, d)] >> 24);
                }
            }
        }
    }
}

#[test]
fn capsule_light_follows_the_curve_and_preserves_alpha() {
    let clip = Clip {
        left: 0,
        right: 200,
        capsule: true,
        highlight: true,
        square_left: false,
    };
    for radius in [20., 24., 36.] {
        let top = capsule_light(0.5, 1., radius);
        let bottom = capsule_light(0.5, -1., radius);
        assert!(top > capsule_light(2., 1., radius));
        assert!(bottom < 0);
        assert_eq!(capsule_light(radius * 0.5, 0.5, radius), 0);
        let arc = edge_depth(radius as i32 - 1, 0, clip, radius);
        assert!(capsule_light(arc, 1., radius).abs_diff(top) <= 1);
        for strength in [top, bottom] {
            assert_eq!(tint(0, strength), 0);
            let p = tint(0x80804020, strength);
            assert_eq!(p >> 24, 128);
            assert!((p >> 16) & 255 <= 128);
            assert_eq!((p & 255) > 32, strength > 0);
        }
    }
}
