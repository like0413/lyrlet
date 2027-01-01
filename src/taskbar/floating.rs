use super::*;
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RIM_TYPEMOUSE, RegisterRawInputDevices,
};

const HIDE_DELAY_MS: u32 = 700;

// 贴边面板不激活窗口，不能依赖失焦通知。只在展开时订阅鼠标，保留正常点击投递。
fn watch_clicks(target: Option<HWND>) {
    let device = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 2,
        dwFlags: if target.is_some() {
            RIDEV_INPUTSINK
        } else {
            RIDEV_REMOVE
        },
        hwndTarget: target.unwrap_or_default(),
    };
    // 注册失败时仍可按移出延迟收起。
    unsafe {
        let _ = RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32);
    }
}

impl Drop for Float {
    fn drop(&mut self) {
        if self.edge.is_some() && !self.hidden {
            watch_clicks(None);
        }
    }
}

fn mouse_down(flags: u16) -> bool {
    u32::from(flags)
        & (RI_MOUSE_LEFT_BUTTON_DOWN
            | RI_MOUSE_RIGHT_BUTTON_DOWN
            | RI_MOUSE_MIDDLE_BUTTON_DOWN
            | RI_MOUSE_BUTTON_4_DOWN
            | RI_MOUSE_BUTTON_5_DOWN)
        != 0
}

pub(super) fn outside_press(msg: &MSG) -> bool {
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // WM_INPUT 的句柄只在分发当前消息前读取，鼠标数据不留存。
    unsafe {
        let read = GetRawInputData(
            HRAWINPUT(msg.lParam.0 as _),
            RID_INPUT,
            Some((&raw mut raw).cast()),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        );
        let outside = read == size_of::<RAWINPUT>() as u32
            && raw.header.dwType == RIM_TYPEMOUSE.0
            && mouse_down(raw.data.mouse.Anonymous.Anonymous.usButtonFlags)
            && WindowFromPoint(msg.pt) != msg.hwnd;
        DispatchMessageW(msg);
        outside
    }
}

pub(super) const HIDE: usize = 3;
pub(super) const SLIDE: usize = 4;

struct Slide {
    start: std::time::Instant,
    from: f32,
}

