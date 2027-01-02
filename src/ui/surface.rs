//! 复用离屏画布，合成歌词、标题、进度和过渡帧。
use super::{
    BackgroundStyle, COVER_SIZE, DEFAULT_PROGRESS, FADE, LyricsStyle, Panel, PanelWidth, lyrics,
};
use cpui::{Context, Offscreen, Rect, Snapshot};
use std::time::Instant;

struct BadgePixel {
    x: u32,
    y: u32,
    color: u32,
    alpha: u32,
    underneath: u32,
}

struct RingPixel {
    x: u32,
    y: u32,
    turn: f32,
    distance: f32,
}

// 静态面板只在内容或交互变化时重绘。滚动帧只把可见字形叠到原始背景上。
pub struct Surface {
    pub(super) base: Offscreen,
    pub(super) scale: f32,
    logical_height: f32,
    pub(super) lyrics_style: LyricsStyle,
    pub(super) capsule: bool,
    ring: Vec<RingPixel>,
    mute_badge: Vec<BadgePixel>,
    badge_visible: bool,
    ring_end: Option<f32>,
    ring_center: f32,
    line_subpixels: u32,
    transparent: bool,
    pub(super) output: Snapshot,
    pub(super) line_height: u32,
    pub(super) line_width: u32,
    old_cover: Option<(Instant, Vec<(u32, u32)>)>,
    transition: Option<(Instant, Vec<u32>)>,
    volume: bool,
}

impl Surface {
    pub fn new(height: f32, scale: f32) -> Result<Self, cpui::Error> {
        // CPUI 离屏画布尺寸固定。按最大宽度创建一次，拖动时保留字体和绘制缓存。
        let logical = (PanelWidth::MAX.pixels(scale) as f32 / scale).next_up();
        let logical_height = height.next_up();
        Ok(Self {
            scale,
            base: Offscreen::new(logical, logical_height, scale)?.with_threads(1),
            logical_height,
            lyrics_style: LyricsStyle::default(),
            capsule: false,
            ring: Vec::new(),
            mute_badge: Vec::new(),
            badge_visible: false,
            ring_end: None,
            ring_center: 0.,
            line_subpixels: 0,
            transparent: false,
            line_height: (2. * scale).round().max(1.) as u32,
            line_width: 0,
            old_cover: None,
            transition: None,
            volume: false,
            output: Snapshot {
                width: 0,
                height: 0,
                pixels: Vec::new(),
            },
        })
    }

    fn target(&self, transparent: bool) -> Result<Offscreen, cpui::Error> {
        let logical = (PanelWidth::MAX.pixels(self.scale) as f32 / self.scale).next_up();
        let target = Offscreen::new(logical, self.logical_height, self.scale)?;
        Ok(target.transparent(transparent).with_threads(1))
    }

    pub fn render(
        &mut self,
        ctx: &mut Context,
        panel: &mut Panel,
        scroll_only: bool,
    ) -> Option<Rect> {
        self.render_at(ctx, panel, scroll_only, Instant::now())
    }

