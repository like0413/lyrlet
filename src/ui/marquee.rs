//! 歌曲信息排版和长标题滚动。正常路径复用字形蒙版，超长标题回退到直接绘制。
use super::{
    ARTIST_SIZE, ARTIST_TOP, Panel, SINGLE_TOP, TEXT_HEIGHT, TITLE_SIZE, TITLE_TOP, WHITE,
};
use cpui::{Color, Font, FontWeight, Frame, Painter, Rect, Snapshot, TextAntialias, Ui};
use std::time::{Duration, Instant};

const GAP: f32 = 24.;

#[derive(Default)]
pub(super) struct Marquee {
    pub(super) interval_ms: Option<u32>,
    pub(super) pixels: u32,
    pub(super) period: u32,
    pub(super) last_step: Option<Instant>,
    pub(super) mask: Option<TitleMask>,
    pub(super) failed_mask: Option<(f32, f32)>,
}

impl Marquee {
    pub(super) fn layout(&mut self, width: f32, available: f32, scale: f32) {
        if width <= available {
            *self = Self::default();
            return;
        }
        // 125% 缩放对应 30 ms。其他 DPI 调整节拍，不在单帧内补走多像素。
        self.interval_ms = Some((37.5 / scale).round().max(15.) as u32);
        let period = ((width + GAP) * scale).round() as u32;
        if self.period != period {
            self.mask = None;
            self.failed_mask = None;
            self.period = period;
        }
        if self.pixels >= self.period {
            self.pixels = 0;
        }
    }
}

// 用黑底白字保留每个颜色通道的 ClearType 覆盖率。只缓存当前曲目的一周期。
pub(super) struct TitleMask {
    pub(super) scale: f32,
    height: f32,
    pub(super) top: usize,
    pub(super) pixels: Vec<u32>,
}

impl TitleMask {
    fn new(
        title: &str,
        font: Font,
        period: u32,
        scale: f32,
        height: f32,
        centered: bool,
    ) -> Option<Self> {
        // 异常长的媒体标题回退到直接绘制，避免按外部输入无限分配。
        let rows = (21. * scale).ceil() as u32;
        if period.checked_mul(rows)? > 512 * 1024 {
            return None;
        }
        let y = (height - TEXT_HEIGHT) / 2. + if centered { SINGLE_TOP - TITLE_TOP } else { 0. };
        let top = (y * scale).floor() as usize;
        let mut renderer = cpui_render::Renderer::offscreen(
            period as f32 / scale,
            rows as f32 / scale,
            scale,
            Color::hex(0),
        )
        .ok()?
        .with_threads(1);
        renderer.set_text_antialias(TextAntialias::System);
        renderer.draw(|frame| {
            let m = frame.metrics(font);
            let baseline =
                ((y + TITLE_TOP + (m.ascent + m.descent + m.cap_height) * 0.5) * scale).round();
            frame.text(
                font,
                (0., (baseline - top as f32) / scale),
                title,
                WHITE,
                frame.bounds(),
            );
        });
        let image = renderer.snapshot()?;
        if image.width != period {
            return None;
        }
        // 透明行没有笔画，不需要逐帧混合或提交。
        let stride = period as usize;
        let ink = |c: &u32| c & 0xffffff != 0;
        let first = image.pixels.iter().position(ink).unwrap_or(0) / stride;
        let end = image.pixels.iter().rposition(ink).unwrap_or(0) / stride + 1;
        Some(Self {
            scale,
            height,
            top: top + first,
            pixels: image.pixels[first * stride..end * stride].to_vec(),
        })
    }

