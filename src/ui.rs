mod lyrics;
use crate::layout::{BackgroundStyle, COVER_LEFT, DragLocks, HANDLE, HANDLE_LEFT, PanelWidth};
use crate::media::{Action, Playback, Update};
use cpui::{App, Bitmap, Color, FillRule, Font, FontWeight, Frame, Painter, Path, Rect, Ui};
use cpui::{Context, Offscreen, Snapshot, TextAntialias};
use std::time::{Duration, Instant};

#[cfg(test)]
const WIDTH: f32 = 240.;
const DEFAULT_PROGRESS: u32 = 0x56e4cb;
const WHITE: Color = Color::hex(0xffffff);
const DARK_INK: u32 = 0x18181b;
const VOLUME_DURATION: Duration = Duration::from_millis(1200);
const FADE: Duration = Duration::from_millis(280);
// 左右内边距、封面、间距和三个控制键。
const COVER_SIZE: f32 = 34.;
const TEXT_HEIGHT: f32 = 36.;
// 歌曲信息和歌词共享同一个垂直居中的文字区。
const TITLE_TOP: f32 = 1.5;
const ARTIST_TOP: f32 = 19.;
const SINGLE_TOP: f32 = 9.;
const BUTTON: f32 = 32.;
const RIGHT_PAD: f32 = 7.;
const GAP: f32 = 24.;
const BACKGROUND: Color = Color::hex(0x353538);

#[derive(Default)]
struct Marquee {
    interval_ms: Option<u32>,
    pixels: u32,
    period: u32,
    last_step: Option<Instant>,
    mask: Option<TitleMask>,
}

impl Marquee {
    fn layout(&mut self, width: f32, available: f32, scale: f32) {
        if width <= available {
            *self = Self::default();
            return;
        }
        // 125% 缩放对应 30 ms。其他 DPI 调整节拍，不在单帧内补走多像素。
        self.interval_ms = Some((37.5 / scale).round().max(15.) as u32);
        let period = ((width + GAP) * scale).round() as u32;
        if self.period != period {
            self.mask = None;
            self.period = period;
        }
        if self.pixels >= self.period {
            self.pixels = 0;
        }
    }
}

// 用黑底白字保留每个颜色通道的 ClearType 覆盖率。只缓存当前曲目的一周期。
struct TitleMask {
    scale: f32,
    height: f32,
    top: usize,
    pixels: Vec<u32>,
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

    #[allow(clippy::too_many_arguments)]
    fn compose(
        &self,
        offset: usize,
        period: usize,
        text_left: f32,
        available: f32,
        base: &Snapshot,
        output: &mut Snapshot,
        ink: u32,
    ) {
        let left = (text_left * self.scale).round() as usize;
        let width = ((text_left + available) * self.scale).round() as usize - left;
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
                    dest[x] = (over_alpha(dst_alpha, alpha * opacity) << 24)
                        | channel(0)
                        | channel(8)
                        | channel(16);
                }
            }
        }
    }
}

#[cfg(test)]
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

fn mix_channel(from: u32, to: u32, coverage: u32) -> u32 {
    let delta = (i64::from(to) - i64::from(from)) * i64::from(coverage);
    let rounded = if delta >= 0 {
        (delta + 32512) / 65025
    } else {
        (delta - 32512) / 65025
    };
    (i64::from(from) + rounded).clamp(0, 255) as u32
}

fn over_alpha(background: u32, coverage: u32) -> u32 {
    ((i64::from(background) * i64::from(65025 - coverage) + 255 * i64::from(coverage) + 32512)
        / 65025) as u32
}

// 在保持逐通道文字覆盖的同时写入不透明前景色，并保留底图像素自身的透明度。
fn blend_text_color(dest: &mut [u32], bg: &[u32], mask: &[u32], ink: u32) {
    for ((out, &color), &mask) in dest.iter_mut().zip(bg).zip(mask) {
        let channel = |shift: u32| {
            let coverage = (mask >> shift) & 255;
            mix_channel((color >> shift) & 255, (ink >> shift) & 255, coverage * 255) << shift
        };
        let coverage = (mask & 255).max((mask >> 8) & 255).max((mask >> 16) & 255);
        let alpha = over_alpha(color >> 24, coverage * 255);
        *out = (alpha << 24) | channel(0) | channel(8) | channel(16);
    }
}