    pub(super) fn render_at(
        &mut self,
        ctx: &mut Context,
        panel: &mut Panel,
        scroll_only: bool,
        now: Instant,
    ) -> Option<Rect> {
        let visible = panel.playback.playing
            && !panel.resizing
            && panel.volume.is_none()
            && (panel.moving || !panel.hover_controls(ctx.input.pointer))
            && panel.lyrics.as_ref().is_some_and(|v| v.available(now));
        let changed = visible != panel.show_lyrics;
        let width = panel.width.pixels(self.scale) as u32;
        let transparent = panel.background != BackgroundStyle::Cover;
        let style = panel.lyrics_style;
        let mut retargeted = self.lyrics_style != style || self.capsule != panel.capsule;
        self.lyrics_style = style;
        self.capsule = panel.capsule;
        if transparent != self.transparent {
            self.base = self.target(transparent).ok()?;
            self.transparent = transparent;
            self.transition = None;
            self.line_width = 0;
            retargeted = true;
        }
        if retargeted
            || self.volume
            || panel.volume.is_some()
            || width != self.output.width
            || (!panel.transitioning && !changed)
            || panel.lyrics.is_none()
        {
            self.transition = None;
        } else if changed {
            self.transition = Some((now, self.output.pixels.clone()));
        }
        self.restore_badge_area();
        // 保存上一次实际呈现的封面，包含唱片角度和可能未结束的交叉淡化。
        if self.volume
            || panel.volume.is_some()
            || width != self.output.width
            || retargeted
            || panel.fade.is_none()
        {
            self.old_cover = None;
        } else if let Some(fade) = &panel.fade
            && self
                .old_cover
                .as_ref()
                .is_none_or(|(start, _)| *start != fade.start)
        {
            let r = panel.cover_bounds();
            let half = COVER_SIZE * self.scale / 2.;
            let radius = if panel.capsule { half } else { 4. * self.scale };
            let cx = r.x * self.scale + half;
            let cy = r.y * self.scale + half;
            let mut old = Vec::with_capacity((4. * half * half) as usize);
            for y in (cy - half).floor() as u32..self.output.height.min((cy + half).ceil() as u32) {
                for x in (cx - half).floor() as u32..width.min((cx + half).ceil() as u32) {
                    let d = |p: f32| (p.abs() - half + radius).max(0.);
                    if d(x as f32 + 0.5 - cx).hypot(d(y as f32 + 0.5 - cy)) <= radius {
                        let i = (y * width + x) as usize;
                        old.push((i as u32, self.output.pixels[i]));
                    }
                }
            }
            self.old_cover = Some((fade.start, old));
        }
        self.volume = panel.volume.is_some();
        panel.show_lyrics = visible;
        let partial = scroll_only
            && self.output.width == width
            && !retargeted
            && !changed
            && ((panel.rotating_cover()
                && panel.marquee.interval_ms.is_none()
                && self.transition.is_none())
                || visible
                || panel.marquee.mask.is_some()
                || (self.transition.is_some() && panel.marquee.interval_ms.is_none()));
        let left = panel.text_left();
        let mut damage = None;
        if partial && self.transition.is_some() {
            // 过渡只影响封面右边，控制按钮与背景可以直接复用已排版的底图。
            let base = self.base.snapshot();
            let x = (left * self.scale).round() as usize;
            let pad = self.line_height as usize;
            let width = width as usize;
            for y in pad..(self.output.height as usize).saturating_sub(pad) {
                let src = y * base.width as usize + x;
                self.output.pixels[y * width + x..(y + 1) * width]
                    .copy_from_slice(&base.pixels[src..src + width - x]);
            }
        }
        if !partial {
            panel.controls.frame_time = Some(now);
            ctx.frame(&mut self.base, panel);
            let base = self.base.snapshot();
            let width = panel.width.pixels(self.scale) as usize;
            self.output.width = width as u32;
            self.output.height = base.height;
            // GDI 按窗口宽度读取连续像素，跳过画布右侧未使用的部分。
            self.output.pixels.clear();
            let needed = width * base.height as usize;
            let capacity = self.output.pixels.capacity();
            if capacity < needed {
                // 首帧按实际尺寸分配，拉宽时分段增长，不超过离屏画布。
                let grown = (capacity + capacity / 2).min(base.pixels.len());
                self.output.pixels.reserve_exact(needed.max(grown));
            }
            for row in base.pixels.chunks_exact(base.width as usize) {
                self.output.pixels.extend_from_slice(&row[..width]);
            }
            self.line_width = 0;
            self.ring_end = None;
            self.line_subpixels = 0;
            if panel.progress_gradient && !self.capsule {
                self.line_width = panel.progress_pixels(self.output.width);
            } else {
                self.paint_progress(panel);
            }
        }
        panel.paint_disc(now, self.scale, self.base.snapshot(), &mut self.output);
        if let (Some((_, old)), Some(fade)) = (&self.old_cover, &panel.fade) {
            let t = (fade.opacity * 255.).round() as u32;
            for &(i, color) in old {
                let dst = &mut self.output.pixels[i as usize];
                *dst = lyrics::lerp(*dst, color, t);
            }
        }
        if panel.muted && !self.volume {
            self.draw_mute_badge(panel);
        }
        let ink = panel.ink_rgb();
        if visible && let Some(view) = &mut panel.lyrics {
            let incremental = partial && self.transition.is_none();
            let Some(bounds) = view.compose(
                now,
                self,
                left,
                panel.theme.unwrap_or(DEFAULT_PROGRESS),
                ink,
                incremental,
            ) else {
                // 离屏字体资源创建失败时仍能使用普通面板。清空后只重绘一次。
                panel.lyrics = None;
                return self.render_at(ctx, panel, false, now);
            };
            if incremental {
                damage = Some(bounds);
            }
        } else if !panel.cover_only
            && panel.volume.is_none()
            && let Some(mask) = &panel.marquee.mask
        {
            mask.compose(panel, self.base.snapshot(), &mut self.output);
        }
        if let Some((start, old)) = &self.transition {
            let t = now.duration_since(*start).as_secs_f32() / FADE.as_secs_f32();
            if t >= 1. {
                self.transition = None;
            } else {
                let amount = (255. * t * t * (3. - 2. * t)) as u32;
                let x = (left * self.scale).round() as usize;
                let width = width as usize;
                let pad = self.line_height as usize;
                for y in pad..(self.output.height as usize).saturating_sub(pad) {
                    let range = y * width + x..(y + 1) * width;
                    for (dst, &src) in self.output.pixels[range.clone()]
                        .iter_mut()
                        .zip(&old[range])
                    {
                        *dst = lyrics::lerp(src, *dst, amount);
                    }
                }
            }
        }
        panel.transitioning = self.transition.is_some();
        damage
    }

