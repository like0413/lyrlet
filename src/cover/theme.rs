use image::GenericImageView;
use std::sync::LazyLock;

// 按 OKLCH 色相匹配 500 色阶，避免深色封面的进度线过暗。
const PALETTE: [u32; 14] = [
    0xef4444, 0xf97316, 0xf59e0b, 0xeab308, 0x84cc16, 0x22c55e, 0x10b981, 0x14b8a6, 0x06b6d4,
    0x0ea5e9, 0x3b82f6, 0x6366f1, 0x8b5cf6, 0xec4899,
];

static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let v = i as f32 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
});

// sRGB → OKLab，只需要色度平面的两个分量。
fn chromaticity(r: u8, g: u8, b: u8) -> (f32, f32) {
    let [r, g, b] = [r, g, b].map(|v| LINEAR[v as usize]);
    let l = (0.41222146 * r + 0.53633255 * g + 0.051445995 * b).cbrt();
    let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
    let s = (0.08830246 * r + 0.28171885 * g + 0.6299787 * b).cbrt();
    (
        1.9779985 * l - 2.4285922 * m + 0.4505937 * s,
        0.025904037 * l + 0.78277177 * m - 0.80867577 * s,
    )
}

static HUES: LazyLock<[(f32, f32); PALETTE.len()]> = LazyLock::new(|| {
    PALETTE.map(|rgb| {
        let [_, r, g, b] = rgb.to_be_bytes();
        let (a, b) = chromaticity(r, g, b);
        let c = a.hypot(b);
        (a / c, b / c)
    })
});

// 在未模糊、未压暗的原图上均匀取样。相同色相的明暗变化计入同一组。
pub(super) fn extract(source: &image::DynamicImage) -> Option<u32> {
    let mut strong = [0u32; PALETTE.len()];
    let mut muted = [0u32; PALETTE.len()];
    let step_x = source.width().div_ceil(68);
    let step_y = source.height().div_ceil(68);
    for y in (step_y / 2..source.height()).step_by(step_y as usize) {
        for x in (step_x / 2..source.width()).step_by(step_x as usize) {
            let [r, g, b, alpha] = source.get_pixel(x, y).0;
            if alpha < 125 || r.min(g).min(b) > 250 {
                continue;
            }
            let (a, b) = chromaticity(r, g, b);
            let c2 = a * a + b * b;
            if c2 < 0.01 * 0.01 {
                continue;
            }
            // 和单位色相向量点积最大即环形夹角最小。
            let mut nearest = 0;
            let mut best = f32::NEG_INFINITY;
            for (i, &(u, v)) in HUES.iter().enumerate() {
                let score = a * u + b * v;
                if score > best {
                    best = score;
                    nearest = i;
                }
            }
            if c2 >= 0.05 * 0.05 {
                strong[nearest] += 1;
            } else {
                muted[nearest] += 1;
            }
        }
    }
    // 主色彩度不足时优先采用鲜艳点缀，最后才保留近灰封面的冷暖倾向。
    let counts = if strong.iter().any(|&n| n > 0) {
        strong
    } else {
        muted
    };
    counts
        .iter()
        .enumerate()
        .filter(|&(_, n)| *n > 0)
        .max_by_key(|&(_, n)| *n)
        .map(|(i, _)| PALETTE[i])
}

#[cfg(test)]
#[path = "../../tests/unit/cover.theme.rs"]
mod tests;