// 静态面板只在内容或交互变化时重绘。滚动帧只把可见字形叠到原始背景上。
pub struct Surface {
    base: Offscreen,
    scale: f32,
    logical_height: f32,
    transparent: bool,
    output: Snapshot,
    line_height: u32,
    line_width: u32,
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

    fn render_at(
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
        let mut retargeted = false;
        if transparent != self.transparent {
            self.base = self.target(transparent).ok()?;
            self.transparent = transparent;
            self.transition = None;
            self.line_width = 0;
            retargeted = true;
        }
        if self.volume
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
            && (visible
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
            self.progress(panel);
        }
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

    // 只改动线段增减的像素。向后跳转时从静态底图恢复，避免残留。
    pub fn progress(&mut self, panel: &Panel) -> Option<[u32; 4]> {
        if panel.volume.is_some() {
            return None;
        }
        let stride = self.output.width;
        let width = (panel.progress * f64::from(stride)).round() as u32;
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
        let theme = panel.theme.unwrap_or(DEFAULT_PROGRESS);
        let color = if panel.light_theme() {
            lyrics::blend(theme, DARK_INK, 96)
        } else {
            theme
        };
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

struct Fade {
    previous: Bitmap,
    start: Instant,
    opacity: f32,
}

const SLIDER_LEFT: f32 = 40.;
const SLIDER_RIGHT_MARGIN: f32 = 46.;

struct Volume {
    dragging: bool,
    percent: u8,
    muted: bool,
    until: Instant,
}

pub struct Panel {
    volume: Option<Volume>,
    pub width: PanelWidth,
    pub moving: bool,
    pub resizing: bool,
    pub locks: DragLocks,
    pub progress_top: bool,
    pub background: BackgroundStyle,
    pub system_light: bool,
    progress: f64,
    theme: Option<u32>,
    pub height: f32,
    pub session: Option<u64>,
    pub clicked: Option<Action>,
    title: String,
    marquee: Marquee,
    artist: String,
    art: Option<(Bitmap, Bitmap)>,
    blurred: Option<Bitmap>,
    fade: Option<Fade>,
    playback: Playback,
    lyrics: Option<Box<lyrics::View>>,
    timeline: Option<crate::media::Timeline>,
    show_lyrics: bool,
    transitioning: bool,
    pub lyrics_dirty: bool,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            volume: None,
            width: PanelWidth::default(),
            moving: false,
            resizing: false,
            locks: DragLocks::default(),
            progress_top: true,
            background: BackgroundStyle::default(),
            system_light: false,
            progress: 0.,
            theme: None,
            height: 0.,
            session: None,
            clicked: None,
            title: String::new(),
            marquee: Marquee::default(),
            artist: String::new(),
            art: None,
            blurred: None,
            fade: None,
            playback: Playback::default(),
            lyrics: None,
            timeline: None,
            show_lyrics: false,
            transitioning: false,
            lyrics_dirty: false,
        }
    }
}

impl Panel {
    fn light_on_dark(&self) -> bool {
        self.background != BackgroundStyle::Transparent || !self.system_light
    }

    fn ink_rgb(&self) -> u32 {
        if self.light_on_dark() {
            0xffffff
        } else {
            DARK_INK
        }
    }

    fn ink(&self) -> Color {
        Color::hex(self.ink_rgb())
    }

    // 只有透明背景跟随 Windows 主题切换前景色；封面渐变和背景模糊
    // 都有压暗或着色底，保持当前浅色前景。
    pub fn light_theme(&self) -> bool {
        self.background == BackgroundStyle::Transparent && self.system_light
    }

    pub fn set_background(&mut self, background: BackgroundStyle) {
        if self.background == background {
            return;
        }
        self.background = background;
        if background != BackgroundStyle::Cover {
            self.fade = None;
        }
        if background != BackgroundStyle::Blur {
            self.blurred = None;
        }
    }

    pub fn set_blur_backdrop(&mut self, backdrop: Option<Bitmap>) {
        self.blurred = backdrop;
    }

    fn backdrop(&self) -> Color {
        match self.background {
            BackgroundStyle::Cover => BACKGROUND,
            BackgroundStyle::Transparent => Color::hex(0x000000).alpha(0.),
            BackgroundStyle::Blur => Color::hex(0x0b1220).alpha(0.52),
        }
    }

    fn cover_left(&self) -> f32 {
        if self.locks.position {
            ((self.height - COVER_SIZE) / 2.).max(0.)
        } else {
            COVER_LEFT
        }
    }

