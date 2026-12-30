use crate::layout::Clip;
use cpui::Snapshot;
use windows::{
    Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*},
    core::{Error, Result},
};

// 复用最大面板宽度的位图。CPUI 原图保持不变，进度条和滚动帧不会重复叠加透明度。
pub(super) struct Layer {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    stride: usize,
    height: usize,
}

impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

impl Layer {
    pub fn new(width: i32, height: i32) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: 自上而下的 32 位 DIB，每行恰好 width 个像素，始终由窗口线程独占。
        unsafe {
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                let error = Error::from_thread();
                let _ = DeleteObject(bitmap.into());
                return Err(error);
            }
            let old = SelectObject(dc, bitmap.into());
            if old.is_invalid() {
                let error = Error::from_thread();
                let _ = DeleteDC(dc);
                let _ = DeleteObject(bitmap.into());
                return Err(error);
            }
            Ok(Self {
                dc,
                bitmap,
                old,
                bits: bits.cast(),
                stride: width as usize,
                height: height as usize,
            })
        }
    }

    pub fn present(
        &mut self,
        hwnd: HWND,
        frame: &Snapshot,
        clip: Clip,
        dirty: Option<RECT>,
        transparent: bool,
        offset: Option<POINT>,
    ) -> Result<()> {
        let size = SIZE {
            cx: frame.width as i32,
            cy: frame.height as i32,
        };
        let full = RECT {
            left: 0,
            top: 0,
            right: size.cx,
            bottom: size.cy,
        };
        let dirty = dirty.filter(|_| offset.is_none());
        let mut area = dirty.unwrap_or(full);
        if dirty.is_some() {
            area.left = area.left.max(clip.left);
            area.right = area.right.min(clip.right);
        }
        area.left = area.left.max(0);
        area.top = area.top.max(0);
        area.right = area.right.min(size.cx);
        area.bottom = area.bottom.min(size.cy);
        if area.right <= area.left || area.bottom <= area.top {
            return Ok(());
        }
        let width = frame.width as usize;
        assert!(width <= self.stride && frame.height as usize <= self.height);
        // SAFETY: 位图在 Layer 生命周期内有效，写入范围已限制在画布内。
        let dest = unsafe { std::slice::from_raw_parts_mut(self.bits, self.stride * self.height) };
        let radius = (size.cy as f32 / 8.).min((clip.right - clip.left) as f32 / 2.);
        for y in area.top..area.bottom {
            let src = &frame.pixels[y as usize * width..][..width];
            let row = &mut dest[y as usize * self.stride..][..width];
            let dy = y.min(size.cy - 1 - y);
            // 仅在角落做覆盖率运算，整帧和局部更新共用同一条不透明像素复制路径。
            let inset = if (dy as f32) < radius {
                radius.ceil() as i32
            } else {
                0
            };
            let left =
                (clip.left + if clip.square_left { 0 } else { inset }).clamp(area.left, area.right);
            let right = (clip.right - inset).clamp(left, area.right);
            let middle = left as usize..right as usize;
            for (pixel, &color) in row[middle.clone()].iter_mut().zip(&src[middle]) {
                // 完全透明的区域保留 1/255 的 alpha，分层窗口仍能命中整个面板，
                // 这样透明背景上的拖动、悬停和滚轮不会被交给任务栏。
                *pixel = if transparent {
                    color | 0x01000000
                } else {
                    color | 0xff000000
                };
            }
            for x in (area.left..left).chain(right..area.right) {
                row[x as usize] = if transparent {
                    shade_alpha(src[x as usize], x, dy, clip, radius)
                } else {
                    shade(src[x as usize], x, dy, clip, radius)
                };
            }
        }

        if let Some(offset) = offset {
            slide_pixels(dest, self.stride, width, frame.height as usize, offset);
        }
        self.submit(hwnd, size, dirty.map(|_| area))
    }

    pub(super) fn present_tab(&mut self, hwnd: HWND, size: SIZE, tab: RECT) -> Result<()> {
        assert!(size.cx as usize <= self.stride && size.cy as usize <= self.height);
        // 分层窗口中 alpha 为零的区域不接收鼠标。
        let dest = unsafe { std::slice::from_raw_parts_mut(self.bits, self.stride * self.height) };
        dest.fill(0);
        for y in tab.top..tab.bottom {
            let row = &mut dest[y as usize * self.stride..][..size.cx as usize];
            row[tab.left as usize..tab.right as usize].fill(0xe0467196);
        }
        self.submit(hwnd, size, None)
    }

    fn submit(&self, hwnd: HWND, size: SIZE, dirty: Option<RECT>) -> Result<()> {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let origin = POINT::default();
        let info = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            hdcSrc: self.dc,
            pptSrc: &origin,
            psize: &size,
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: if let Some(area) = &dirty {
                area
            } else {
                std::ptr::null()
            },
            ..Default::default()
        };
        // SAFETY: 所有指针在同步提交结束前保持有效，窗口位置由任务栏布局控制。
        unsafe { UpdateLayeredWindowIndirect(hwnd, &info).ok() }
    }
}

