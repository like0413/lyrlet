use crate::layout::Clip;
use cpui::Snapshot;
use windows::{
    Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*},
    core::{Error, Result},
};

use super::tab::{Colors, Edge};

// 动画和静止时共用像素边界，滑动结束时细条不会闪回单色。
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Tab {
    pub(super) rect: RECT,
    fill: RECT,
    colors: Colors,
}

impl Tab {
    pub(super) fn new(rect: RECT, fraction: f64, colors: Colors) -> Self {
        let mut fill = rect;
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let pixels = (fraction.clamp(0., 1.) * f64::from(width.max(height))).round() as i32;
        if width >= height {
            fill.right = rect.left + pixels;
        } else {
            fill.top = rect.bottom - pixels;
        }
        Self { rect, fill, colors }
    }

    fn pixel(&self, x: i32, y: i32) -> u32 {
        if x < self.fill.right && y >= self.fill.top {
            self.colors.played
        } else {
            self.colors.track
        }
    }
}

pub(super) enum Transition {
    Edge(EdgeTransition),
    Fold(i32),
}

pub(super) struct EdgeTransition {
    pub offset: POINT,
    pub tab: Tab,
    pub visible: f32,
}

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

    // 一次读取细条内侧相邻的单行或单列。只返回七个均匀分布的采样点。
    pub(super) fn sample_strip(&mut self, hwnd: HWND, x: i32, y: i32) -> Option<[u32; 7]> {
        let (w, h) = (self.stride as i32, self.height as i32);
        let mut pt = POINT { x, y };
        // SAFETY: 窗口线程独占采样 DIB，刷新 GDI 队列后读取，桌面 DC 在本次调用内释放。
        unsafe {
            ClientToScreen(hwnd, &mut pt).ok().ok()?;
            let screen = GetDC(None);
            if screen.is_invalid() {
                return None;
            }
            let copied = BitBlt(self.dc, 0, 0, w, h, Some(screen), pt.x, pt.y, SRCCOPY);
            ReleaseDC(None, screen);
            copied.ok()?;
            GdiFlush().ok().ok()?;
            let len = self.stride * self.height;
            Some(std::array::from_fn(|i| {
                *self.bits.add((2 * i + 1) * len / 14)
            }))
        }
    }

    pub fn present(
        &mut self,
        hwnd: HWND,
        frame: &Snapshot,
        clip: Clip,
        dirty: Option<RECT>,
        transparent: bool,
        transition: Option<Transition>,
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
        let dirty = dirty.filter(|_| transition.is_none());
        let inset_x = match transition {
            Some(Transition::Fold(x)) => x as usize,
            _ => 0,
        };
        let mut area = dirty.unwrap_or(full);
        if dirty.is_some() {
            area.left = area.left.max(clip.left);
            area.right = area.right.min(clip.right);
        }
        area.left = area.left.max(0);
        area.top = area.top.max(0);
        area.right = area.right.min(size.cx - inset_x as i32);
        area.bottom = area.bottom.min(size.cy);
        if area.right <= area.left || area.bottom <= area.top {
            return Ok(());
        }
        let width = frame.width as usize;
        assert!(width <= self.stride && frame.height as usize <= self.height);
        // SAFETY: 位图在 Layer 生命周期内有效，写入范围已限制在画布内。
        let dest = unsafe { std::slice::from_raw_parts_mut(self.bits, self.stride * self.height) };
        let radius = (size.cy as f32 * if clip.capsule { 0.5 } else { 0.125 })
            .min((clip.right - clip.left) as f32 / 2.);
        let glow_depth = if clip.highlight {
            (size.cy / 12).max(3)
        } else {
            0
        };
        for y in area.top..area.bottom {
            let src = &frame.pixels[y as usize * width..][..width];
            let row = &mut dest[y as usize * self.stride..][..width];
            // 居中收缩时直接写入偏移后的像素，留白区域透明且不命中鼠标。
            let (margin, row) = row.split_at_mut(inset_x);
            margin.fill(0);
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
            if clip.capsule && radius > 0. {
                // 直边每行只计算一次光照，圆弧复用抗锯齿的距离，折叠成圆形时也连续。
                let light = (size.cy as f32 * 0.5 - y as f32 - 0.5) / (size.cy as f32 * 0.5);
                let strength = capsule_light(dy as f32 + 0.5, light, radius);
                if strength != 0 {
                    for pixel in &mut row[left as usize..right as usize] {
                        *pixel = tint(*pixel, strength);
                    }
                }
                for x in (area.left..left).chain(right..area.right) {
                    let depth = edge_depth(x, dy, clip, radius);
                    let color = src[x as usize] | if transparent { 0 } else { 0xff000000 };
                    let pixel = apply_coverage(color, coverage(depth));
                    row[x as usize] = tint(pixel, capsule_light(depth, light, radius));
                }
            } else {
                for x in (area.left..left).chain(right..area.right) {
                    row[x as usize] = if transparent {
                        shade_alpha(src[x as usize], x, dy, clip, radius)
                    } else {
                        shade(src[x as usize], x, dy, clip, radius)
                    };
                }
            }
            // 用完整面板坐标计算光斑，局部更新时亮度和位置保持一致。
            if y < glow_depth {
                let span = (clip.right - clip.left) as f32;
                let vertical = 22. * (1. - y as f32 / glow_depth as f32).powi(2);
                for x in left..right {
                    let u = ((x - clip.left) as f32 + 0.5) / span;
                    let strength = glow(u, vertical);
                    if strength > 0 {
                        row[x as usize] = highlight(row[x as usize], strength);
                    }
                }
            }
        }

        if let Some(Transition::Edge(slide)) = transition {
            slide_pixels(
                dest,
                self.stride,
                width,
                frame.height as usize,
                slide.offset,
            );
            blend_tab(dest, self.stride, size, &slide);
        }
        self.submit(hwnd, size, dirty.map(|_| area))
    }

    pub(super) fn present_tab(
        &mut self,
        hwnd: HWND,
        size: SIZE,
        tab: Tab,
        partial: bool,
    ) -> Result<()> {
        assert!(size.cx as usize <= self.stride && size.cy as usize <= self.height);
        // 分层窗口中 alpha 为零的区域不接收鼠标。
        let dest = unsafe { std::slice::from_raw_parts_mut(self.bits, self.stride * self.height) };
        if !partial {
            dest.fill(0);
        }
        let rect = tab.rect;
        for y in rect.top..rect.bottom {
            let row = &mut dest[y as usize * self.stride..][..size.cx as usize];
            for x in rect.left..rect.right {
                row[x as usize] = tab.pixel(x, y);
            }
        }
        self.submit(hwnd, size, partial.then_some(rect))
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

// 仅混合滑动后仍可见的像素和细条，使用预乘颜色，避免半透明背景出现黑边。
fn blend_tab(pixels: &mut [u32], stride: usize, size: SIZE, slide: &EdgeTransition) {
    let t = (slide.visible / 0.8).clamp(0., 1.);
    let amount = (255. * t * t * (3. - 2. * t)).round() as u32;
    if amount == 255 {
        return;
    }
    let tab = slide.tab.rect;
    let left = slide.offset.x.max(0).min(tab.left);
    let right = (size.cx + slide.offset.x.min(0)).max(tab.right);
    let top = slide.offset.y.max(0).min(tab.top);
    let bottom = (size.cy + slide.offset.y.min(0)).max(tab.bottom);
    for y in top..bottom {
        let row = &mut pixels[y as usize * stride..];
        for x in left..right {
            let dst = &mut row[x as usize];
            let target = if (tab.top..tab.bottom).contains(&y) && (tab.left..tab.right).contains(&x)
            {
                slide.tab.pixel(x, y)
            } else {
                0
            };
            let channel = |shift: u32| {
                ((((*dst >> shift) & 255) * amount
                    + ((target >> shift) & 255) * (255 - amount)
                    + 127)
                    / 255)
                    << shift
            };
            *dst = channel(0) | channel(8) | channel(16) | channel(24);
        }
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
    apply_coverage(color, coverage(edge_depth(x, dy, clip, radius)))
}

fn apply_coverage(color: u32, coverage: u32) -> u32 {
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

// 上缘偏左的一小片柔光，横向和纵向均平滑衰减，保留原始透明度。
fn glow(u: f32, vertical: f32) -> u32 {
    let dx = (u - 0.42) / 0.34;
    (vertical * (1. - dx * dx).max(0.).powi(2)).round() as u32
}

fn highlight(pixel: u32, strength: u32) -> u32 {
    let alpha = pixel >> 24;
    let channel = |shift: u32| {
        let c = (pixel >> shift) & 255;
        (c + (alpha.saturating_sub(c) * strength + 127) / 255) << shift
    };
    alpha << 24 | channel(0) | channel(8) | channel(16)
}

// 窄亮边叠加较宽的漫反射，底缘向内渐暗。光照范围随 DPI 缩放。
fn capsule_light(depth: f32, light: f32, radius: f32) -> i32 {
    if depth >= radius * 0.38 {
        return 0;
    }
    let t = depth.max(0.) / radius;
    let rim = (1. - t / 0.075).max(0.);
    let soft = (1. - t / 0.38).powi(2);
    (rim * (18. + 42. * light) + soft * 31. * light).round() as i32
}

fn tint(pixel: u32, strength: i32) -> u32 {
    if strength == 0 {
        return pixel;
    }
    if strength > 0 {
        return highlight(pixel, strength as u32);
    }
    let channel = |shift: u32| {
        let c = (pixel >> shift) & 255;
        ((c * (255 + strength) as u32 + 127) / 255) << shift
    };
    (pixel & 0xff000000) | channel(0) | channel(8) | channel(16)
}

fn coverage(depth: f32) -> u32 {
    ((depth + 0.5).clamp(0., 1.) * 255.).round() as u32
}

fn edge_depth(x: i32, dy: i32, clip: Clip, radius: f32) -> f32 {
    if x < clip.left || x >= clip.right {
        return -1.;
    }
    let mut dx = clip.right - 1 - x;
    if !clip.square_left {
        dx = dx.min(x - clip.left);
    }
    if dx as f32 >= radius || dy as f32 >= radius {
        return dx.min(dy) as f32 + 0.5;
    }
    let a = radius - dx as f32 - 0.5;
    let b = radius - dy as f32 - 0.5;
    radius - (a * a + b * b).sqrt()
}

// 像素中心到圆弧的有符号距离给出一像素宽的覆盖率过渡，输出预乘 BGRA。
fn shade(color: u32, x: i32, dy: i32, clip: Clip, radius: f32) -> u32 {
    let alpha = coverage(edge_depth(x, dy, clip, radius));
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
#[path = "../../tests/unit/taskbar.layer.rs"]
mod tests;

// 不激活、不接收鼠标，始终位于面板下方。
fn overlay_window(width: i32, height: i32) -> Result<HWND> {
    unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            windows::core::w!("STATIC"),
            None,
            WS_POPUP,
            0,
            0,
            width,
            height,
            None,
            None,
            None,
            None,
        )
    }
}

// 光晕只占实线内侧的一小块，不改变细条的命中区域。
pub(super) struct TabGlow {
    hwnd: HWND,
    layer: Layer,
    bounds: RECT,
    last: Option<(Edge, Tab)>,
}

impl Drop for TabGlow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl TabGlow {
    pub(super) fn sync(
        slot: &mut Option<Self>,
        panel: HWND,
        position: (i32, i32),
        edge: Edge,
        tab: Tab,
        depth: i32,
    ) {
        let mut bounds = edge.inner_strip(tab.rect, 0, depth);
        bounds.left += position.0;
        bounds.right += position.0;
        bounds.top += position.1;
        bounds.bottom += position.1;
        if slot.as_ref().is_none_or(|g| g.bounds != bounds) {
            *slot = Self::new(bounds).ok();
        }
        if let Some(g) = slot
            && g.last != Some((edge, tab))
            && g.draw(panel, edge, tab).is_err()
        {
            // 装饰层失败时仍保留实线进度。
            *slot = None;
        }
    }

    fn new(bounds: RECT) -> Result<Self> {
        let w = bounds.right - bounds.left;
        let h = bounds.bottom - bounds.top;
        Ok(Self {
            layer: Layer::new(w, h)?,
            hwnd: overlay_window(w, h)?,
            bounds,
            last: None,
        })
    }

    fn draw(&mut self, panel: HWND, edge: Edge, tab: Tab) -> Result<()> {
        let (w, h) = (self.layer.stride as i32, self.layer.height as i32);
        // SAFETY: 位图与光晕矩形等大，窗口线程独占，所有像素均在提交前重写。
        let pixels = unsafe {
            std::slice::from_raw_parts_mut(self.layer.bits, self.layer.stride * self.layer.height)
        };
        paint_halo(pixels, w, h, edge, tab);
        self.layer.submit(self.hwnd, SIZE { cx: w, cy: h }, None)?;
        if self.last.is_none() {
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    Some(panel),
                    self.bounds.left,
                    self.bounds.top,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )?;
            }
        }
        self.last = Some((edge, tab));
        Ok(())
    }
}