    // 局部刷新前还原角标下的原图，避免进度环覆盖图标或抗锯齿边缘逐帧变深。
    fn restore_badge_area(&mut self) {
        if std::mem::take(&mut self.badge_visible) {
            for p in &self.mute_badge {
                self.output.pixels[(p.y * self.output.width + p.x) as usize] = p.underneath;
            }
        }
    }

    // 角标的右侧和下沿与封面外接矩形对齐。按画布 DPI 缓存抗锯齿像素。
    fn draw_mute_badge(&mut self, panel: &Panel) {
        if self.mute_badge.is_empty() {
            let cover = panel.cover_bounds();
            let scale = self.scale;
            let radius = 7.5 * scale;
            let cx = (cover.x + COVER_SIZE) * scale - radius;
            let cy = (cover.y + COVER_SIZE) * scale - radius;
            let coverage = |d: f32| (255. * (0.5 - d * scale).clamp(0., 1.)).round() as u32;
            for y in
                (cy - radius - 1.) as u32..self.output.height.min((cy + radius + 1.).ceil() as u32)
            {
                for x in (cx - radius - 1.) as u32
                    ..self.output.width.min((cx + radius + 1.).ceil() as u32)
                {
                    let u = (x as f32 + 0.5 - cx) / scale;
                    let v = ((y as f32 + 0.5 - cy) / scale).abs();
                    let alpha = coverage(u.hypot(v) - 7.5);
                    if alpha == 0 {
                        continue;
                    }
                    let speaker = (-4.9 - u).max(u + 0.6).max(v - (u + 4.6).max(1.65));
                    let dx = (u - 2.75).abs();
                    let t = ((dx + v) * 0.5).min(1.45);
                    let cross = (dx - t).hypot(v - t) - 0.66;
                    let color = lyrics::lerp(0xff19191c, 0xffffffff, coverage(speaker.min(cross)));
                    self.mute_badge.push(BadgePixel {
                        x,
                        y,
                        color,
                        alpha,
                        underneath: 0,
                    });
                }
            }
        }
        for p in &mut self.mute_badge {
            let pixel = &mut self.output.pixels[(p.y * self.output.width + p.x) as usize];
            p.underneath = *pixel;
            *pixel = lyrics::lerp(*pixel, p.color, p.alpha);
        }
        self.badge_visible = true;
    }

    // 渐变位于前景下方，终点移动一个物理像素后才需要更新底图。
    pub fn gradient_changed(&self, panel: &Panel) -> bool {
        panel.progress_gradient
            && !panel.capsule
            && panel.volume.is_none()
            && panel.progress_pixels(self.output.width) != self.line_width
    }