impl Slide {
    fn sample(&self, hidden: bool) -> (f32, bool) {
        let t = (self.start.elapsed().as_secs_f32() / 0.18).min(1.);
        let target = if hidden { 0. } else { 1. };
        (target + (self.from - target) * (1. - t).powi(3), t >= 1.)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    fn tab_length(self, width: i32, height: i32) -> i32 {
        match self {
            Self::Top => (2 * height).min(width),
            Self::Bottom => height.min(width),
            Self::Left | Self::Right => height,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Placement {
    Dragging,
    Released,
    Restore,
}

impl Placement {
    pub(super) fn drag(released: bool) -> Self {
        if released {
            Self::Released
        } else {
            Self::Dragging
        }
    }
}

pub(super) struct Float {
    pub position: (i32, i32),
    edge: Option<Edge>,
    pub hidden: bool,
    slide: Option<Slide>,
}

fn zoom_limit(work: RECT, width: layout::PanelWidth, height: f32, dpi: f32) -> u32 {
    let horizontal = (work.right - work.left) as f32 / width.logical();
    let vertical = (work.bottom - work.top) as f32 / height;
    ((horizontal.min(vertical) * 100. / dpi).floor() as u32).clamp(100, layout::MAX_ZOOM)
}

fn snap(pt: POINT, size: SIZE, work: RECT, gap: i32) -> (POINT, Option<Edge>) {
    let right = (work.right - size.cx).max(work.left);
    let bottom = (work.bottom - size.cy).max(work.top);
    let mut p = POINT {
        x: pt.x.clamp(work.left, right),
        y: pt.y.clamp(work.top, bottom),
    };
    let (distance, edge) = [
        (p.x - work.left, Edge::Left),
        (right - p.x, Edge::Right),
        (p.y - work.top, Edge::Top),
        (bottom - p.y, Edge::Bottom),
    ]
    .into_iter()
    .min_by_key(|v| v.0)
    .unwrap();
    if distance > gap {
        return (p, None);
    }
    match edge {
        Edge::Left => p.x = work.left,
        Edge::Right => p.x = right,
        Edge::Top => p.y = work.top,
        Edge::Bottom => p.y = bottom,
    }
    (p, Some(edge))
}

impl Window {
    pub(super) fn collapsed(&self) -> bool {
        self.float.as_ref().is_some_and(|f| f.hidden)
    }

    // 保留原任务栏子窗口，切换时不用跨进程修改父窗口和 DPI 上下文。
    fn rescale(&mut self, scale: f32) -> Result<()> {
        if scale == self.scale {
            return Ok(());
        }
        let height = (self.logical_height * scale).round().max(1.) as i32;
        let surface = Surface::new(height as f32 / scale, scale)?;
        let layer = layer::Layer::new(layout::PanelWidth::MAX.pixels(scale), height)?;
        self.surface = surface;
        self.layer = layer;
        self.height = height;
        self.scale = scale;
        Ok(())
    }

    fn switch_host(&mut self, popup: bool) -> Result<()> {
        if !popup {
            self.rescale(self.bar_scale)?;
        }
        let old = self.hwnd;
        unsafe {
            let next = if popup {
                CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                    CLASS,
                    &windows::core::HSTRING::from(crate::desktop::NAME),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(GetModuleHandleW(None)?.into()),
                    None,
                )?
            } else {
                self.child
            };
            if std::mem::take(&mut self.progress_timer) {
                let _ = KillTimer(Some(old), PROGRESS_TIMER);
            }
            if self.frame_ms.take().is_some() {
                let _ = KillTimer(Some(old), FRAME_TIMER);
            }
            if GetCapture() == old {
                SetCapture(next);
            }
            let _ = ShowWindow(old, SW_HIDE);
            self.hwnd = next;
            if !popup {
                self.shadow = None;
                self.float = None;
                self.monitor.reset_float();
                DestroyWindow(old)?;
            }
        }
        Ok(())
    }

    pub(super) fn zoom_panel(
        &mut self,
        corner: layout::Corner,
        pt: POINT,
        width: layout::PanelWidth,
        released: bool,
    ) -> Result<bool> {
        let zoom = corner.target(pt).min(self.zoom_limit);
        if !released && zoom == self.desktop_zoom {
            return Ok(false);
        }
        let scale = self.desktop_dpi * zoom as f32 / 100.;
        self.rescale(scale)?;
        self.desktop_zoom = zoom;
        let p = corner.position(width.pixels(scale), self.height);
        let center = POINT {
            x: (corner.origin.left + corner.origin.right) / 2,
            y: (corner.origin.top + corner.origin.bottom) / 2,
        };
        self.float_to(p, center, width, Placement::drag(released))?;
        Ok(true)
    }

    pub(super) fn float_to(
        &mut self,
        mut p: POINT,
        anchor: POINT,
        logical_width: layout::PanelWidth,
        placement: Placement,
    ) -> Result<()> {
        let monitor = unsafe { MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if placement != Placement::Dragging {
            // SAFETY: monitor 由 MonitorFromPoint 取得，info 的大小已初始化。
            unsafe {
                GetMonitorInfoW(monitor, &mut info).ok()?;
            }
            let (mut x, mut y) = (0, 0);
            if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) }.is_ok()
                && x > 0
            {
                self.desktop_dpi = x as f32 / 96.;
                self.zoom_limit = zoom_limit(
                    info.rcWork,
                    logical_width,
                    self.logical_height,
                    self.desktop_dpi,
                );
                self.desktop_zoom = self.desktop_zoom.min(self.zoom_limit);
                let scale = self.desktop_dpi * self.desktop_zoom as f32 / 100.;
                if placement == Placement::Released && scale != self.scale {
                    let ratio = scale / self.scale;
                    p.x = anchor.x - ((anchor.x - p.x) as f32 * ratio).round() as i32;
                    p.y = anchor.y - ((anchor.y - p.y) as f32 * ratio).round() as i32;
                }
                self.rescale(scale)?;
            }
        }
        let width = logical_width.pixels(self.scale);
        let size = SIZE {
            cx: width,
            cy: self.height,
        };
        let mut edge = None;
        if placement != Placement::Dragging {
            (p, edge) = snap(
                p,
                size,
                info.rcWork,
                (10. * self.desktop_dpi).round() as i32,
            );
        }
        if self.float.is_none() {
            self.switch_host(true)?;
        }
        unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                p.x,
                p.y,
                width,
                self.height,
                SWP_NOACTIVATE,
            )?;
            let _ = KillTimer(Some(self.hwnd), HIDE);
            let _ = KillTimer(Some(self.hwnd), SLIDE);
        }
        // 播放器切换会话或 Explorer 重建窗口时，贴边面板直接恢复为细条。
        let hidden = self.edge_auto_hide && edge.is_some() && placement == Placement::Restore;
        self.float = Some(Float {
            position: (p.x, p.y),
            edge,
            hidden,
            slide: None,
        });
        self.monitor.float_at(p.x, width);
        if hidden {
            self.shadow = None;
            self.present_tab()?;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        } else if self.edge_auto_hide && edge.is_some() {
            watch_clicks(Some(self.hwnd));
            self.defer_hide();
        }
        if placement == Placement::Dragging && self.shadow.is_some() {
            self.sync_shadow();
        }
        Ok(())
    }