fn paint_halo(pixels: &mut [u32], w: i32, h: i32, edge: Edge, tab: Tab) {
    let vertical = matches!(edge, Edge::Left | Edge::Right);
    let depth = if vertical { w } else { h };
    let (filled, length) = if vertical {
        (tab.rect.bottom - tab.fill.top, h)
    } else {
        (tab.fill.right - tab.rect.left, w)
    };
    for y in 0..h {
        for x in 0..w {
            let inward = match edge {
                Edge::Left => x,
                Edge::Right => w - 1 - x,
                Edge::Top => y,
                Edge::Bottom => h - 1 - y,
            };
            // 贴近实线时保持分界，越向外扩散，两段柔光过渡越柔和。
            let along = if vertical { h - 1 - y } else { x };
            let played = if filled == 0 {
                0.
            } else if filled == length {
                1.
            } else {
                let delta = (filled - along) as f32 - 0.5;
                (0.5 + delta / (1. + inward as f32)).clamp(0., 1.)
            };
            pixels[(y * w + x) as usize] = tab
                .colors
                .halo((inward as f32 + 0.5) / depth as f32, played);
        }
    }
}

pub(super) struct Guide {
    hwnd: HWND,
    rect: RECT,
}

impl Drop for Guide {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl Guide {
    pub(super) fn sync(slot: &mut Option<Self>, panel: HWND, rect: Option<RECT>) {
        if slot.as_ref().map(|g| g.rect) == rect {
            return;
        }
        // 仅在进入或离开吸附区、切换屏幕时更新，绘制失败不影响拖动。
        *slot = rect.and_then(|bounds| Self::show(panel, bounds).ok());
    }