    // 画布的 DPI 和高度固定。只在首次绘制时计算圆环覆盖率和从十二点起的顺时针角度。
    fn ring_progress(&mut self, panel: &Panel) -> Option<[u32; 4]> {
        let h = self.output.height;
        let radius = ((COVER_SIZE * 0.5 + 2.5) * self.scale).min(h as f32 * 0.5 - self.scale);
        let cy = h as f32 * 0.5;
        let cx = if panel.cover_only || panel.height <= 62. {
            cy
        } else {
            (panel.cover_bounds().x + COVER_SIZE * 0.5) * self.scale
        };
        if self.ring.is_empty() || self.ring_center != cx {
            self.ring.clear();
            self.ring_center = cx;

            for y in 0..h {
                for x in 0..h.min(self.output.width) {
                    let dx = x as f32 + 0.5 - cx;
                    let dy = y as f32 + 0.5 - cy;
                    let distance = (dx.hypot(dy) - radius).abs();
                    if distance < self.scale + 0.5 {
                        let turn =
                            dx.atan2(-dy).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
                        self.ring.push(RingPixel {
                            x,
                            y,
                            turn,
                            distance,
                        });
                    }
                }
            }
            // 几何只在创建或圆心改变时生成。按角度排列后，逐帧只访问扫过的弧段。
            self.ring.sort_unstable_by(|a, b| a.turn.total_cmp(&b.turn));
        }
        let end = panel.progress.clamp(0., 1.) as f32;
        if self.ring_end == Some(end) {
            return None;
        }
        let base = self.base.snapshot();
        let color = 0xff000000 | panel.progress_color();
        let mut bounds = [self.output.width, h, 0, 0];
        let circumference = std::f32::consts::TAU * radius;
        let edge = self.scale + 0.5;
        let margin = edge / circumference;
        let old = self.ring_end.replace(end);
        let track = if panel.light_theme() {
            0xff000000
        } else {
            0xffffffff
        };
        // 端点靠近十二点时圆头会跨过起点，整圈重算可避免跳播后残留。
        let arc = match old {
            Some(prev) if prev.min(end) > margin && prev.max(end) < 1. - margin => {
                let first = self
                    .ring
                    .partition_point(|p| p.turn < prev.min(end) - margin);
                let last = self
                    .ring
                    .partition_point(|p| p.turn <= prev.max(end) + margin);
                &self.ring[first..last]
            }
            _ => self.ring.as_slice(),
        };
        for p in arc {
            let bg = base.pixels[(p.y * base.width + p.x) as usize];
            let ring = (edge - p.distance).clamp(0., 1.);
            let along = (p.turn - end).max(0.).min(1. - p.turn) * circumference;
            let fill = if end == 0. || along >= edge {
                0.
            } else if along == 0. {
                ring
            } else {
                (edge - p.distance.hypot(along)).clamp(0., 1.)
            };
            let muted = lyrics::lerp(bg, track, (42. * (ring - fill)) as u32);
            let pixel = lyrics::lerp(muted, color, (255. * fill).round() as u32);
            let dst = &mut self.output.pixels[(p.y * self.output.width + p.x) as usize];
            if *dst == pixel {
                continue;
            }
            *dst = pixel;
            bounds[0] = bounds[0].min(p.x);
            bounds[1] = bounds[1].min(p.y);
            bounds[2] = bounds[2].max(p.x + 1);
            bounds[3] = bounds[3].max(p.y + 1);
        }
        (bounds[2] > bounds[0]).then_some(bounds)
    }

    // 只改动线段增减的像素。向后跳转时从静态底图恢复，避免残留。
    pub fn progress(&mut self, panel: &Panel) -> Option<[u32; 4]> {
        if !self.badge_visible {
            return self.paint_progress(panel);
        }
        self.restore_badge_area();
        let bounds = self.paint_progress(panel);
        self.draw_mute_badge(panel);
        bounds
    }

    fn paint_progress(&mut self, panel: &Panel) -> Option<[u32; 4]> {
        if panel.volume.is_some() {
            return None;
        }
        let stride = self.output.width;
        if self.capsule {
            return self.ring_progress(panel);
        }
        if panel.progress_gradient {
            return None;
        }
        let end = (panel.progress.clamp(0., 1.) * f64::from(stride) * 255.).round() as u32;
        let old = self.line_subpixels;
        if old == end {
            return None;
        }
        let left = old.min(end) / 255;
        let right = old.max(end).div_ceil(255);
        let height = self.line_height.min(self.output.height);
        let y = if panel.progress_top {
            0
        } else {
            self.output.height - height
        };
        let color = 0xff000000 | panel.progress_color();
        let base = self.base.snapshot();
        for row in y..y + height {
            for x in left..right {
                let bg = base.pixels[(row * base.width + x) as usize];
                self.output.pixels[(row * stride + x) as usize] =
                    lyrics::lerp(bg, color, end.saturating_sub(x * 255));
            }
        }
        self.line_subpixels = end;
        self.line_width = panel.progress_pixels(stride);
        Some([left, y, right, y + height])
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.output
    }

    pub fn is_transparent(&self) -> bool {
        self.transparent
    }
}
