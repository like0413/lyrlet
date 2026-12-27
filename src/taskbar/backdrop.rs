//! 捕获任务栏面板下方的真实屏幕内容，生成“背景模糊”使用的磨砂底图。
//!
//! 面板是任务栏的子窗口，DWM 的亚克力策略不会作用于子窗口。这里在捕获前短暂
//! 隐藏面板，仅对面板覆盖的屏幕区域做模糊和压暗，再作为静态底图继续按需重绘。

use image::{RgbaImage, imageops};
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN},
};

const TINT: [u32; 3] = [0x0b, 0x12, 0x20];
const TINT_ALPHA: u32 = 133;

/// 捕获 `rect` 屏幕区域并向外多取 `pad` 像素，避免模糊采样在面板边缘变暗。
/// 返回与 `rect` 等大的不透明 RGBA 像素。
pub(super) fn capture(rect: RECT, pad: i32, scale: f32) -> Option<RgbaImage> {
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let screen_width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let screen_height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let left = (rect.left - pad).max(0);
    let top = (rect.top - pad).max(0);
    let right = (rect.right + pad).min(screen_width);
    let bottom = (rect.bottom + pad).min(screen_height);
    let capture_width = right - left;
    let capture_height = bottom - top;
    if width <= 0 || height <= 0 || capture_width <= 0 || capture_height <= 0 {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: capture_width,
            biHeight: -capture_height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: 位图、内存 DC 和屏幕 DC 都只在本次同步捕获期间使用，读取范围
    // 严格限制在刚创建的 DIB 内；句柄按 GDI 规则释放。
    unsafe {
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            let _ = DeleteObject(bitmap.into());
            return None;
        }
        let old = SelectObject(dc, bitmap.into());
        let screen = GetDC(None);
        let copied = !screen.is_invalid()
            && BitBlt(
                dc,
                0,
                0,
                capture_width,
                capture_height,
                Some(screen),
                left,
                top,
                SRCCOPY | CAPTUREBLT,
            )
            .is_ok();
        if !screen.is_invalid() {
            ReleaseDC(None, screen);
        }
        let image = if copied && !bits.is_null() {
            let pixels = std::slice::from_raw_parts(
                bits.cast::<u32>(),
                (capture_width * capture_height) as usize,
            );
            let mut image = RgbaImage::new(capture_width as u32, capture_height as u32);
            for (dst, &pixel) in image.pixels_mut().zip(pixels) {
                dst.0 = [
                    ((pixel >> 16) & 255) as u8,
                    ((pixel >> 8) & 255) as u8,
                    (pixel & 255) as u8,
                    255,
                ];
            }
            Some(image)
        } else {
            None
        };
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        let image = image?;
        let blurred = imageops::fast_blur(&image, (12. * scale).max(1.));
        let mut result = imageops::crop_imm(
            &blurred,
            (rect.left - left) as u32,
            (rect.top - top) as u32,
            width as u32,
            height as u32,
        )
        .to_image();
        for pixel in result.pixels_mut() {
            tint(pixel);
        }
        Some(result)
    }
}

fn tint(pixel: &mut image::Rgba<u8>) {
    for (channel, color) in pixel.0[..3].iter_mut().zip(TINT) {
        *channel =
            ((u32::from(*channel) * (255 - TINT_ALPHA) + color * TINT_ALPHA + 127) / 255) as u8;
    }
    pixel.0[3] = 255;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_darkens_background_for_light_foreground() {
        let mut pixel = image::Rgba([255, 255, 255, 255]);
        tint(&mut pixel);
        assert_eq!(pixel.0, [128, 131, 139, 255]);
    }
}
