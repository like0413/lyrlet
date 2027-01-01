use super::{tab::Edge, *};
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RIM_TYPEMOUSE, RegisterRawInputDevices,
};

pub(super) const SHRINK: usize = 7;
pub(super) const FULLSCREEN: usize = 8;
pub(super) const FOLD: usize = 9;
const PAUSE_DELAY_MS: u32 = 300;

#[derive(Default)]
pub(super) struct Behavior {
    pub compact: bool,
    pub hidden: bool,
    pub passthrough: bool,
    watching: bool,
    waiting: bool,
    vertical: Option<layer::Guide>,
    horizontal: Option<layer::Guide>,
    fold: Option<Slide>,
    pub folded: f32,
    pub tab_watch: Option<tab::Watch>,
    tab_colors: tab::Colors,
    tab_fraction: f64,
}

fn covers_monitor(client: RECT, screen: RECT) -> bool {
    client.left <= screen.left
        && client.top <= screen.top
        && client.right >= screen.right
        && client.bottom >= screen.bottom
}

// 按前台窗口客户区判断，普通最大化窗口仍有标题栏或任务栏。
fn fullscreen_on(panel: HWND) -> bool {
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground.is_invalid()
            || foreground == panel
            || foreground == GetShellWindow()
            || !IsWindowVisible(foreground).as_bool()
            || IsIconic(foreground).as_bool()
        {
            return false;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(foreground, &mut class) as usize;
        if [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
        ]
        .iter()
        .any(|name| class[..len].iter().copied().eq(name.encode_utf16()))
        {
            return false;
        }
        let monitor = MonitorFromWindow(panel, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut r = RECT::default();
        let mut origin = POINT::default();
        if !GetMonitorInfoW(monitor, &mut info).as_bool()
            || GetClientRect(foreground, &mut r).is_err()
            || !ClientToScreen(foreground, &mut origin).as_bool()
        {
            return false;
        }
        r.left = origin.x;
        r.top = origin.y;
        r.right += origin.x;
        r.bottom += origin.y;
        covers_monitor(r, info.rcMonitor)
    }
}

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

fn centered(start: i32, end: i32, extent: i32) -> i32 {
    start + (end - start - extent).div_euclid(2)
}

// 拖动时只吸附附近的目标，允许跨屏。松手后才将越界部分收回工作区。
fn snap(
    pt: POINT,
    size: SIZE,
    work: RECT,
    screen: RECT,
    gap: i32,
    moving: bool,
) -> (POINT, Option<Edge>) {
    let axis = |value: i32, extent: i32, lo: i32, hi: i32, start: i32, end: i32| {
        let last = (hi - extent).max(lo);
        let pos = if moving { value } else { value.clamp(lo, last) };
        let center = centered(start, end, extent).clamp(lo, last);
        let target = [lo, last, center]
            .into_iter()
            .min_by_key(|&x| pos.abs_diff(x))
            .unwrap();
        if pos.abs_diff(target) <= gap as u32 {
            target
        } else {
            pos
        }
    };
    let p = POINT {
        x: axis(
            pt.x,
            size.cx,
            work.left,
            work.right,
            screen.left,
            screen.right,
        ),
        y: axis(
            pt.y,
            size.cy,
            work.top,
            work.bottom,
            screen.top,
            screen.bottom,
        ),
    };
    // 在角落同时对齐两边，只沿更近的边隐藏。单独吸附中心线不触发隐藏。
    let edge = [
        (p.x == work.left, pt.x.abs_diff(work.left), Edge::Left),
        (
            p.x + size.cx == work.right,
            pt.x.abs_diff(work.right - size.cx),
            Edge::Right,
        ),
        (p.y == work.top, pt.y.abs_diff(work.top), Edge::Top),
        (
            p.y + size.cy == work.bottom,
            pt.y.abs_diff(work.bottom - size.cy),
            Edge::Bottom,
        ),
    ]
    .into_iter()
    .filter(|v| v.0)
    .min_by_key(|v| v.1)
    .map(|v| v.2);
    (p, edge)
}

impl Window {
    pub(super) fn visible_width(&self) -> i32 {
        let width = self.monitor.clip().right;
        if self.behavior.folded == 0. {
            return width;
        }
        // 按物理像素收成正方形，避免文字起点和 DPI 舍入压窄圆形。
        let narrow = width.min(self.height);
        width - ((width - narrow) as f32 * self.behavior.folded).round() as i32
    }

    pub(super) fn fold_offset(&self) -> i32 {
        if self.behavior.folded == 0. {
            return 0;
        }
        (self.monitor.clip().right - self.visible_width()) / 2
    }

    fn set_compact(&mut self, compact: bool) {
        self.behavior.compact = compact;
        // 从上一帧实际显示的位置反向展开，避免中途恢复播放时宽度跳变。
        if !self.behavior.hidden
            && !self.collapsed()
            && unsafe { SetTimer(Some(self.hwnd), FOLD, 15, None) } != 0
        {
            self.behavior.fold = Some(Slide {
                start: std::time::Instant::now(),
                from: 1. - self.behavior.folded,
            });
        } else {
            self.stop_fold();
        }
    }

    fn stop_fold(&mut self) {
        if self.behavior.fold.take().is_some() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), FOLD);
            }
        }
        self.behavior.folded = if self.behavior.compact { 1. } else { 0. };
    }

    pub(super) fn advance_fold(&mut self) -> Result<bool> {
        let Some(slide) = &self.behavior.fold else {
            return Ok(false);
        };
        let (visible, done) = slide.sample(self.behavior.compact);
        let previous = self.visible_width();
        self.behavior.folded = 1. - visible;
        if done {
            self.stop_fold();
            // 最后一帧移除文字层，避免边缘露出歌名。
            if self.behavior.compact {
                return Ok(true);
            }
        }
        // 只改变可见范围，复用当前帧，不重新排版或修改用户设定的宽度。
        if self.visible_width() != previous && !self.behavior.hidden && !self.collapsed() {
            self.present(None)?;
            self.sync_shadow();
        }
        Ok(false)
    }

    pub(super) fn sync_behavior(
        &mut self,
        layout: layout::Layout,
        panel: &mut Panel,
        ctx: &mut Context,
        msg: &MSG,
        refresh: bool,
    ) -> Result<bool> {
        if self.float.is_none() || self.drag.is_some() || panel.sliding() || ctx.input.down {
            return Ok(false);
        }
        let hwnd = self.hwnd;
        let timer = |id| msg.message == WM_TIMER && msg.hwnd == hwnd && msg.wParam.0 == id;
        let mut changed = false;
        if self.behavior.passthrough != layout.click_through {
            unsafe {
                let style = GetWindowLongW(self.hwnd, GWL_EXSTYLE);
                let bit = WS_EX_TRANSPARENT.0 as i32;
                SetWindowLongW(
                    self.hwnd,
                    GWL_EXSTYLE,
                    if layout.click_through {
                        style | bit
                    } else {
                        style & !bit
                    },
                );
            }
            self.behavior.passthrough = layout.click_through;
            ctx.input.pointer = None;
            panel.dismiss_volume();
            changed = true;
        }
        if self.behavior.watching != layout.hide_fullscreen {
            unsafe {
                if layout.hide_fullscreen {
                    if SetTimer(Some(self.hwnd), FULLSCREEN, 500, None) == 0 {
                        return Err(Error::from_thread().into());
                    }
                } else {
                    let _ = KillTimer(Some(self.hwnd), FULLSCREEN);
                }
            }
            self.behavior.watching = layout.hide_fullscreen;
            changed = true;
        }
        if refresh || changed || timer(FULLSCREEN) {
            changed |= self
                .set_fullscreen_hidden(layout.hide_fullscreen && fullscreen_on(self.hwnd), ctx)?;
        }
        let idle = layout.pause_shrink
            && !panel.playing()
            && !panel.showing_volume()
            && ctx.input.pointer.is_none()
            && !self.behavior.hidden
            && !(self.edge_auto_hide && self.float.as_ref().is_some_and(|f| f.edge.is_some()));
        if !idle && self.behavior.compact {
            self.set_compact(false);
            changed = true;
        }
        if !idle || timer(SHRINK) {
            if self.behavior.waiting {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), SHRINK);
                }
                self.behavior.waiting = false;
                if idle {
                    let mut cursor = POINT::default();
                    if !layout.click_through
                        && unsafe {
                            GetCursorPos(&mut cursor).is_ok()
                                && WindowFromPoint(cursor) == self.hwnd
                        }
                    {
                        self.track_leave();
                    } else {
                        self.set_compact(true);
                        changed = true;
                    }
                }
            }
        } else if !self.behavior.compact && !self.behavior.waiting {
            self.behavior.waiting =
                unsafe { SetTimer(Some(self.hwnd), SHRINK, PAUSE_DELAY_MS, None) != 0 };
        }
        Ok(changed)
    }

    fn set_fullscreen_hidden(&mut self, hidden: bool, ctx: &mut Context) -> Result<bool> {
        if self.behavior.hidden == hidden {
            return Ok(false);
        }
        self.behavior.hidden = hidden;
        ctx.input.pointer = None;
        if hidden {
            self.stop_fold();
            self.shadow = None;
            unsafe {
                if self.frame_ms.take().is_some() {
                    let _ = KillTimer(Some(self.hwnd), FRAME_TIMER);
                }
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        } else if self.collapsed() {
            self.present_tab(false)?;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        } else {
            self.defer_hide();
        }
        Ok(true)
    }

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
            self.behavior = Behavior::default();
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
        let moving = placement == Placement::Dragging && self.drag.is_some_and(|d| d.moving());
        if moving || placement != Placement::Dragging {
            // SAFETY: monitor 由 MonitorFromPoint 取得，info 的大小已初始化。
            unsafe {
                GetMonitorInfoW(monitor, &mut info).ok()?;
            }
        }
        if placement != Placement::Dragging {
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
        if moving || placement != Placement::Dragging {
            let (target, snapped) = snap(
                p,
                size,
                info.rcWork,
                info.rcMonitor,
                (10. * self.desktop_dpi).round() as i32,
                moving,
            );
            p = target;
            if !moving {
                edge = snapped;
            }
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
        // 辅助线仅在拖动期间出现，和吸附共用屏幕坐标，避免奇数尺寸时错一像素。
        let screen = info.rcMonitor;
        let thickness = self.desktop_dpi.round().max(1.) as i32;
        let x = centered(screen.left, screen.right, thickness);
        let y = centered(screen.top, screen.bottom, thickness);
        let vertical = moving && p.x == centered(screen.left, screen.right, size.cx);
        let horizontal = moving && p.y == centered(screen.top, screen.bottom, size.cy);
        layer::Guide::sync(
            &mut self.behavior.vertical,
            self.hwnd,
            vertical.then_some(RECT {
                left: x,
                right: x + thickness,
                ..screen
            }),
        );
        layer::Guide::sync(
            &mut self.behavior.horizontal,
            self.hwnd,
            horizontal.then_some(RECT {
                top: y,
                bottom: y + thickness,
                ..screen
            }),
        );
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
            self.present_tab(false)?;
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
        if self.behavior.hidden || f.hidden || f.slide.is_some() || self.shadow_opacity == 0 {
            self.shadow = None;
            return;
        }
        let size = (
            self.visible_width()
                .min(self.surface.snapshot().width as i32),
            self.height,
        );
        if size.0 == 0 {
            return;
        }
        // 阴影创建失败不影响主面板。
        let at = (f.position.0 + self.fold_offset(), f.position.1);
        if layer::Shadow::sync(
            &mut self.shadow,
            self.hwnd,
            at,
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
        let width_changed = self.tab_width != layout.tab_width;
        self.tab_width = layout.tab_width;
        if width_changed && self.collapsed() && self.slide_offset().is_none() {
            self.present_tab(false)?;
        }
        let capsule_changed = self.desktop_capsule != layout.desktop_capsule;
        self.desktop_capsule = layout.desktop_capsule;
        let zoom_changed = self.desktop_zoom != layout.desktop_zoom;
        self.desktop_zoom = layout.desktop_zoom;
        // 穿透时无法通过移入细条唤出面板。保留用户的贴边偏好，关闭穿透后恢复。
        let edge_auto_hide = layout.edge_auto_hide && !layout.click_through;
        let changed = self.edge_auto_hide != edge_auto_hide;
        if changed {
            self.set_edge_auto_hide(edge_auto_hide);
        }
        if self.float.is_some() && layout.floating.is_some() {
            self.monitor.set_dock_position(layout);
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
            return Ok(changed || capsule_changed || width_changed);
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

    pub(super) fn slide_offset(&self) -> Option<layer::EdgeTransition> {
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
        Some(layer::EdgeTransition {
            offset: POINT { x, y },
            tab: self.edge_tab(f.edge?),
            visible,
        })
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
                return self.present_tab(false);
            }
        }
        self.sync_shadow();
        self.present(None)
    }

    fn tab_size(&self) -> i32 {
        ((self.tab_width as f32 * self.desktop_dpi).round() as i32)
            .clamp(1, self.height.min(self.monitor.clip().right))
    }

    fn edge_tab(&self, edge: Edge) -> layer::Tab {
        layer::Tab::new(
            edge.rect(self.monitor.clip().right, self.height, self.tab_size()),
            self.behavior.tab_fraction,
            self.behavior.tab_colors,
        )
    }

    pub(super) fn sync_tab_progress(&mut self, panel: &Panel, msg: &MSG) -> Result<()> {
        let Some(f) = &self.float else { return Ok(()) };
        let Some(edge) = f.edge else {
            self.behavior.tab_watch = None;
            return Ok(());
        };
        let progress = panel.tab_progress();
        let previous = self.edge_tab(edge);
        if let Some((fraction, theme)) = progress {
            self.behavior.tab_fraction = fraction;
            self.behavior.tab_colors.played = 0xff000000 | theme;
        } else {
            self.behavior.tab_fraction = 0.;
        }
        if !f.hidden || f.slide.is_some() || self.behavior.hidden {
            self.behavior.tab_watch = None;
            return Ok(());
        }
        let depth = (6. * self.desktop_dpi).round().max(1.) as i32;
        let strip = edge.inner_strip(previous.rect, depth + 1, 1);
        let position = f.position;
        let watch = self
            .behavior
            .tab_watch
            .get_or_insert_with(|| tab::Watch::new(self.hwnd));
        watch.update(msg, strip, &mut self.behavior.tab_colors.track);
        let current = self.edge_tab(edge);
        if let Some(watch) = &mut self.behavior.tab_watch {
            layer::TabGlow::sync(&mut watch.glow, self.hwnd, position, edge, current, depth);
        }
        if previous != current {
            self.present_tab(true)?;
        }
        Ok(())
    }

    fn present_tab(&mut self, partial: bool) -> Result<()> {
        if let Some(edge) = self.float.as_ref().and_then(|f| f.edge) {
            self.layer.present_tab(
                self.hwnd,
                SIZE {
                    cx: self.monitor.clip().right,
                    cy: self.height,
                },
                self.edge_tab(edge),
                partial,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/taskbar.floating.rs"]
mod tests;