    pub(super) fn compose(&self, panel: &Panel, base: &Snapshot, output: &mut Snapshot) {
        let offset = panel.marquee.pixels as usize;
        let period = panel.marquee.period as usize;
        let ink = panel.ink_rgb();
        let text_left = panel.text_left();
        let available = panel.text_width();
        let left = (text_left * self.scale).round() as usize;
        let width = (((text_left + available) * self.scale).round() as usize).saturating_sub(left);
        let edge = ((6. * self.scale).round() as usize).min(width / 2);
        let strength = ((offset.min(period - offset) as f32) / (6. * self.scale)).min(1.);
        // 循环边界最多拆成两段。中间区域无渐隐，使用连续切片做整数混合。
        let center = width - 2 * edge;
        let from = (offset + edge) % period;
        let first = center.min(period - from);
        for (row, mask) in self.pixels.chunks_exact(period).enumerate() {
            if self.top + row >= base.height as usize {
                break;
            }
            let start = (self.top + row) * base.width as usize + left;
            let dst = (self.top + row) * output.width as usize + left;
            let dest = &mut output.pixels[dst..dst + width];
            let bg = &base.pixels[start..start + width];
            blend_text_color(
                &mut dest[edge..edge + first],
                &bg[edge..edge + first],
                &mask[from..from + first],
                ink,
            );
            if first < center {
                blend_text_color(
                    &mut dest[edge + first..width - edge],
                    &bg[edge + first..width - edge],
                    &mask[..center - first],
                    ink,
                );
            }
            for i in 0..edge {
                let t = (i as f32 + 0.5) / edge as f32;
                for (x, opacity) in [(i, 1. - strength * (1. - t)), (width - 1 - i, t)] {
                    let index = offset + x;
                    let coverage = mask[if index >= period {
                        index - period
                    } else {
                        index
                    }];
                    let color = bg[x];
                    if coverage & 0xffffff == 0 {
                        dest[x] = color;
                        continue;
                    }
                    let opacity = (opacity * 255.).round() as u32;
                    let channel = |shift: u32| {
                        let from = (color >> shift) & 255;
                        let to = (ink >> shift) & 255;
                        mix_channel(from, to, ((coverage >> shift) & 255) * opacity) << shift
                    };
                    let dst_alpha = color >> 24;
                    let alpha = (coverage & 255)
                        .max((coverage >> 8) & 255)
                        .max((coverage >> 16) & 255);
                    dest[x] = (mix_channel(dst_alpha, 255, alpha * opacity) << 24)
                        | channel(0)
                        | channel(8)
                        | channel(16);
                }
            }
        }
    }
}

fn mix_channel(from: u32, to: u32, coverage: u32) -> u32 {
    // 两个 8 位通道按字形覆盖率与边缘不透明度混合，最大中间值小于 2^24。
    (from * (65025 - coverage) + to * coverage + 32512) / 65025
}

// 在保持逐通道文字覆盖的同时写入不透明前景色，并保留底图像素自身的透明度。
fn blend_text_color(dest: &mut [u32], bg: &[u32], mask: &[u32], ink: u32) {
    for ((out, &color), &mask) in dest.iter_mut().zip(bg).zip(mask) {
        let channel = |shift: u32| {
            let coverage = (mask >> shift) & 255;
            mix_channel((color >> shift) & 255, (ink >> shift) & 255, coverage * 255) << shift
        };
        let coverage = (mask & 255).max((mask >> 8) & 255).max((mask >> 16) & 255);
        let alpha = mix_channel(color >> 24, 255, coverage * 255);
        *out = (alpha << 24) | channel(0) | channel(8) | channel(16);
    }
}

impl Panel {
    // 只由动画计时器推进。鼠标移动、系统重绘和媒体通知不影响位置。
    pub fn scroll_tick(&mut self, now: Instant) {
        if self.show_lyrics || self.volume.is_some() {
            return;
        }
        let m = &mut self.marquee;
        let Some(ms) = m.interval_ms else { return };
        if !self.playback.playing {
            return;
        }
        // 封面渐变会暂时加快计时器，避免文字随之加速。
        if (self.fade.is_some() || self.transitioning || self.controls.active())
            && m.last_step.is_some_and(|last| {
                now.saturating_duration_since(last) < Duration::from_millis(u64::from(ms) * 3 / 4)
            })
        {
            return;
        }
        m.pixels = (m.pixels + 1) % m.period;
        m.last_step = Some(now);
    }