    fn show(panel: HWND, rect: RECT) -> Result<Self> {
        let cx = rect.right - rect.left;
        let cy = rect.bottom - rect.top;
        let layer = Layer::new(cx, cy)?;
        let guide = Self {
            hwnd: overlay_window(cx, cy)?,
            rect,
        };
        // SAFETY: 位图只覆盖一条线，使用预乘青绿色，不分配全屏画布。
        unsafe {
            std::slice::from_raw_parts_mut(layer.bits, layer.stride * layer.height)
                .fill(0xd02ba695);
            layer.submit(guide.hwnd, SIZE { cx, cy }, None)?;
            SetWindowPos(
                guide.hwnd,
                Some(panel),
                rect.left,
                rect.top,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
        }
        Ok(guide)
    }
}

// 独立的穿透窗口扩展到面板之外，保留原来的命中区域和局部更新路径。
pub(super) struct Shadow {
    hwnd: HWND,
    shape: ((i32, i32), bool, u32),
    at: Option<(i32, i32)>,
}

impl Drop for Shadow {
    fn drop(&mut self) {
        // SAFETY: 窗口只由创建线程持有和销毁。
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl Shadow {
    pub(super) fn sync(
        slot: &mut Option<Self>,
        panel: HWND,
        at: (i32, i32),
        size: (i32, i32),
        capsule: bool,
        opacity: u32,
    ) -> Result<()> {
        let shape = (size, capsule, opacity);
        let (w, h) = size;
        let pad = (h / 4).max(4);
        let (width, height) = (w + pad * 2, h + pad * 2);
        if slot.as_ref().is_none_or(|s| s.shape != shape) {
            let layer = Layer::new(width, height)?;
            // SAFETY: Layer 的 DIB 为 width × height，提交后系统保留副本。
            unsafe {
                let pixels =
                    std::slice::from_raw_parts_mut(layer.bits, layer.stride * layer.height);
                let radius = h as f32 * if capsule { 0.5 } else { 0.125 };
                let reach = pad as f32;
                for (y, row) in pixels.chunks_exact_mut(width as usize).enumerate() {
                    let dy = y as f32 + 0.5 - height as f32 * 0.5;
                    let vertical = (dy.abs() - h as f32 * 0.5 + radius).max(0.);
                    for (x, p) in row.iter_mut().enumerate() {
                        let dx = (x as f32 + 0.5 - width as f32 * 0.5).abs();
                        let horizontal = (dx - w as f32 * 0.5 + radius).max(0.);
                        let d = (horizontal * horizontal + vertical * vertical).sqrt() - radius;
                        // 面板内部保持透明；向下偏移的柔和阴影只出现在外缘。
                        let falloff = (1. - d / reach).clamp(0., 1.);
                        let alpha = falloff
                            * falloff
                            * (0.43 + 0.24 * (dy * 2. / h as f32).clamp(-1., 1.))
                            * opacity as f32;
                        *p = if d < 0. {
                            0
                        } else {
                            (alpha.round() as u32) << 24
                        };
                    }
                }
                if slot.is_none() {
                    let hwnd = overlay_window(width, height)?;
                    *slot = Some(Self {
                        hwnd,
                        shape,
                        at: None,
                    });
                }
                let shadow = slot.as_mut().unwrap();
                layer.submit(
                    shadow.hwnd,
                    SIZE {
                        cx: width,
                        cy: height,
                    },
                    None,
                )?;
                shadow.shape = shape;
                shadow.at = None;
            }
        }
        let shadow = slot.as_mut().unwrap();
        if shadow.at != Some(at) {
            // SAFETY: 紧跟面板的 Z 序，不激活，也不改变面板尺寸。
            unsafe {
                SetWindowPos(
                    shadow.hwnd,
                    Some(panel),
                    at.0 - pad,
                    at.1 - pad,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )?;
            }
            shadow.at = Some(at);
        }
        Ok(())
    }
}