    pub(super) fn sync_shadow(&mut self) {
        let Some(f) = &self.float else { return };
        if f.hidden || f.slide.is_some() || self.shadow_opacity == 0 {
            self.shadow = None;
            return;
        }
        let size = (self.surface.snapshot().width as i32, self.height);
        if size.0 == 0 {
            return;
        }
        // 阴影创建失败不影响主面板。
        if layer::Shadow::sync(
            &mut self.shadow,
            self.hwnd,
            f.position,
            size,
            self.desktop_capsule,
            self.shadow_opacity,
        )
        .is_err()
        {
            self.shadow = None;
        }
    }

    pub(super) fn sync_host(
        &mut self,
        layout: layout::Layout,
        width: layout::PanelWidth,
    ) -> Result<bool> {
        let capsule_changed = self.desktop_capsule != layout.desktop_capsule;
        self.desktop_capsule = layout.desktop_capsule;
        let zoom_changed = self.desktop_zoom != layout.desktop_zoom;
        self.desktop_zoom = layout.desktop_zoom;
        let changed = self.edge_auto_hide != layout.edge_auto_hide;
        if changed {
            self.set_edge_auto_hide(layout.edge_auto_hide);
        }
        if let Some(f) = &self.float
            && layout.floating.is_some()
            && (zoom_changed || self.monitor.needs_resize(width.pixels(self.scale)))
        {
            let (x, y) = f.position;
            let p = POINT { x, y };
            self.float_to(p, p, width, Placement::Released)?;
            return Ok(true);
        }
        if self.float.is_some() == layout.floating.is_some() {
            return Ok(changed || capsule_changed);
        }
        if let Some((x, y)) = layout.floating {
            // 先记录主任务栏的可用宽度，供恢复悬浮后首次拖回使用。
            self.monitor.update(self.child, layout, true)?;
            let p = POINT { x, y };
            self.float_to(
                p,
                POINT {
                    x: x.saturating_add(width.pixels(self.scale) / 2),
                    y: y.saturating_add(self.height / 2),
                },
                width,
                Placement::Restore,
            )?;
        } else if self.float.is_some() {
            self.switch_host(false)?;
        }
        Ok(true)
    }

    pub(super) fn move_panel(
        &mut self,
        drag: layout::Drag,
        pt: POINT,
        width: layout::PanelWidth,
        released: bool,
    ) -> Result<bool> {
        let bar = self.monitor.bar_rect()?;
        let inside = pt.x >= bar.left && pt.x < bar.right && pt.y >= bar.top && pt.y < bar.bottom;
        // 从任务栏脱离时立即恢复桌面倍率，同时保持鼠标抓住原来的逻辑位置。
        if !inside && self.float.is_none() {
            self.desktop_dpi = self.bar_scale;
            let scale = self.desktop_dpi * self.desktop_zoom as f32 / 100.;
            let ratio = scale / self.scale;
            self.rescale(scale)?;
            self.grab.x = (self.grab.x as f32 * ratio).round() as i32;
            self.grab.y = (self.grab.y as f32 * ratio).round() as i32;
        }
        let p = POINT {
            x: pt.x - self.grab.x,
            y: pt.y - self.grab.y,
        };
        if !inside || (self.float.is_some() && !released) {
            let fresh = self.float.is_none();
            self.float_to(p, pt, width, Placement::drag(released))?;
            return Ok(fresh || released);
        }
        if self.float.is_some() {
            let grab = (self.grab.x as f32 * self.bar_scale / self.scale).round() as i32;
            self.switch_host(false)?;
            self.monitor
                .dock(self.hwnd, pt.x - grab - bar.left, drag, self.scale)?;
            return Ok(true);
        }
        self.monitor.drag_to(drag, pt.x, self.scale);
        if released {
            self.monitor
                .place(self.hwnd, width.pixels(self.scale), false)?;
        } else {
            let previous = self.monitor.clip();
            self.monitor
                .place(self.hwnd, width.pixels(self.scale), true)?;
            if previous != self.monitor.clip() && self.surface.snapshot().width > 0 {
                self.present(None)?;
            }
        }
        Ok(released)
    }

