//! 复用离屏画布，合成歌词、标题、进度和过渡帧。
use super::{
    BackgroundStyle, COVER_SIZE, DEFAULT_PROGRESS, FADE, LyricsStyle, Panel, PanelWidth,
    cover_left, lyrics,
};
use cpui::{Context, Offscreen, Rect, Snapshot};
use std::time::Instant;

struct RingPixel {
    x: u32,
    y: u32,
    turn: f32,
    coverage: u32,
}

// 静态面板只在内容或交互变化时重绘。滚动帧只把可见字形叠到原始背景上。
pub struct Surface {
    pub(super) base: Offscreen,
    pub(super) scale: f32,
    logical_height: f32,
    pub(super) lyrics_style: LyricsStyle,
    capsule: bool,
    ring: Vec<RingPixel>,
    ring_end: usize,
    transparent: bool,
    pub(super) output: Snapshot,
    pub(super) line_height: u32,
    pub(super) line_width: u32,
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
            ring_end: 0,
            transparent: false,
            line_height: (2. * scale).round().max(1.) as u32,
            line_width: 0,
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
            && !panel.moving
            && !panel.resizing
            && panel.volume.is_none()
            && ctx.input.pointer.is_none()
            && panel.lyrics.as_ref().is_some_and(|v| v.available(now));
        let changed = visible != panel.show_lyrics;
        let width = panel.width.pixels(self.scale) as u32;
        let transparent = panel.background != BackgroundStyle::Cover;
        let mut style = panel.lyrics_style;
        style.single |= panel.capsule;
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
            ctx.frame(&mut self.base, panel);
            let base = self.base.snapshot();
            let width = panel.width.pixels(self.scale) as usize;
            self.output.width = width as u32;
            self.output.height = base.height;
            // GDI 按窗口宽度读取连续像素，跳过画布右侧未使用的部分。
            self.output.pixels.clear();
            if self.output.pixels.capacity() == 0 {
                self.output
                    .pixels
                    .reserve_exact(width * base.height as usize);
            }
            for row in base.pixels.chunks_exact(base.width as usize) {
                self.output.pixels.extend_from_slice(&row[..width]);
            }
            self.line_width = 0;
            self.ring_end = 0;
            if panel.progress_gradient && !self.capsule {
                self.line_width = panel.progress_pixels(self.output.width);
            } else {
                self.progress(panel);
            }
        }
        panel.paint_disc(now, self.scale, self.base.snapshot(), &mut self.output);
        let m = &panel.marquee;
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
        } else if panel.volume.is_none()
            && let Some(mask) = &m.mask
        {
            mask.compose(
                m.pixels as usize,
                m.period as usize,
                panel.text_left(),
                panel.text_width(),
                self.base.snapshot(),
                &mut self.output,
                ink,
            );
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
        if self.ring.is_empty() {
            let cy = h as f32 * 0.5;
            let cx = (cover_left(panel.height) + COVER_SIZE * 0.5) * self.scale;
            let radius = ((COVER_SIZE * 0.5 + 2.5) * self.scale).min(cy - self.scale);
            for y in 0..h {
                for x in 0..h.min(self.output.width) {
                    let dx = x as f32 + 0.5 - cx;
                    let dy = y as f32 + 0.5 - cy;
                    let distance = (dx.hypot(dy) - radius).abs();
                    let coverage =
                        ((self.scale + 0.5 - distance).clamp(0., 1.) * 255.).round() as u32;
                    if coverage > 0 {
                        let turn =
                            dx.atan2(-dy).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
                        self.ring.push(RingPixel {
                            x,
                            y,
                            turn,
                            coverage,
                        });
                    }
                }
            }
            self.ring.sort_unstable_by(|a, b| a.turn.total_cmp(&b.turn));
        }
        let old = self.ring_end;
        let end = self
            .ring
            .partition_point(|p| p.turn < panel.progress as f32);
        if old == end {
            return None;
        }
        let base = self.base.snapshot();
        let color = 0xff000000 | panel.progress_color();
        let mut bounds = [self.output.width, h, 0, 0];
        for p in &self.ring[old.min(end)..old.max(end)] {
            let bg = base.pixels[(p.y * base.width + p.x) as usize];
            self.output.pixels[(p.y * self.output.width + p.x) as usize] = if end > old {
                lyrics::lerp(bg, color, p.coverage)
            } else {
                bg
            };
            bounds[0] = bounds[0].min(p.x);
            bounds[1] = bounds[1].min(p.y);
            bounds[2] = bounds[2].max(p.x + 1);
            bounds[3] = bounds[3].max(p.y + 1);
        }
        self.ring_end = end;
        Some(bounds)
    }

    // 只改动线段增减的像素。向后跳转时从静态底图恢复，避免残留。
    pub fn progress(&mut self, panel: &Panel) -> Option<[u32; 4]> {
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
        let width = panel.progress_pixels(stride);
        let old = self.line_width;
        if old == width {
            return None;
        }
        let left = width.min(old);
        let right = width.max(old);
        let height = self.line_height.min(self.output.height);
        let y = if panel.progress_top {
            0
        } else {
            self.output.height - height
        };
        let color = panel.progress_color();
        for row in y..y + height {
            let range = (row * stride + left) as usize..(row * stride + right) as usize;
            if width > old {
                self.output.pixels[range].fill(0xff000000 | color);
            } else {
                let base = self.base.snapshot();
                let start = row * base.width;
                self.output.pixels[range].copy_from_slice(
                    &base.pixels[(start + left) as usize..(start + right) as usize],
                );
            }
        }
        self.line_width = width;
        Some([left, y, right, y + height])
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.output
    }

    pub fn is_transparent(&self) -> bool {
        self.transparent
    }
}