    fn text_left(&self) -> f32 {
        self.cover_left() + COVER_SIZE + 6.
    }

    fn buttons_left(&self) -> f32 {
        self.width.logical() - RIGHT_PAD - BUTTON * 3.
    }

    // 只比较会出现悬停高亮的位置。点击和按下状态仍由 CPUI 处理。
    pub fn hover_target(&self, point: Option<(f32, f32)>) -> Option<usize> {
        let (x, y) = point?;
        if self.showing_volume() || !(0. ..self.height).contains(&y) {
            return None;
        }
        if !self.locks.position && (HANDLE_LEFT..HANDLE_LEFT + HANDLE).contains(&x) {
            return Some(3);
        }
        let x = x - self.buttons_left();
        let y = y - (self.height - BUTTON) / 2.;
        if !(0. ..BUTTON * 3.).contains(&x) || !(0. ..BUTTON).contains(&y) {
            return None;
        }
        let index = (x / BUTTON) as usize;
        self.playback
            .enabled
            .get(index)
            .copied()
            .unwrap_or(false)
            .then_some(index)
    }

    fn text_width(&self) -> f32 {
        self.buttons_left() - self.text_left()
    }
    pub fn apply(&mut self, update: Update) {
        match update {
            Update::Session(session) => {
                if session.is_none() {
                    self.art = None;
                    self.theme = None;
                    self.fade = None;
                }
                *self = Self {
                    session,
                    width: self.width,
                    locks: self.locks,
                    progress_top: self.progress_top,
                    background: self.background,
                    system_light: self.system_light,
                    art: self.art.take(),
                    blurred: self.blurred.take(),
                    theme: self.theme,
                    fade: self.fade.take(),
                    height: self.height,
                    ..Self::default()
                }
            }
            Update::Track(title, artist) => {
                // 同名同歌手也可能是另一张专辑的版本，曲目事件已在媒体线程去重。
                self.marquee = Marquee::default();
                self.progress = 0.;
                self.transitioning = false;
                self.lyrics = None;
                self.timeline = None;
                self.show_lyrics = false;
                self.title = title;
                self.artist = artist;
            }
            Update::Art(art) => {
                let bitmap = |img: image::RgbaImage| {
                    Bitmap::from_rgba(img.width(), img.height(), img.into_raw())
                };
                self.theme = art.theme;
                self.replace_art(bitmap(art.foreground).zip(bitmap(art.background)));
            }
            Update::NoArt => {
                self.theme = None;
                self.replace_art(None);
            }
            Update::Volume { percent, muted } => {
                self.volume = Some(Volume {
                    dragging: false,
                    percent,
                    muted,
                    until: Instant::now() + VOLUME_DURATION,
                })
            }
            Update::Progress(sample) => {
                self.progress = sample.fraction();
                self.timeline = Some(sample);
                if let Some(view) = &mut self.lyrics {
                    self.lyrics_dirty |= view.sync(sample, self.playback.rate_milli);
                }
            }
            Update::Lyrics(sheet) => {
                self.lyrics = sheet.map(|sheet| Box::new(lyrics::View::new(sheet)));
                if let (Some(view), Some(sample)) = (&mut self.lyrics, self.timeline) {
                    view.sync(sample, self.playback.rate_milli);
                }
            }
            Update::Playback(playback) => {
                // 恢复播放时重新锚定最后确认的位置，不把暂停时长计入歌词。
                if playback.playing
                    && !self.playback.playing
                    && let Some(t) = &mut self.timeline
                {
                    t.sampled_at = Instant::now();
                }
                self.playback = playback;
                if let (Some(view), Some(sample)) = (&mut self.lyrics, self.timeline) {
                    view.sync(sample, playback.rate_milli);
                }
            }
        }
    }

    fn replace_art(&mut self, next: Option<(Bitmap, Bitmap)>) {
        if self.art == next {
            return;
        }
        let previous = self.art.take().and_then(|(_, background)| {
            (self.background == BackgroundStyle::Cover).then_some(background)
        });
        if let Some(background) = previous {
            // 连续切歌时仅在打断渐变的那一帧合成当前底图，避免跳到中间歌曲。
            let previous = if let Some(fade) = &self.fade {
                let (w, h) = background.size();
                let pixels: Vec<_> = background
                    .rgba()
                    .iter()
                    .zip(fade.previous.rgba())
                    .map(|(&a, &b)| (a as f32 + (b as f32 - a as f32) * fade.opacity).round() as u8)
                    .collect();
                Bitmap::from_rgba(w, h, pixels).unwrap_or(background)
            } else {
                background
            };
            self.fade = Some(Fade {
                previous,
                start: Instant::now(),
                opacity: 1.,
            });
        } else {
            self.fade = None;
        }
        self.art = next;
    }

