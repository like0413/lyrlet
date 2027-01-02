mod controls;
mod disc;
mod lyrics;
mod marquee;
use marquee::Marquee;
mod surface;
use crate::layout::{BackgroundStyle, COVER_SIZE, LyricsAlignment, LyricsStyle, PanelWidth};
use crate::media::{Action, Playback, Update};
use cpui::Snapshot;
use cpui::{App, Bitmap, Color, FillRule, Font, FontWeight, Frame, Painter, Path, Rect, Ui};
use std::time::{Duration, Instant};
pub use surface::Surface;

const DEFAULT_PROGRESS: u32 = 0x56e4cb;
const WHITE: Color = Color::hex(0xffffff);
const DARK_INK: u32 = 0x18181b;
const VOLUME_DURATION: Duration = Duration::from_millis(1200);
const FADE: Duration = Duration::from_millis(280);
// 左右内边距、封面、间距和三个控制键。
const TEXT_HEIGHT: f32 = 36.;
// 歌曲信息和歌词共享同一个垂直居中的文字区。
const TITLE_TOP: f32 = 1.5;
const ARTIST_TOP: f32 = 19.;
const SINGLE_TOP: f32 = 9.;
const BUTTON: f32 = 32.;
const RIGHT_PAD: f32 = 7.;
const BACKGROUND: Color = Color::hex(0x353538);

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
    muted: bool,
    pub width: PanelWidth,
    pub moving: bool,
    pub resizing: bool,
    pub capsule: bool,
    pub cover_only: bool,
    pub rotate_cover: bool,
    disc: disc::Disc,
    controls: controls::Motion,
    pub lyrics_style: LyricsStyle,
    pub progress_top: bool,
    pub progress_gradient: bool,
    pub background: BackgroundStyle,
    pub background_transparency: u32,
    pub system_light: bool,
    progress: f64,
    correction_ms: f64,
    theme: Option<u32>,
    pub height: f32,
    pub session: Option<u64>,
    pub clicked: Option<Action>,
    title: String,
    marquee: Marquee,
    artist: String,
    art: Option<(Bitmap, Bitmap)>,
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
            muted: false,
            width: PanelWidth::default(),
            moving: false,
            resizing: false,
            capsule: false,
            cover_only: false,
            rotate_cover: crate::layout::Layout::default().rotate_cover,
            disc: disc::Disc::default(),
            controls: controls::Motion::default(),
            lyrics_style: LyricsStyle::default(),
            progress_top: true,
            progress_gradient: false,
            background: BackgroundStyle::default(),
            background_transparency: crate::layout::Layout::default().background_transparency,
            system_light: false,
            progress: 0.,
            correction_ms: 0.,
            theme: None,
            height: 0.,
            session: None,
            clicked: None,
            title: String::new(),
            marquee: Marquee::default(),
            artist: String::new(),
            art: None,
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
        !self.light_theme()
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

    pub fn light_theme(&self) -> bool {
        self.background != BackgroundStyle::Cover && self.system_light
    }

    fn progress_color(&self) -> u32 {
        let theme = self.theme.unwrap_or(DEFAULT_PROGRESS);
        if self.light_theme() {
            lyrics::blend(theme, DARK_INK, 96)
        } else {
            theme
        }
    }

    pub fn tab_progress(&self) -> Option<(f64, u32)> {
        self.timeline
            .filter(|t| t.duration_ms > 0)
            .map(|_| (self.progress, self.theme.unwrap_or(DEFAULT_PROGRESS)))
    }

    fn progress_pixels(&self, width: u32) -> u32 {
        (self.progress.clamp(0., 1.) * f64::from(width)).round() as u32
    }

    pub fn apply_layout(&mut self, layout: &crate::layout::Layout) {
        self.progress_top = layout.progress_top;
        self.progress_gradient = layout.progress_gradient;
        self.rotate_cover = layout.rotate_cover;
        self.background_transparency = layout.background_transparency;
        self.lyrics_style = layout.lyrics_style;
        self.set_background(layout.background);
    }

    pub fn set_background(&mut self, background: BackgroundStyle) {
        if self.background == background {
            return;
        }
        self.background = background;
        if background != BackgroundStyle::Cover {
            self.fade = None;
        }
    }

    fn backdrop(&self) -> Color {
        match self.background {
            BackgroundStyle::Cover => BACKGROUND,
            BackgroundStyle::Transparent => {
                let color = if self.light_theme() {
                    WHITE
                } else {
                    Color::hex(0)
                };
                color.alpha(1. - self.background_transparency as f32 / 100.)
            }
        }
    }

    fn text_left(&self) -> f32 {
        crate::layout::text_left(self.height)
    }

    fn buttons_left(&self) -> f32 {
        self.width.logical() - RIGHT_PAD - BUTTON * 3.
    }

    // 封面及其周围的留白属于拖动区，指针经过时保持歌词。
    pub fn hover_controls(&self, point: Option<(f32, f32)>) -> bool {
        point.is_some_and(|(x, _)| x >= self.text_left())
    }

    // 只比较会出现悬停高亮的位置。点击和按下状态仍由 CPUI 处理。
    pub fn hover_target(&self, point: Option<(f32, f32)>) -> Option<usize> {
        let (x, y) = point?;
        if self.showing_volume() || !(0. ..self.height).contains(&y) {
            return None;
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
    // 播放器时间轴仍供歌词使用。视觉进度单独校时，避免推送抖动让进度条倒退。
    fn display_ms(&self, sample: crate::media::Timeline, now: Instant) -> f64 {
        let elapsed = now
            .saturating_duration_since(sample.sampled_at)
            .as_secs_f64();
        let elapsed = if self.playback.extrapolate {
            elapsed
        } else {
            elapsed.min(3.)
        };
        let delta = elapsed * self.playback.rate_milli as f64;
        sample.position_ms + delta + self.correction_ms * (1. - delta / 4000.).max(0.)
    }

    pub fn needs_progress_tick(&self, now: Instant) -> bool {
        self.playback.playing
            && self.playback.rate_milli > 0
            && self.volume.is_none()
            && self.progress < 1.
            && (self.capsule || !self.progress_gradient)
            && self.timeline.is_some_and(|s| {
                s.duration_ms > 0
                    && (self.playback.extrapolate
                        || now.saturating_duration_since(s.sampled_at) < Duration::from_secs(3))
            })
    }

    pub fn advance_progress(&mut self, now: Instant) -> bool {
        if !self.playback.playing
            || (!self.playback.extrapolate && self.progress_gradient && !self.capsule)
        {
            return false;
        }
        let Some(mut sample) = self.timeline else {
            return false;
        };
        sample.position_ms = self.display_ms(sample, now);
        let next = sample.fraction();
        if next <= self.progress {
            return false;
        }
        self.progress = next;
        true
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
                    capsule: self.capsule,
                    rotate_cover: self.rotate_cover,
                    lyrics_style: self.lyrics_style,
                    progress_top: self.progress_top,
                    progress_gradient: self.progress_gradient,
                    background: self.background,
                    background_transparency: self.background_transparency,
                    system_light: self.system_light,
                    art: self.art.take(),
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
                self.correction_ms = 0.;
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
            Update::Muted(muted) => {
                self.muted = muted;
                self.dismiss_volume();
            }
            Update::Volume { percent, muted } => {
                self.muted = muted;
                self.volume = Some(Volume {
                    dragging: false,
                    percent,
                    muted,
                    until: Instant::now() + VOLUME_DURATION,
                })
            }
            Update::Progress(sample) => {
                let mut display = sample;
                let mut correction = 0.;
                if self.playback.playing
                    && (self.capsule || !self.progress_gradient)
                    && let Some(old) = self.timeline
                    && old.duration_ms == sample.duration_ms
                    && sample.duration_ms > 0
                    && sample.position_ms > 0.
                    && sample.position_ms < sample.duration_ms as f64
                {
                    let predicted = self.display_ms(old, sample.sampled_at);
                    let error = predicted - sample.position_ms;
                    // 小偏差摊到随后四秒，跳播、归零和结束立即响应。
                    if error.abs() < 1000. {
                        display.position_ms =
                            predicted.max(self.progress * sample.duration_ms as f64);
                        correction = display.position_ms - sample.position_ms;
                    }
                }
                self.correction_ms = correction;
                self.progress = display.fraction();
                self.timeline = Some(sample);
                if let Some(view) = &mut self.lyrics {
                    self.lyrics_dirty |= view.sync(sample, self.playback);
                }
            }
            Update::Lyrics(sheet) => {
                self.lyrics = sheet.map(|sheet| Box::new(lyrics::View::new(sheet)));
                if let (Some(view), Some(sample)) = (&mut self.lyrics, self.timeline) {
                    view.sync(sample, self.playback);
                }
            }
            Update::Playback(playback) => {
                if self.playback.playing != playback.playing
                    || self.playback.rate_milli != playback.rate_milli
                {
                    self.correction_ms = 0.;
                    if let Some(t) = &mut self.timeline {
                        t.position_ms = self.progress * t.duration_ms as f64;
                        t.sampled_at = Instant::now();
                    }
                }
                self.playback = playback;
                if let (Some(view), Some(sample)) = (&mut self.lyrics, self.timeline) {
                    view.sync(sample, playback);
                }
            }
        }
    }

    fn replace_art(&mut self, next: Option<(Bitmap, Bitmap)>) {
        if self.art == next {
            return;
        }
        let previous = self.art.take().and_then(|(_, background)| {
            (self.background == BackgroundStyle::Cover || next.is_some()).then_some(background)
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
        self.disc = disc::Disc::default();
        self.art = next;
    }

    pub fn playing(&self) -> bool {
        self.playback.playing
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
        self.controls = controls::Motion::default();
        self.disc.stop();
        self.show_lyrics = false;
        self.transitioning = false;
        self.dismiss_volume();
        self.fade = None;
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

    pub fn rotating_cover(&self) -> bool {
        self.capsule && self.rotate_cover && self.art.is_some() && self.volume.is_none()
    }

    // 循环衔接时保持滚动节拍，渐变期间共用更快的计时器。
    pub fn next_frame_ms(&self) -> Option<u32> {
        if self.fade.is_some() || self.transitioning || self.controls.active() {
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
            return self.disc.slowing().then_some(30);
        }
        let text = if self.show_lyrics {
            self.lyrics.as_ref().and_then(|view| view.next)
        } else {
            self.marquee.interval_ms
        };
        if self.rotating_cover() {
            // 33 ms 在默认 Windows 时钟上会跨三个节拍，30 ms 通常落在两个节拍内。
            Some(text.unwrap_or(30).min(30))
        } else {
            text
        }
    }

    // 在 advance 之前查询，保证封面渐变的最后一帧仍然整窗重绘。
    pub fn scroll_bounds(&self) -> Option<Rect> {
        if self.controls.active() {
            return None;
        }
        if (self.transitioning || self.show_lyrics) && self.fade.is_none() && self.volume.is_none()
        {
            return Some(Rect::new(
                self.text_left(),
                0.,
                self.width.logical() - self.text_left(),
                self.height,
            ));
        }
        if self.rotating_cover()
            && (self.playback.playing || self.disc.slowing())
            && self.fade.is_none()
            && self.marquee.interval_ms.is_none()
        {
            return Some(self.cover_bounds());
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
}

impl App for Panel {
    fn paint(&mut self, _tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        self.paint_scrolling_title(frame, rect);
    }
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let scale = ui.scale_factor();
        if self.show_lyrics || self.volume.is_some() {
            self.controls = controls::Motion::default();
        }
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
                if let Some(v) = &self.volume {
                    ui.canvas(width, self.height)
                        .paint(|p| volume_indicator(p, width, self.height, v, ink, light_on_dark));
                    return;
                }
                if self.progress_gradient && !self.capsule {
                    let filled = self.progress_pixels(self.width.pixels(scale) as u32);
                    if filled > 0 {
                        let color = Color::hex(self.progress_color());
                        ui.stack()
                            .size(filled as f32 / scale, self.height)
                            .bg_gradient(cpui::Gradient::linear(
                                90.,
                                color.alpha(0.),
                                color.alpha(0.4),
                            ))
                            .children(|_| {});
                    }
                }
                ui.row()
                    .size(width, self.height)
                    .pl(self.cover_bounds().x)
                    .pr(RIGHT_PAD)
                    .gap(0)
                    .items_center()
                    .children(|ui| {
                        let cover_radius = if self.capsule { COVER_SIZE / 2. } else { 4. };
                        if let Some((cover, _)) = &self.art {
                            ui.stack()
                                .size(COVER_SIZE, COVER_SIZE)
                                .rounded(cover_radius)
                                .overflow_hidden()
                                .children(|ui| {
                                    if !self.rotating_cover() {
                                        ui.image(cover).size(COVER_SIZE, COVER_SIZE);
                                    }
                                });
                        } else {
                            ui.canvas(COVER_SIZE, COVER_SIZE).paint(|p| {
                                p.rounded(
                                    Rect::new(0., 0., COVER_SIZE, COVER_SIZE),
                                    cover_radius,
                                    ink.alpha(0.12),
                                );
                                p.text(Font::ui(20.), (10., 4.), "♫", ink);
                            });
                        }
                        if self.cover_only || self.show_lyrics {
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
                        let now = self.controls.frame_time.unwrap_or_else(Instant::now);
                        let morph = self.controls.playback(self.playback.playing, now);
                        for action in [Action::Previous, Action::Toggle, Action::Next] {
                            let enabled = self.playback.enabled[action as usize];
                            let response = ui.canvas(BUTTON, BUTTON).paint(|p| {
                                let r = p.response();

                                if self.capsule {
                                    let primary = action == Action::Toggle;
                                    let strength = if !enabled {
                                        0.32
                                    } else if r.hovered() {
                                        1.2
                                    } else if primary {
                                        1.
                                    } else {
                                        0.72
                                    };
                                    controls::relief(
                                        p,
                                        (16., 16.),
                                        if primary { 14.5 } else { 13. },
                                        strength,
                                        enabled && r.pressed(),
                                    );
                                } else if enabled && r.hovered() {
                                    p.rounded(Rect::new(1., 1., 30., 30.), 5., ink.alpha(0.12));
                                }
                                let color = ink.alpha(if !enabled {
                                    0.35
                                } else if r.pressed() {
                                    0.65
                                } else {
                                    1.
                                });
                                controls::icon(p, action, morph, color, scale);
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
            Color::hex(0).alpha(0.62)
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

#[cfg(test)]
#[path = "../tests/unit/ui.rs"]
mod tests;