    fn set_edge_auto_hide(&mut self, enabled: bool) {
        self.edge_auto_hide = enabled;
        if !self.float.as_ref().is_some_and(|f| f.edge.is_some()) {
            return;
        }
        if enabled {
            watch_clicks(Some(self.hwnd));
            self.defer_hide();
        } else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), HIDE);
            }
            if self.collapsed() {
                // 已收起或正在收起时，从当前动画位置展开。
                self.start_slide(false);
            } else {
                watch_clicks(None);
            }
        }
    }

    pub(super) fn defer_hide(&self) {
        if self.edge_auto_hide
            && self
                .float
                .as_ref()
                .is_some_and(|f| f.edge.is_some() && !f.hidden)
        {
            unsafe {
                SetTimer(Some(self.hwnd), HIDE, HIDE_DELAY_MS, None);
            }
        }
    }

    pub(super) fn hide_if_idle(&mut self) -> bool {
        // 取消计时器后，队列中可能还有旧的计时器或外部点击消息。
        if !self.edge_auto_hide {
            return false;
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), HIDE);
            let mut pt = POINT::default();
            if self.drag.is_some() || GetCapture() == self.hwnd || GetCursorPos(&mut pt).is_err() {
                return false;
            }
            if WindowFromPoint(pt) == self.hwnd {
                self.track_leave();
                return false;
            }
        }
        if let Some(f) = &mut self.float
            && f.edge.is_some()
            && !f.hidden
        {
            self.start_slide(true);
            return true;
        }
        false
    }

    pub(super) fn start_slide(&mut self, hidden: bool) {
        let Some(f) = &mut self.float else { return };
        let from = f
            .slide
            .as_ref()
            .map(|s| s.sample(f.hidden).0)
            .unwrap_or(if f.hidden { 0. } else { 1. });
        watch_clicks((self.edge_auto_hide && !hidden).then_some(self.hwnd));
        self.shadow = None;
        f.hidden = hidden;
        f.slide = (unsafe { SetTimer(Some(self.hwnd), SLIDE, 15, None) } != 0).then(|| Slide {
            start: std::time::Instant::now(),
            from,
        });
    }

    pub(super) fn slide_offset(&self) -> Option<POINT> {
        let f = self.float.as_ref()?;
        let (visible, _) = f.slide.as_ref()?.sample(f.hidden);
        let shift = |n: i32| ((n - self.tab_size()) as f32 * (1. - visible)).round() as i32;
        let w = self.monitor.clip().right;
        let (x, y) = match f.edge? {
            Edge::Left => (-shift(w), 0),
            Edge::Right => (shift(w), 0),
            Edge::Top => (0, -shift(self.height)),
            Edge::Bottom => (0, shift(self.height)),
        };
        Some(POINT { x, y })
    }

    pub(super) fn advance_slide(&mut self) -> Result<()> {
        let Some(f) = &mut self.float else {
            return Ok(());
        };
        if f.slide.as_ref().is_none_or(|s| s.sample(f.hidden).1) {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), SLIDE);
            }
            f.slide = None;
            if f.hidden {
                return self.present_tab();
            }
        }
        self.sync_shadow();
        self.present(None)
    }

    fn tab_size(&self) -> i32 {
        ((2. * self.desktop_dpi).round() as i32)
            .clamp(1, self.height.min(self.monitor.clip().right))
    }

    // 在原窗口内画窄条，其余像素完全透明并穿透鼠标，避免跨屏露出。
    fn present_tab(&mut self) -> Result<()> {
        let Some(edge) = self.float.as_ref().and_then(|f| f.edge) else {
            return Ok(());
        };
        let w = self.monitor.clip().right;
        let h = self.height;
        let t = self.tab_size();
        let length = edge.tab_length(w, h);
        let (x, y, tw, th) = match edge {
            Edge::Left => (0, 0, t, length),
            Edge::Right => (w - t, 0, t, length),
            Edge::Top => ((w - length) / 2, 0, length, t),
            Edge::Bottom => ((w - length) / 2, h - t, length, t),
        };
        self.layer.present_tab(
            self.hwnd,
            SIZE { cx: w, cy: h },
            RECT {
                left: x,
                top: y,
                right: x + tw,
                bottom: y + th,
            },
        )?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/taskbar.floating.rs"]
mod tests;