    pub fn showing_volume(&self) -> bool {
        self.volume.is_some()
    }

    pub fn sliding(&self) -> bool {
        self.volume.as_ref().is_some_and(|v| v.dragging)
    }

    pub fn slider_hit(&self, x: f32, y: f32) -> bool {
        self.showing_volume()
            && (SLIDER_LEFT - 7. ..=self.width.logical() - SLIDER_RIGHT_MARGIN + 7.).contains(&x)
            && (y - self.height / 2.).abs() <= 11.
    }

    pub fn slide(&mut self, x: f32, dragging: bool) -> Option<u8> {
        let v = self.volume.as_mut()?;
        v.dragging = dragging;
        v.until = Instant::now() + VOLUME_DURATION;
        let span = self.width.logical() - SLIDER_RIGHT_MARGIN - SLIDER_LEFT;
        let percent = ((x - SLIDER_LEFT) * 100. / span).round().clamp(0., 100.) as u8;
        if percent == v.percent {
            return None;
        }
        v.percent = percent;
        Some(percent)
    }

    pub fn has_lyrics(&self) -> bool {
        self.lyrics.is_some()
    }

    pub fn release_render_cache(&mut self) {
        if let Some(v) = &mut self.lyrics {
            v.release();
        }
        self.show_lyrics = false;
        self.transitioning = false;
        self.dismiss_volume();
        self.fade = None;
        self.blurred = None;
        self.marquee.mask = None;
    }

    pub fn dismiss_volume(&mut self) -> bool {
        self.volume.take().is_some()
    }

    pub fn advance(&mut self, now: Instant) -> bool {
        if self
            .volume
            .as_ref()
            .is_some_and(|v| !v.dragging && now >= v.until)
        {
            self.volume = None;
        }
        let Some(fade) = &mut self.fade else {
            return false;
        };
        let t = now.saturating_duration_since(fade.start).as_secs_f32() / FADE.as_secs_f32();
        if t >= 1. {
            self.fade = None;
            return false;
        }
        fade.opacity = 1. - t * t * (3. - 2. * t);
        true
    }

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
        if (self.fade.is_some() || self.transitioning)
            && m.last_step.is_some_and(|last| {
                now.saturating_duration_since(last) < Duration::from_millis(u64::from(ms) * 3 / 4)
            })
        {
            return;
        }
        m.pixels = (m.pixels + 1) % m.period;
        m.last_step = Some(now);
    }

    // 循环衔接时保持滚动节拍，渐变期间共用更快的计时器。
    pub fn next_frame_ms(&self) -> Option<u32> {
        if self.fade.is_some() || self.transitioning {
            return Some(16);
        }
        if let Some(v) = &self.volume {
            if v.dragging {
                return None;
            }
            return Some(
                v.until
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .max(1) as u32,
            );
        }
        if !self.playback.playing {
            return None;
        }
        if self.show_lyrics {
            return self.lyrics.as_ref()?.next;
        }
        self.marquee.interval_ms
    }

    // 在 advance 之前查询，保证封面渐变的最后一帧仍然整窗重绘。
    pub fn scroll_bounds(&self) -> Option<Rect> {
        if (self.transitioning || self.show_lyrics) && self.fade.is_none() && self.volume.is_none()
        {
            return Some(Rect::new(
                self.text_left(),
                0.,
                self.width.logical() - self.text_left(),
                self.height,
            ));
        }
        if self.volume.is_some()
            || self.fade.is_some()
            || self.marquee.interval_ms.is_none()
            || !self.playback.playing
        {
            return None;
        }
        if let Some(mask) = &self.marquee.mask {
            let rows = mask.pixels.len() / self.marquee.period as usize;
            return Some(Rect::new(
                self.text_left(),
                mask.top as f32 / mask.scale,
                self.text_width(),
                rows as f32 / mask.scale,
            ));
        }
        let top = (self.height - TEXT_HEIGHT) / 2.;
        Some(Rect::new(
            self.text_left(),
            top,
            self.text_width(),
            if self.artist.is_empty() {
                TEXT_HEIGHT
            } else {
                21.
            },
        ))
    }

