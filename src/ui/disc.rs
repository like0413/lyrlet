//! 胶囊封面独立合成，旋转时始终采样原图，避免逐帧旋转导致的模糊。
use super::{COVER_SIZE, Panel, Rect, Snapshot, lyrics};
use std::time::Instant;

#[derive(Default)]
pub(super) struct Disc {
    last: Option<Instant>,
    braking: Option<Instant>,
    seconds: f64,
    pixels: Vec<u32>,
    side: usize,
}

impl Panel {
    pub(super) fn cover_bounds(&self) -> Rect {
        Rect::new(
            if self.cover_only {
                (self.height - COVER_SIZE) * 0.5
            } else {
                crate::layout::cover_left(self.height)
            },
            (self.height - COVER_SIZE) * 0.5,
            COVER_SIZE,
            COVER_SIZE,
        )
    }

    pub fn include_cover(&self, rect: Rect) -> Rect {
        if !self.rotating_cover() {
            return rect;
        }
        let cover = self.cover_bounds();
        if rect.w <= 0. {
            return cover;
        }
        let x = rect.x.min(cover.x);
        let y = rect.y.min(cover.y);
        Rect::new(
            x,
            y,
            (rect.x + rect.w).max(cover.x + cover.w) - x,
            (rect.y + rect.h).max(cover.y + cover.h) - y,
        )
    }

    pub(super) fn paint_disc(
        &mut self,
        now: Instant,
        scale: f32,
        base: &Snapshot,
        output: &mut Snapshot,
    ) {
        if !self.rotating_cover() {
            self.disc.stop();
            return;
        }
        let bounds = self.cover_bounds();
        let cover = &self.art.as_ref().unwrap().0;
        let disc = &mut self.disc;
        disc.advance(now, self.playback.playing);
        let diameter = COVER_SIZE * scale;
        let side = (diameter * 1.5).ceil().min(cover.size().0 as f32) as usize;
        if disc.side != side {
            // 大图先低通缩小，保留额外采样精度，减轻细纹旋转时的闪烁。
            let (w, h) = cover.size();
            let image =
                image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(w, h, cover.rgba()).unwrap();
            let image = image::imageops::resize(
                &image,
                side as u32,
                side as u32,
                image::imageops::FilterType::Triangle,
            );
            disc.pixels = image
                .pixels()
                .map(|p| u32::from_be_bytes([p[3], p[0], p[1], p[2]]))
                .collect();
            disc.side = side;
        }
        let (sin, cos) = (disc.seconds as f32 * std::f32::consts::TAU / 20.).sin_cos();
        let radius = diameter * 0.5;
        let cx = bounds.x * scale + radius;
        let cy = bounds.y * scale + radius;
        let ratio = side as f32 / diameter;
        let mid = (side as f32 - 1.) * 0.5;
        for y in (cy - radius).floor() as u32..output.height.min((cy + radius).ceil() as u32) {
            let dy = y as f32 + 0.5 - cy;
            for x in (cx - radius).floor() as u32..output.width.min((cx + radius).ceil() as u32) {
                let dx = x as f32 + 0.5 - cx;
                let d2 = dx * dx + dy * dy;
                if d2 >= (radius + 0.5).powi(2) {
                    continue;
                }
                let u = (mid + (cos * dx + sin * dy) * ratio).clamp(0., mid * 2.);
                let v = (mid + (cos * dy - sin * dx) * ratio).clamp(0., mid * 2.);
                let color = disc.sample(u, v);
                let alpha = color >> 24;
                let out = &mut output.pixels[(y * output.width + x) as usize];
                *out = if alpha == 255 && d2 <= (radius - 0.5).powi(2) {
                    color
                } else {
                    let coverage = (radius + 0.5 - d2.sqrt()).min(1.);
                    let bg = base.pixels[(y * base.width + x) as usize];
                    lyrics::lerp(
                        bg,
                        color | 0xff000000,
                        (coverage * alpha as f32).round() as u32,
                    )
                };
            }
        }
    }
}

impl Disc {
    pub(super) fn stop(&mut self) {
        self.last = None;
        self.braking = None;
    }

    pub(super) fn slowing(&self) -> bool {
        self.braking.is_some()
    }

    fn advance(&mut self, now: Instant, playing: bool) {
        if playing {
            self.braking = None;
            if let Some(last) = self.last.replace(now) {
                self.seconds =
                    (self.seconds + now.saturating_duration_since(last).as_secs_f64()) % 20.;
            }
        } else if let Some(last) = self.last {
            let start = *self.braking.get_or_insert(now);
            // 对线性降速积分，掉帧不会改变最终停下的角度。
            const BRAKE: f64 = 0.6;
            let elapsed =
                |at: Instant| at.saturating_duration_since(start).as_secs_f64().min(BRAKE);
            let distance = |t: f64| t - t * t / (2. * BRAKE);
            self.seconds = (self.seconds + distance(elapsed(now)) - distance(elapsed(last))) % 20.;
            self.last = Some(now);
            if elapsed(now) >= BRAKE {
                self.stop();
            }
        }
    }

    fn sample(&self, u: f32, v: f32) -> u32 {
        let x = u as usize;
        let y = v as usize;
        let tx = ((u - x as f32) * 256.) as u32;
        let ty = ((v - y as f32) * 256.) as u32;
        // 每次并行插值两个 8 位通道。
        let mix = |a: u32, b: u32, t: u32| {
            let pair = |a: u32, b: u32| {
                (((a & 0xff00ff) * (256 - t) + (b & 0xff00ff) * t + 0x800080) >> 8) & 0xff00ff
            };
            pair(a, b) | (pair(a >> 8, b >> 8) << 8)
        };
        let row = |y: usize| {
            let start = y * self.side;
            mix(
                self.pixels[start + x],
                self.pixels[start + (x + 1).min(self.side - 1)],
                tx,
            )
        };
        mix(row(y), row((y + 1).min(self.side - 1)), ty)
    }
}
