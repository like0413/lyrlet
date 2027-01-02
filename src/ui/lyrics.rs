use super::*;
use crate::{
    lyrics::{Clock, Line, Sheet},
    media::Timeline,
};
use cpui_render::Renderer;

// WM_TIMER 最小间隔。仅在短暂的换行期间使用，不改变系统定时器精度。
const SHIFT_FRAME_MS: u32 = 10;
// 只在横向移动时提高刷新频率，避开 16 ms 在部分 Windows 计时器上跨两个节拍。
const SCROLL_FRAME_MS: u32 = 15;
const SUBPIXELS: u32 = 16;

pub(super) struct View {
    sheet: Sheet,
    clock: Clock,
    rows: Option<Rows>,
    pub next: Option<u32>,
    colors: Vec<u32>,
    alphas: Vec<f32>,
}

impl View {
    pub fn new(sheet: Sheet) -> Self {
        Self {
            sheet,
            clock: Clock::default(),
            rows: None,
            next: None,
            colors: Vec::new(),
            alphas: Vec::new(),
        }
    }

    pub fn sync(&mut self, sample: Timeline, playback: Playback) -> bool {
        self.clock.poll_interval = playback.poll_interval().unwrap_or_default();
        let jump = self.clock.sync(
            sample,
            playback.rate_milli as f64 / 1000.,
            self.sheet.duration_ms,
        );
        if jump && let Some(rows) = &mut self.rows {
            rows.last = None;
            rows.previous = None;
        }
        jump
    }

    pub fn available(&self, now: Instant) -> bool {
        self.clock.position(now).is_some()
    }

    pub fn release(&mut self) {
        self.rows = None;
        self.next = None;
        self.colors = Vec::new();
        self.alphas = Vec::new();
    }

