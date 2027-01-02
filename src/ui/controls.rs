use super::{Action, Color, FillRule, Instant, Painter, Path, Rect};

#[derive(Default)]
pub(super) struct Motion {
    pub(super) frame_time: Option<Instant>,
    target: Option<bool>,
    morph: Option<(Instant, f32)>,
}

impl Motion {
    pub(super) fn active(&self) -> bool {
        self.morph.is_some()
    }

    pub(super) fn playback(&mut self, playing: bool, now: Instant) -> f32 {
        let old = *self.target.get_or_insert(playing);
        let mut value = if old { 1. } else { 0. };
        if let Some((start, from)) = self.morph {
            let t = now.saturating_duration_since(start).as_secs_f32() / 0.18;
            if t >= 1. {
                self.morph = None;
            } else {
                value = from + (value - from) * t * t * (3. - 2. * t);
            }
        }
        if old != playing {
            self.target = Some(playing);
            self.morph = Some((now, value));
        }
        value
    }
}

// 按键使用与外壳一致的上方光源。按下时撤掉投影，反转亮暗形成凹面。
pub(super) fn relief(
    p: &mut Painter<'_>,
    center: (f32, f32),
    radius: f32,
    strength: f32,
    pressed: bool,
) {
    use cpui::{ColorStop, GradientShape};
    let (x, y) = center;
    let black = Color::hex(0);
    let white = Color::hex(0xffffff);
    if !pressed {
        p.circle((x, y + 1.), radius - 0.5, 1., black.alpha(0.24 * strength));
    }
    let face = Rect::new(x - radius, y - radius, radius * 2., radius * 2.);
    p.fill_gradient(
        face,
        radius,
        GradientShape::Linear(if pressed { 0. } else { 180. }),
        &[
            ColorStop::new(white.alpha(0.32 * strength), 0.),
            ColorStop::new(white.alpha(0.13 * strength), 0.12),
            ColorStop::new(white.alpha(0.035 * strength), 0.48),
            ColorStop::new(black.alpha(0.09 * strength), 0.85),
            ColorStop::new(black.alpha(0.23 * strength), 1.),
        ],
    );
    p.circle(center, radius - 0.4, 0.8, white.alpha(0.10 * strength));
}

pub(super) fn icon(p: &mut Painter<'_>, action: Action, morph: f32, color: Color, scale: f32) {
    use std::f32::consts::PI;
    let unit = 16. / 24.;
    let pos = |v: f32| 16. + (v - 12.) * unit;
    if action == Action::Toggle {
        // 两条暂停线相对中心对称，间距取偶数像素，避免分数 DPI 下中心偏移。
        let gap = (unit * scale).round().max(1.) / scale;
        let width = (7. * unit * scale).round() / scale;
        let h = 10. * unit;
        if morph >= 1. {
            for x in [16. - gap - width, 16. + gap] {
                p.rounded(Rect::new(x, 16. - h, width, 2. * h), 2. * unit, color);
            }
            return;
        }
        // 将播放三角沿竖线分开，两半的外轮廓逐渐展开成圆角暂停条。
        let lerp = |a: f32, b: f32| a + (b - a) * morph;
        let mut path = Path::new();
        let left = lerp(-7. * unit, -gap - width);
        let edge = lerp(1. * unit, 0.);
        let right = lerp(11. * unit, gap + width);
        let mid = lerp(6.5 * unit, h);
        let inner = gap * morph;
        let r = 2. * unit;
        let mut part = |a: f32, b: f32, ha: f32, hb: f32, ra: f32, rb: f32| {
            let (x, y) = (16. + a, 16. + b);
            let slope = (hb - ha) / (b - a);
            let rb_y = rb.min(hb);
            path.move_to(x, 16. - ha + ra)
                .quad_to(x, 16. - ha, x + ra, 16. - ha - slope * ra)
                .line_to(y - rb, 16. - hb + slope * rb)
                .quad_to(y, 16. - hb, y, 16. - hb + rb_y)
                .line_to(y, 16. + hb - rb_y)
                .quad_to(y, 16. + hb, y - rb, 16. + hb - slope * rb)
                .line_to(x + ra, 16. + ha + slope * ra)
                .quad_to(x, 16. + ha, x, 16. + ha - ra)
                .close();
        };
        part(left, edge - inner, h, mid, lerp(4. * unit, r), r * morph);
        part(edge + inner, right, mid, lerp(1.7 * unit, h), r * morph, r);
        p.fill_path(&path, FillRule::NonZero, color);
        return;
    }
    let (base, tip, half, rotation, bar) = if action == Action::Previous {
        (19., 9., -6., PI, 2.)
    } else {
        (5., 15., 6., 0., 20.)
    };
    p.rounded(
        Rect::new(pos(bar), pos(3.), 2. * unit, 18. * unit),
        unit,
        color,
    );
    let radius = 3. * unit;
    let angle = (pos(tip) - pos(base)).abs().atan2((half * unit).abs());
    let mut path = Path::new();
    path.arc(
        (pos(base), pos(12. - half)),
        radius,
        rotation - PI,
        rotation - angle,
    )
    .arc((pos(tip), 16.), radius, rotation - angle, rotation + angle)
    .arc(
        (pos(base), pos(12. + half)),
        radius,
        rotation + angle,
        rotation + PI,
    )
    .close();
    p.fill_path(&path, FillRule::NonZero, color);
}