// 在固定窗口内移动预乘像素，屏幕外的部分裁掉，避免滑入相邻显示器。
fn slide_pixels(pixels: &mut [u32], stride: usize, width: usize, height: usize, offset: POINT) {
    let pixels = &mut pixels[..height * stride];
    if offset.y != 0 {
        let n = offset.y.unsigned_abs() as usize * stride;
        let end = pixels.len() - n;
        if offset.y < 0 {
            pixels.copy_within(n.., 0);
            pixels[end..].fill(0);
        } else {
            pixels.copy_within(..end, n);
            pixels[..n].fill(0);
        }
    } else if offset.x != 0 {
        let n = offset.x.unsigned_abs() as usize;
        for row in pixels.chunks_exact_mut(stride) {
            if offset.x < 0 {
                row.copy_within(n..width, 0);
                row[width - n..width].fill(0);
            } else {
                row.copy_within(..width - n, n);
                row[..n].fill(0);
            }
        }
    }
}

// 预乘 alpha 的像素同样需要圆角覆盖率，分别缩放透明度和已预乘的颜色通道。
fn shade_alpha(color: u32, x: i32, dy: i32, clip: Clip, radius: f32) -> u32 {
    let coverage = corner_coverage(x, dy, clip, radius);
    if coverage == 255 {
        color
    } else if coverage == 0 {
        0
    } else {
        let scale = |value: u32| (value * coverage + 127) / 255;
        let channel = |shift: u32| scale((color >> shift) & 255) << shift;
        channel(0) | channel(8) | channel(16) | channel(24)
    }
}

fn corner_coverage(x: i32, dy: i32, clip: Clip, radius: f32) -> u32 {
    if x < clip.left || x >= clip.right {
        return 0;
    }
    let mut dx = clip.right - 1 - x;
    if !clip.square_left {
        dx = dx.min(x - clip.left);
    }
    if dx as f32 >= radius || dy as f32 >= radius {
        return 255;
    }
    let a = radius - dx as f32 - 0.5;
    let b = radius - dy as f32 - 0.5;
    ((radius + 0.5 - (a * a + b * b).sqrt()).clamp(0., 1.) * 255.).round() as u32
}

// 像素中心到圆弧的有符号距离给出一像素宽的覆盖率过渡，输出预乘 BGRA。
fn shade(color: u32, x: i32, dy: i32, clip: Clip, radius: f32) -> u32 {
    let alpha = corner_coverage(x, dy, clip, radius);
    if alpha == 255 {
        return color | 0xff000000;
    }
    if alpha == 0 {
        return 0;
    }
    let channel = |shift: u32| ((((color >> shift) & 255) * alpha + 127) / 255) << shift;
    (alpha << 24) | channel(16) | channel(8) | channel(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slides_clip_without_copying_padding() {
        for (x, y, expected) in [
            (-1, 0, [2, 3, 0, 4, 6, 7, 0, 8]),
            (1, 0, [0, 1, 2, 4, 0, 5, 6, 8]),
            (0, -1, [5, 6, 7, 8, 0, 0, 0, 0]),
            (0, 1, [0, 0, 0, 0, 1, 2, 3, 4]),
        ] {
            let mut pixels = [1, 2, 3, 4, 5, 6, 7, 8];
            slide_pixels(&mut pixels, 4, 3, 2, POINT { x, y });
            assert_eq!(pixels, expected);
        }
    }

    #[test]
    fn corners_are_premultiplied_and_clipped() {
        let clip = Clip {
            left: 0,
            right: 300,
            square_left: true,
        };
        let white = 0xffffffff;
        for radius in [5., 6., 7.5, 9., 12.] {
            assert_eq!(shade(white, 0, 0, clip, radius), white);
            assert_eq!(shade(white, 299, 0, clip, radius), 0);
            let clipped = Clip {
                left: 12,
                right: 240,
                square_left: false,
            };
            assert_eq!(shade(white, 11, 20, clipped, radius), 0);
            assert_eq!(shade(white, 240, 20, clipped, radius), 0);
            assert_eq!(shade(white, 12, 0, clipped, radius), 0);
            assert!((0..14).any(|x| {
                let pixel = shade(white, 12 + x, 0, clipped, radius);
                assert_eq!(pixel, shade(white, 239 - x, 0, clipped, radius));
                assert_eq!(pixel, (pixel >> 24) * 0x01010101);
                pixel != white && pixel != 0
            }));
        }
    }

    #[test]
    fn transparent_corners_scale_premultiplied_channels_and_alpha() {
        let clip = Clip {
            left: 12,
            right: 300,
            square_left: false,
        };
        let semi = 0x80808080;
        assert_eq!(shade_alpha(semi, 150, 30, clip, 9.), semi);
        assert_eq!(shade_alpha(semi, 11, 30, clip, 9.), 0);
        assert_eq!(shade_alpha(0, 150, 0, clip, 9.), 0);
        let corner = shade_alpha(semi, 17, 0, clip, 9.);
        assert_ne!(corner, 0);
        assert_ne!(corner, semi);
        let alpha = corner >> 24;
        assert!(alpha < semi >> 24);
        for shift in [0, 8, 16] {
            let channel = (corner >> shift) & 255;
            assert!(channel <= alpha);
            assert!(channel.abs_diff(alpha) <= 1);
        }
        assert_eq!(shade_alpha(0x01000000, 150, 30, clip, 9.), 0x01000000);
    }
}