    pub fn compose(
        &mut self,
        now: Instant,
        surface: &mut Surface,
        left: f32,
        theme: u32,
        ink: u32,
        partial: bool,
    ) -> Option<Rect> {
        let ms = self.clock.position(now)?;
        let scale = surface.scale;
        let base = surface.base.snapshot();
        let output = &mut surface.output;
        let style = surface.lyrics_style;
        let index = self.sheet.index(ms);
        let current = &self.sheet.lines[index];
        let next = self.sheet.lines.get(index + 1);
        let secondary = if style.single {
            None
        } else {
            current
                .translation
                .as_deref()
                .or_else(|| next.map(|l| l.text.as_str()))
        };
        let padding = if surface.capsule { 4. } else { 0. };
        let x = ((left + padding) * scale).round() as usize;
        let width = (output.width as usize)
            .saturating_sub(x + ((RIGHT_PAD + padding) * scale).round() as usize);
        if width == 0 {
            return None;
        }
        if self
            .rows
            .as_ref()
            .is_none_or(|r| r.index != index || r.scale != scale || r.style != style)
        {
            // 复用同一首歌的离屏字体缓存，字号或 DPI 改变时重建。
            let (mut renderer, previous) = match self
                .rows
                .take()
                .filter(|r| r.scale == scale && r.style.size == style.size)
            {
                Some(old) => {
                    let promote = old.style == style
                        && old.last.is_some()
                        && old.index + 1 == index
                        && ms < current.start;
                    let preview = old
                        .second
                        .filter(|_| self.sheet.lines[old.index].translation.is_none());
                    (old.renderer, promote.then_some((old.primary, preview)))
                }
                None => {
                    let longest = self
                        .sheet
                        .lines
                        .iter()
                        .flat_map(|l| {
                            [
                                l.text.as_str(),
                                l.translation.as_deref().unwrap_or_default(),
                            ]
                        })
                        .map(|s| s.chars().count())
                        .max()
                        .unwrap_or_default();
                    let logical = (longest as f32 * 18. + 8.).min(2048.);
                    let Ok(renderer) = Renderer::offscreen(
                        logical,
                        (style.size as f32 * 1.5).max(24.),
                        scale,
                        Color::hex(0),
                    ) else {
                        return None;
                    };
                    (renderer.with_threads(1), None)
                }
            };
            let primary = Row::new(&mut renderer, &current.text, Some(current), scale, style)?;
            let second = secondary.and_then(|s| Row::new(&mut renderer, s, None, scale, style));
            self.rows = Some(Rows {
                renderer,
                index,
                style,
                scale,
                primary,
                second,
                previous,
                last: None,
            });
        }
        let rows = self.rows.as_mut().unwrap();
        let area = TEXT_HEIGHT + (style.size.saturating_sub(16) as f32);
        let top = ((output.height as f32 - area * scale) / 2.)
            .round()
            .max(surface.line_height as f32) as usize;
        let bottom = (output.height as usize).saturating_sub(top);
        if bottom <= top {
            return None;
        }
        let mut canvas = Canvas {
            alignment: style.alignment,
            output,
            x,
            width,
            top,
            bottom,
            scale,
            columns: 0..width,
            colors: std::mem::take(&mut self.colors),
            alphas: std::mem::take(&mut self.alphas),
            ink,
        };
        let remaining = current.start.saturating_sub(ms);
        let lead = self.sheet.lead(index);
        let shifting = rows.previous.is_some() && remaining > 30 && lead > 30;
        let shift = if shifting {
            let t = ((remaining - 30) as f32 / (lead - 30) as f32).min(1.);
            t * t * (3. - 2. * t)
        } else {
            0.
        };
        if !shifting {
            rows.previous = None;
        }
        let upper = TITLE_TOP - style.size.saturating_sub(16) as f32 * 0.5;
        let y = if rows.second.is_some() {
            upper
        } else {
            SINGLE_TOP
        };
        let step = ARTIST_TOP - upper;
        let accent = blend(ink, theme, 180);
        let duration = (current.end - current.start) as f32;
        let progress = (ms.saturating_sub(current.start) as f32 / duration).min(1.);
        let overflow = rows.primary.width.saturating_sub(width);
        // 整行共享 1/16 像素位移，沿用原来的时间窗口和字形缓存。
        let distance = overflow as f32 * ((progress - 0.28) / 0.60).clamp(0., 1.);
        let scroll = (distance * SUBPIXELS as f32).round() as u32;
        let (played, active) = rows.primary.highlight(current, ms);
        let mark = played.min(rows.primary.width as f32);
        if partial
            && let Some((offset, last)) = rows.last
            && !shifting
        {
            // 只恢复主行覆盖的扫描线，交叠处仍按原顺序合成第二行。
            let end = canvas.origin(&rows.primary, y) as i32
                + (rows.primary.pixels.len() / rows.primary.width) as i32;
            canvas.bottom = (end.max(0) as usize).clamp(top, bottom);
            if offset == scroll {
                let x = scroll as f32 / SUBPIXELS as f32;
                let inset = canvas.inset(rows.primary.width);
                let column = |p: f32| (inset + p as usize).min(width);
                canvas.columns = if mark == last {
                    0..0
                } else {
                    column((last.min(mark) - x).floor())..column((last.max(mark) - x).ceil())
                };
            }
        }
        rows.last = (!shifting).then_some((scroll, mark));
        canvas.reset(base);
        if let Some((old, _)) = &rows.previous {
            let (played, _) = old.highlight(&self.sheet.lines[index - 1], ms);
            canvas.draw(
                old,
                (
                    if style.single { SINGLE_TOP } else { upper },
                    -step * (1. - shift),
                ),
                old.width.saturating_sub(width) as u32 * SUBPIXELS,
                played,
                accent,
                shift,
            );
        }
        if let Some((_, Some(preview))) = &rows.previous {
            canvas.promote(preview, &rows.primary, y, 1. - shift);
        } else {
            canvas.draw(
                &rows.primary,
                (y, if style.single { step } else { ARTIST_TOP - y } * shift),
                scroll,
                played,
                accent,
                1. - shift,
            );
        }
        // 第二行沿用第一行未高亮文字的前景色和亮度，只靠字号、字重区分层级。
        if let Some(second) = &rows.second {
            canvas.draw(second, (ARTIST_TOP, step * shift), 0, 0., accent, 1.);
        }

        // 静止时等到下一次词、行或滚动边界。只在像素变化期间连续刷新。
        let scrolling = overflow > 0 && (0.28..0.88).contains(&progress);
        self.next = if shifting {
            Some(SHIFT_FRAME_MS)
        } else if scrolling {
            Some(SCROLL_FRAME_MS)
        } else if active {
            Some(33)
        } else {
            let scroll_start = current.start + (duration * 0.28).ceil() as u64;
            let due = [
                next.map(|l| l.start.saturating_sub(self.sheet.lead(index + 1))),
                current
                    .words
                    .get(current.words.partition_point(|w| w.start <= ms))
                    .map(|w| w.start),
                Some(current.start),
                (overflow > 0).then_some(scroll_start),
            ]
            .into_iter()
            .flatten()
            .filter(|&t| t > ms)
            .min();
            due.map(|t| {
                ((t - ms) as f64 / self.clock.rate())
                    .ceil()
                    .clamp(1., 2000.) as u32
            })
        };
        let rect = Rect::new(
            (x + canvas.columns.start) as f32 / scale,
            top as f32 / scale,
            canvas.columns.len() as f32 / scale,
            (canvas.bottom - top) as f32 / scale,
        );
        self.colors = canvas.colors;
        self.alphas = canvas.alphas;
        Some(rect)
    }
}