    fn labels(&mut self, ui: &mut Ui<'_>) {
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
}

impl App for Panel {
    fn paint(&mut self, _tag: u32, frame: &mut Frame<'_>, rect: Rect) {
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

    fn ui(&mut self, ui: &mut Ui<'_>) {
        let scale = ui.scale_factor();
        let width = self.width.pixels(scale) as f32 / scale;
        let ink = self.ink();
        let light_on_dark = self.light_on_dark();
        let backdrop = self.backdrop();
        ui.stack()
            .size(width, self.height)
            .bg(backdrop)
            .children(|ui| {
                if self.background == BackgroundStyle::Cover {
                    if let Some((_, background)) = &self.art {
                        ui.image(background).size(width, self.height);
                    }
                    // 新图始终铺满底层，仅淡出旧图，避免两层同时半透明而露出黑底。
                    if let Some(fade) = &self.fade {
                        ui.stack().opacity(fade.opacity).children(|ui| {
                            ui.image(&fade.previous).size(width, self.height);
                        });
                    }
                }
                if self.background == BackgroundStyle::Blur
                    && let Some(backdrop) = &self.blurred
                {
                    ui.image(backdrop).size(width, self.height);
                }
                if let Some(v) = &self.volume {
                    ui.canvas(width, self.height)
                        .paint(|p| volume_indicator(p, width, self.height, v, ink, light_on_dark));
                    return;
                }
                ui.row()
                    .size(width, self.height)
                    .pl(if self.locks.position {
                        self.cover_left()
                    } else {
                        0.
                    })
                    .pr(RIGHT_PAD)
                    .gap(0)
                    .items_center()
                    .children(|ui| {
                        if !self.locks.position {
                            ui.row()
                                .size(COVER_LEFT, self.height)
                                .px(HANDLE_LEFT)
                                .children(|ui| {
                                    ui.canvas(HANDLE, self.height).paint(|p| {
                                        let alpha = if self.moving || p.response().hovered() {
                                            0.70
                                        } else {
                                            0.25
                                        };
                                        let rect = Rect::new(
                                            (HANDLE - 2.) / 2.,
                                            (self.height - 20.) / 2.,
                                            2.,
                                            20.,
                                        );
                                        p.rounded(rect, 1., ink.alpha(alpha));
                                    });
                                });
                        }
                        if let Some((cover, _)) = &self.art {
                            ui.stack()
                                .size(COVER_SIZE, COVER_SIZE)
                                .rounded(4)
                                .overflow_hidden()
                                .children(|ui| {
                                    ui.image(cover).size(COVER_SIZE, COVER_SIZE);
                                });
                        } else {
                            ui.canvas(COVER_SIZE, COVER_SIZE).paint(|p| {
                                p.rounded(
                                    Rect::new(0., 0., COVER_SIZE, COVER_SIZE),
                                    4.,
                                    ink.alpha(0.12),
                                );
                                p.text(Font::ui(20.), (10., 4.), "♫", ink);
                            });
                        }
                        if self.show_lyrics {
                            return;
                        }
                        ui.row()
                            .size(self.text_width() + 6., TEXT_HEIGHT)
                            .pl(6)
                            .children(|ui| {
                                ui.stack()
                                    .size(self.text_width(), TEXT_HEIGHT)
                                    .overflow_hidden()
                                    .children(|ui| {
                                        self.labels(ui);
                                    });
                            });
                        for action in [Action::Previous, Action::Toggle, Action::Next] {
                            let enabled = self.playback.enabled[action as usize];
                            let response = ui.canvas(BUTTON, BUTTON).paint(|p| {
                                let r = p.response();
                                if enabled && r.hovered() {
                                    p.rounded(Rect::new(1., 1., 30., 30.), 5., ink.alpha(0.12));
                                }
                                let color = ink.alpha(if !enabled {
                                    0.35
                                } else if r.pressed() {
                                    0.65
                                } else {
                                    1.
                                });
                                icon(p, action, self.playback.playing, color, scale);
                            });
                            if enabled && response.clicked() {
                                self.clicked = Some(action);
                            }
                        }
                    });
            });
    }
}

fn volume_indicator(
    p: &mut Painter<'_>,
    width: f32,
    height: f32,
    v: &Volume,
    ink: Color,
    light_on_dark: bool,
) {
    use cpui::{LineCap, LineJoin, StrokeStyle};
    let y = height / 2.;
    let accent = Color::hex(0x625cff);
    p.rounded(
        Rect::new(0., 0., width, height),
        0.,
        if light_on_dark {
            Color::hex(0x10172b).alpha(0.62)
        } else {
            Color::hex(0xffffff).alpha(0.82)
        },
    );
    let stroke = StrokeStyle::new(1.6)
        .cap(LineCap::Round)
        .join(LineJoin::Round);
    let mut speaker = Path::new();
    speaker
        .move_to(14., y - 2.5)
        .line_to(17., y - 2.5)
        .line_to(21., y - 6.)
        .line_to(21., y + 6.)
        .line_to(17., y + 2.5)
        .line_to(14., y + 2.5)
        .close();
    if v.muted || v.percent == 0 {
        speaker
            .move_to(24., y - 2.)
            .line_to(28., y + 2.)
            .move_to(28., y - 2.)
            .line_to(24., y + 2.);
    } else {
        speaker.move_to(24., y - 2.4).quad_to(26., y, 24., y + 2.4);
        if v.percent >= 50 {
            speaker.move_to(27., y - 4.5).quad_to(30.5, y, 27., y + 4.5);
        }
    }
    p.stroke_path(&speaker, stroke, ink);
    let (left, right) = (SLIDER_LEFT, width - SLIDER_RIGHT_MARGIN);
    let x = left + (right - left) * f32::from(v.percent) / 100.;
    p.rounded(
        Rect::new(left, y - 2.5, right - left, 5.),
        2.5,
        ink.alpha(0.26),
    );
    if x > left {
        p.rounded(Rect::new(left, y - 2.5, x - left, 5.), 2.5, accent);
    }
    p.rounded(Rect::new(x - 7., y - 7., 14., 14.), 7., accent);
    p.rounded(Rect::new(x - 6., y - 6., 12., 12.), 6., WHITE);
    let font = Font::ui(14.).weight(FontWeight::SEMIBOLD);
    let text = v.percent.to_string();
    p.text(
        font,
        (width - 22. - p.measure(font, &text) / 2., y - 9.),
        &text,
        ink,
    );
}

const TITLE_SIZE: f32 = 14.;
const ARTIST_SIZE: f32 = 12.25;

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

// Lucide 图标采用 24 × 24 坐标系，居中绘制在 32 × 32 按钮内。把填充和 2 单位描边
// 合并成一条外轮廓，避免半透明的禁用图标在描边处重复混色。
fn icon(p: &mut Painter<'_>, action: Action, playing: bool, color: Color, scale: f32) {
    use std::f32::consts::PI;
    const UNIT: f32 = 16. / 24.;
    let pos = |v: f32| 8. + v * UNIT;
    if action == Action::Toggle && playing {
        // 先确定整数像素宽度和间距，避免两根竖线的边缘分别取整后相差一像素。
        let width = (7. * UNIT * scale).round();
        let gap = (2. * UNIT * scale).round().max(1.);
        let left = (16. * scale - width - gap / 2.).round();
        for x in [left, left + width + gap] {
            p.rounded(
                Rect::new(x / scale, pos(2.), width / scale, 20. * UNIT),
                2. * UNIT,
                color,
            );
        }
        return;
    }

    // 三个圆心分别在底边两端和尖端。上一曲将下一曲旋转半圈。
    let (base, tip, half_height, rotation) = match action {
        Action::Toggle => (7., 19., 7., 0.),
        Action::Next => (5., 15., 6., 0.),
        Action::Previous => (19., 9., -6., PI),
    };
    if action != Action::Toggle {
        let left = if action == Action::Previous { 2. } else { 20. };
        p.rounded(
            Rect::new(pos(left), pos(3.), 2. * UNIT, 18. * UNIT),
            UNIT,
            color,
        );
    }

    let radius = 3. * UNIT;
    let angle = (pos(tip) - pos(base))
        .abs()
        .atan2((half_height * UNIT).abs());
    let mut path = Path::new();
    path.arc(
        (pos(base), pos(12. - half_height)),
        radius,
        rotation - PI,
        rotation - angle,
    )
    .arc((pos(tip), 16.), radius, rotation - angle, rotation + angle)
    .arc(
        (pos(base), pos(12. + half_height)),
        radius,
        rotation + angle,
        rotation + PI,
    )
    .close();
    p.fill_path(&path, FillRule::NonZero, color);
}

#[cfg(test)]
mod tests;
