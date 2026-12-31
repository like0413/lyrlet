mod theme;

use image::{
    DynamicImage, GenericImageView, ImageReader, Limits, RgbaImage,
    imageops::{self, FilterType},
};
use std::io::Cursor;

pub const MAX_BYTES: u64 = 4 * 1024 * 1024;

pub struct Cover {
    pub theme: Option<u32>,
    pub foreground: RgbaImage,
    pub background: RgbaImage,
}

// 先取居中视图，再缩放到固定大小。极窄或极宽图片不会生成巨大的中间位图。
fn center_resize(
    source: &DynamicImage,
    width: u32,
    height: u32,
    filter: FilterType,
) -> DynamicImage {
    let (w, h) = source.dimensions();
    let cw = w.min(h * width / height).max(1);
    let ch = h.min(w * height / width).max(1);
    let (x, y) = ((w - cw) / 2, (h - ch) / 2);
    match source {
        DynamicImage::ImageRgb8(rgb) => {
            imageops::resize(&*rgb.view(x, y, cw, ch), width, height, filter).into()
        }
        DynamicImage::ImageRgba8(rgba) => {
            imageops::resize(&*rgba.view(x, y, cw, ch), width, height, filter).into()
        }
        _ => imageops::resize(&*source.view(x, y, cw, ch), width, height, filter).into(),
    }
}

// 先按整数倍降采样到目标的两倍尺寸，再用 Lanczos3 收尾。
// 直接对大图做 Lanczos3 会处理与输出尺寸不成比例的大量采样点。
fn center_thumbnail(source: &DynamicImage, width: u32, height: u32) -> DynamicImage {
    let (w, h) = source.dimensions();
    let cw = w.min(h * width / height).max(1);
    let ch = h.min(w * height / width).max(1);
    let (x, y) = ((w - cw) / 2, (h - ch) / 2);
    match source {
        DynamicImage::ImageRgb8(rgb) => {
            imageops::thumbnail(&*rgb.view(x, y, cw, ch), width, height).into()
        }
        DynamicImage::ImageRgba8(rgba) => {
            imageops::thumbnail(&*rgba.view(x, y, cw, ch), width, height).into()
        }
        _ => imageops::thumbnail(&*source.view(x, y, cw, ch), width, height).into(),
    }
}

// 固定保留足够 200% 缩放使用的小图，窗口变化时由 CPUI 重新采样。
pub fn decode(bytes: &[u8]) -> Option<Cover> {
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let source = reader.decode().ok()?;
    if source.width() <= 1 || source.height() <= 1 {
        return None;
    }
    // 桌面放大 4 倍、屏幕缩放 200% 时，34 个逻辑像素需要 272 像素的封面。
    let side = source.width().min(source.height()).clamp(68, 272);
    let foreground = if source.width().min(source.height()) >= side * 2 {
        center_resize(
            &center_thumbnail(&source, side * 2, side * 2),
            side,
            side,
            FilterType::Lanczos3,
        )
    } else {
        center_resize(&source, side, side, FilterType::Lanczos3)
    }
    .into_rgba8();
    if foreground.pixels().all(|p| p[3] == 0) {
        return None;
    }
    let theme = theme::extract(&source);
    // 512×160 与原 512×256 裁剪后的源图区域一致，但模糊缓冲减少 37.5%。
    let scaled = center_thumbnail(&source, 512, 160);
    // 模糊会分配临时缓冲，先释放解码后的原图。仅对实际输出的两种像素格式做模糊。
    drop(source);
    let mut background = match scaled {
        DynamicImage::ImageRgb8(rgb) => {
            let blurred = imageops::fast_blur(&rgb, 32.);
            RgbaImage::from_fn(480, 96, |x, y| {
                let [r, g, b] = blurred[(x + 16, y + 32)].0;
                image::Rgba([r, g, b, 255])
            })
        }
        other => {
            let blurred = imageops::fast_blur(&other.into_rgba8(), 32.);
            imageops::crop_imm(&blurred, 16, 32, 480, 96).to_image()
        }
    };
    for pixel in background.pixels_mut() {
        for channel in &mut pixel.0[..3] {
            *channel = (u16::from(*channel) * 3 / 5) as u8;
        }
    }
    Some(Cover {
        theme,
        foreground,
        background,
    })
}

#[cfg(test)]
#[path = "../tests/unit/cover.rs"]
mod tests;