struct Rows {
    renderer: Renderer,
    index: usize,
    style: LyricsStyle,
    scale: f32,
    primary: Row,
    second: Option<Row>,
    previous: Option<(Row, Option<Row>)>,
    last: Option<(u32, f32)>,
}

// 每行只做一次字形栅格化。按完整前缀测量，避免用字数均分中英文混排行。
struct Row {
    pixels: Vec<u8>,
    width: usize,
    ends: Vec<f32>,
    baseline_offset: f32,
}

impl Row {
    fn new(
        renderer: &mut Renderer,
        text: &str,
        line: Option<&Line>,
        scale: f32,
        style: LyricsStyle,
    ) -> Option<Self> {
        let (size, normal, weight) = if line.is_some() {
            (style.size as f32, TITLE_SIZE, FontWeight::SEMIBOLD)
        } else {
            (style.secondary_size(), ARTIST_SIZE, FontWeight::MEDIUM)
        };
        let font = Font::ui(size).weight(weight);
        let mut ends = Vec::with_capacity(line.map_or(0, |l| l.words.len()));
        let mut width = 0;
        let mut baseline_offset = 0.;
        let drawn = renderer.draw(|frame| {
            let m = frame.metrics(font);
            let origin = (m.ascent + m.descent + m.cap_height) * 0.5 * scale;
            let baseline = (origin + TITLE_TOP * scale).round();
            // 保持每行的视觉中心不变，字号变化只影响字形大小。
            let reference = frame.metrics(Font::ui(normal).weight(weight));
            let center_delta =
                (reference.ascent + reference.descent - (m.ascent + m.descent)) * 0.5;
            baseline_offset = origin - baseline + center_delta * scale;
            frame.text(font, (0., baseline / scale), text, WHITE, frame.bounds());
            width = (frame.measure(font, text) * scale).ceil() as usize;
            if let Some(l) = line {
                if l.words.len() <= 64 {
                    ends.extend(
                        l.words
                            .iter()
                            .map(|w| frame.measure(font, &text[..w.end_byte]) * scale),
                    );
                } else {
                    // 特长逐字行按片段累加，按整行实测宽度校正字距。
                    let mut start = 0;
                    let mut advance = 0.;
                    for word in &l.words {
                        advance += frame.measure(font, &text[start..word.end_byte]) * scale;
                        start = word.end_byte;
                        ends.push(advance);
                    }
                    advance += frame.measure(font, &text[start..]) * scale;
                    if advance > 0. {
                        for end in &mut ends {
                            *end *= width as f32 / advance;
                        }
                    }
                }
            }
        });
        if !drawn {
            return None;
        }
        // 画布按块复用，只留下单通道遮罩，每行最多 4 MiB。
        let height = renderer.snapshot()?.height as usize;
        let width = width.max(1).min((4 * 1024 * 1024) / height.max(1));
        let mut pixels = vec![0; width * height];
        let mut offset = 0;
        while offset < width {
            if offset != 0
                && !renderer.draw(|frame| {
                    let m = frame.metrics(font);
                    let baseline =
                        ((m.ascent + m.descent + m.cap_height) * 0.5 + TITLE_TOP) * scale;
                    frame.text(
                        font,
                        (-(offset as f32) / scale, baseline.round() / scale),
                        text,
                        WHITE,
                        frame.bounds(),
                    );
                })
            {
                return None;
            }
            let image = renderer.snapshot()?;
            let stride = image.width as usize;
            if stride == 0 {
                return None;
            }
            let count = stride.min(width - offset);
            for (src, dst) in image
                .pixels
                .chunks_exact(stride)
                .zip(pixels.chunks_exact_mut(width))
            {
                for (out, pixel) in dst[offset..offset + count].iter_mut().zip(src) {
                    *out = *pixel as u8;
                }
            }
            offset += count;
        }
        Some(Self {
            pixels,
            width,
            ends,
            baseline_offset,
        })
    }