    pub(super) fn labels(&mut self, ui: &mut Ui<'_>) {
        let title = if self.title.is_empty() {
            "未知曲目"
        } else {
            &self.title
        };
        let font = title_font();
        let width = ui.font_system().measure(font, title);
        let available = self.text_width();
        self.marquee.layout(width, available, ui.scale_factor());
        let scrolling = self.marquee.interval_ms.is_some();
        let scale = ui.scale_factor();
        if scrolling
            && self.marquee.failed_mask != Some((scale, self.height))
            && self
                .marquee
                .mask
                .as_ref()
                .is_none_or(|mask| mask.scale != scale || mask.height != self.height)
        {
            self.marquee.mask = TitleMask::new(
                title,
                font,
                self.marquee.period,
                scale,
                self.height,
                self.artist.is_empty(),
            );
            self.marquee.failed_mask = self.marquee.mask.is_none().then_some((scale, self.height));
        }
        let ink = self.ink();
        ui.canvas(available, TEXT_HEIGHT).paint(|p| {
            if !scrolling {
                p.text(
                    font,
                    (
                        0.,
                        if self.artist.is_empty() {
                            SINGLE_TOP
                        } else {
                            TITLE_TOP
                        },
                    ),
                    title,
                    ink,
                );
            }
            if !self.artist.is_empty() {
                artist_label(p, &self.artist, available, ink);
            }
        });
        if scrolling && self.marquee.mask.is_none() {
            ui.custom_area(0, available, TEXT_HEIGHT);
        }
    }

    pub(super) fn paint_scrolling_title(&mut self, frame: &mut Frame<'_>, rect: Rect) {
        let scale = frame.scale();
        let font = title_font();
        let metrics = frame.metrics(font);
        // 与 CPUI Canvas 的文字顶边定位对齐。
        let top = rect.y
            + if self.artist.is_empty() {
                SINGLE_TOP
            } else {
                TITLE_TOP
            };
        let baseline =
            ((top + (metrics.ascent + metrics.descent + metrics.cap_height) * 0.5) * scale).round()
                / scale;
        let offset = self.marquee.pixels as f32 / scale;
        let next = self.marquee.period as f32 / scale - offset;
        let left = (rect.x * scale).round();
        let right = (rect.right() * scale).round();
        let edge = (6. * scale).round() as u32;
        let strength = (offset.min(next) / 6.).min(1.);
        let ink = self.ink();

        // 只给字形设置透明度，背景保持原样。CPUI 向外取整裁剪范围，
        // 每段内缩 1/4 物理像素，避免相邻列因浮点误差重复绘制。
        let mut draw = |x: f32, end: f32, opacity: f32| {
            let clip = Rect::new((x + 0.25) / scale, rect.y, (end - x - 0.5) / scale, rect.h);
            let color = ink.alpha(opacity);
            frame.text(font, (rect.x - offset, baseline), &self.title, color, clip);
            if next < rect.w {
                frame.text(font, (rect.x + next, baseline), &self.title, color, clip);
            }
        };
        draw(left + edge as f32, right - edge as f32, 1.);
        for i in 0..edge {
            let x = i as f32;
            let alpha = (x + 0.5) / edge as f32;
            draw(left + x, left + x + 1., 1. - strength * (1. - alpha));
            draw(right - x - 1., right - x, alpha);
        }
    }
}

fn title_font() -> Font {
    Font::ui(TITLE_SIZE).weight(FontWeight::SEMIBOLD)
}

fn artist_font() -> Font {
    Font::ui(ARTIST_SIZE).weight(FontWeight::MEDIUM)
}

fn artist_label(p: &mut Painter<'_>, text: &str, available: f32, ink: Color) {
    let font = artist_font();
    let color = ink.alpha(0.88);
    if p.measure(font, text) <= available {
        p.text(font, (0., ARTIST_TOP), text, color);
        return;
    }
    let available = available - p.measure(font, "…");
    let mut end = 0;
    for (index, ch) in text.char_indices() {
        let next = index + ch.len_utf8();
        if p.measure(font, &text[..next]) > available {
            break;
        }
        end = next;
    }
    p.text(
        font,
        (0., ARTIST_TOP),
        format_args!("{}…", &text[..end]),
        color,
    );
}