    fn highlight(&self, line: &Line, ms: u64) -> (f32, bool) {
        if line.words.is_empty() {
            return (if ms >= line.start { f32::MAX } else { 0. }, false);
        }
        let i = line.words.partition_point(|w| w.end <= ms);
        let left = if i == 0 { 0. } else { self.ends[i - 1] };
        let Some(w) = line.words.get(i) else {
            return (f32::MAX, false);
        };
        if ms < w.start {
            return (left, false);
        }
        let fraction = (ms - w.start) as f32 / (w.end - w.start) as f32;
        (left + (self.ends[i] - left) * fraction, true)
    }
}

// 每条扫描线共享纵向插值参数，不分配中间位图。
struct MaskLine<'a> {
    upper: &'a [u8],
    lower: &'a [u8],
    fraction: f32,
    step: f32,
}

impl<'a> MaskLine<'a> {
    fn new(row: &'a Row, width: f32, y: f32) -> Self {
        let line = |i: i32| {
            if i < 0 {
                return &[][..];
            }
            let start = i as usize * row.width;
            row.pixels.get(start..start + row.width).unwrap_or_default()
        };
        let i = y.floor() as i32;
        Self {
            upper: line(i),
            lower: line(i + 1),
            fraction: y - i as f32,
            step: row.width as f32 / width,
        }
    }

    fn sample(&self, x: usize) -> f32 {
        let x = ((x as f32 + 0.5) * self.step - 0.5).max(0.);
        let i = x as usize;
        let horizontal = |line: &[u8]| {
            let a = line.get(i).copied().unwrap_or(0) as f32;
            let b = line.get(i + 1).copied().unwrap_or(0) as f32;
            a + (b - a) * (x - i as f32)
        };
        let a = horizontal(self.upper);
        a + (horizontal(self.lower) - a) * self.fraction
    }
}

struct Canvas<'a> {
    alignment: LyricsAlignment,
    output: &'a mut Snapshot,
    x: usize,
    width: usize,
    top: usize,
    bottom: usize,
    scale: f32,
    columns: std::ops::Range<usize>,
    // 同一行字形共享列颜色和透明度，避免每个字形扫描线重复计算。
    colors: Vec<u32>,
    alphas: Vec<f32>,
    ink: u32,
}

impl Canvas<'_> {
    // 以封面右侧的歌词区域为基准。超长行从左侧开始滚动。
    fn inset(&self, text_width: usize) -> usize {
        match self.alignment {
            LyricsAlignment::Left => 0,
            LyricsAlignment::Center => self.width.saturating_sub(text_width) / 2,
        }
    }

    fn reset(&mut self, base: &Snapshot) {
        let x = self.x + self.columns.start;
        let count = self.columns.len();
        for y in self.top..self.bottom {
            let from = y * base.width as usize + x;
            let to = y * self.output.width as usize + x;
            self.output.pixels[to..to + count].copy_from_slice(&base.pixels[from..from + count]);
        }
    }

    fn origin(&self, row: &Row, y: f32) -> f32 {
        let center = self.output.height as f32 * 0.5;
        (center + (y - TEXT_HEIGHT * 0.5) * self.scale + row.baseline_offset).round()
    }

    // 预览和主行使用相同颜色和亮度，只改变字重。先把两张字形蒙版映射到
    // 相同尺寸，再混合覆盖率。仅在开唱前调用，此时尚无逐字高亮或横向滚动。
    fn promote(&mut self, small: &Row, large: &Row, target: f32, t: f32) {
        let foreground = 0xff000000 | self.ink;
        if t == 0. {
            self.draw(small, (ARTIST_TOP, 0.), 0, 0., foreground, 1.);
            return;
        }
        if t == 1. {
            self.draw(large, (target, 0.), 0, 0., foreground, 1.);
            return;
        }
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let width = mix(small.width as f32, large.width as f32);
        let count = (width.ceil() as usize).min(self.width);
        let inset = self.inset(count);
        let height = (small.pixels.len() / small.width) as f32;
        let center = mix(self.origin(small, ARTIST_TOP), self.origin(large, target)) + height * 0.5;
        let size = mix(ARTIST_SIZE, TITLE_SIZE);
        let top = (center - height * 0.6).floor() as usize;
        let bottom = (center + height * 0.6).ceil() as usize;
        for y in top.max(self.top)..bottom.min(self.bottom) {
            let dy = (y as f32 + 0.5 - center) / size;
            let a = MaskLine::new(small, width, height * 0.5 + dy * ARTIST_SIZE - 0.5);
            let b = MaskLine::new(large, width, height * 0.5 + dy * TITLE_SIZE - 0.5);
            let start = y * self.output.width as usize + self.x + inset;
            for (x, out) in self.output.pixels[start..start + count]
                .iter_mut()
                .enumerate()
            {
                let coverage = mix(a.sample(x), b.sample(x));
                if coverage > 0. {
                    let edge = if width > count as f32 {
                        count - x
                    } else {
                        count
                    };
                    let fade = (edge as f32 / (6. * self.scale)).min(1.);
                    *out = lerp(*out, foreground, (coverage * fade) as u32);
                }
            }
        }
    }

    fn draw(
        &mut self,
        row: &Row,
        (y, offset): (f32, f32),
        scroll_units: u32,
        played: f32,
        accent: u32,
        opacity: f32,
    ) {
        // 合并文字区起点、行偏移和字形基线后取整，避免分数 DPI 下累积误差。
        let base = self.origin(row, y);
        // 只对运动位移做亚像素插值，静止时使用原始字形。
        let position = base + offset * self.scale;
        let y0 = position.floor() as i32;
        let fraction = position - y0 as f32;
        let scroll = (scroll_units / SUBPIXELS) as usize;
        let phase = scroll_units % SUBPIXELS;
        let count = self.width.min(row.width - scroll);
        // 脏区使用画布坐标，字形蒙版和高亮进度使用行内坐标。
        let inset = self.inset(row.width);
        let left = self.columns.start.saturating_sub(inset);
        let right = count.min(self.columns.end.saturating_sub(inset));
        if left >= right {
            return;
        }
        self.colors.clear();
        self.alphas.clear();
        self.colors.reserve_exact(right - left);
        self.alphas.reserve_exact(right - left);
        let foreground = 0xff000000 | self.ink;
        for i in left..right {
            let px = (i + scroll) as f32 + phase as f32 / SUBPIXELS as f32;
            let coverage = (played - px).clamp(0., 1.);
            let color = if coverage == 1. {
                accent
            } else if coverage == 0. {
                foreground
            } else {
                blend(self.ink, accent, (coverage * 255.) as u32)
            };
            let edge =
                if scroll_units > 0 { i + 1 } else { count }.min(if row.width - scroll > count {
                    count - i
                } else {
                    count
                });
            let alpha = opacity * (edge as f32 / (6. * self.scale)).min(1.);
            self.colors.push(color);
            self.alphas.push(alpha);
        }
        let height = row.pixels.len() / row.width;
        let first = (self.top as i32 - y0).max(0) as usize;
        let end = (self.bottom as i32 - y0).max(0) as usize;
        for dy in first..end.min(height + usize::from(fraction > 0.)) {
            let dest_y = (y0 + dy as i32) as usize;
            let start = dest_y * self.output.width as usize + self.x + inset;
            let dst = &mut self.output.pixels[start + left..start + right];
            let start = dy * row.width + scroll + left;
            if phase != 0 {
                // 有小数位移时尚未滚到末端，每列右边必有一个可采样像素。
                debug_assert_eq!(fraction, 0.);
                let pixels = &row.pixels[start..start + dst.len() + 1];
                for (((out, pair), &color), &alpha) in dst
                    .iter_mut()
                    .zip(pixels.windows(2))
                    .zip(&self.colors)
                    .zip(&self.alphas)
                {
                    let mask = pair[0] as u32 * (SUBPIXELS - phase) + pair[1] as u32 * phase;
                    if mask != 0 {
                        *out = lerp(*out, color, (mask as f32 * alpha / SUBPIXELS as f32) as u32);
                    }
                }
            } else if fraction == 0. {
                for (((out, &mask), &color), &alpha) in dst
                    .iter_mut()
                    .zip(&row.pixels[start..])
                    .zip(&self.colors)
                    .zip(&self.alphas)
                {
                    if mask != 0 {
                        *out = lerp(*out, color, (mask as f32 * alpha) as u32);
                    }
                }
            } else {
                // 在混合背景前插值相邻两行的覆盖率，首尾以透明像素补齐。
                for (i, out) in dst.iter_mut().enumerate() {
                    let a = if dy == 0 {
                        0.
                    } else {
                        row.pixels[start + i - row.width] as f32
                    };
                    let b = if dy == height {
                        0.
                    } else {
                        row.pixels[start + i] as f32
                    };
                    let coverage = b + (a - b) * fraction;
                    if coverage != 0. {
                        *out = lerp(*out, self.colors[i], (coverage * self.alphas[i]) as u32);
                    }
                }
            }
        }
    }
}

pub(super) fn blend(a: u32, b: u32, t: u32) -> u32 {
    let channel = |shift: u32| {
        ((((a >> shift) & 255) * (255 - t) + ((b >> shift) & 255) * t + 127) / 255) << shift
    };
    0xff000000 | channel(0) | channel(8) | channel(16)
}

// 与 blend 相同地插值预乘 alpha 像素；src 为不透明前景色时即普通 source-over 混合。
pub(super) fn lerp(a: u32, b: u32, t: u32) -> u32 {
    let t = t.min(255);
    let channel = |shift: u32| {
        ((((a >> shift) & 255) * (255 - t) + ((b >> shift) & 255) * t + 127) / 255) << shift
    };
    channel(0) | channel(8) | channel(16) | channel(24)
}

#[cfg(test)]
#[path = "../../tests/unit/ui.lyrics.rs"]
mod tests;
