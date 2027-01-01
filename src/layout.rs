use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::Threading::GetCurrentThreadId,
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, w},
};

mod buttons;
mod settings;

pub const COVER_SIZE: f32 = 34.;

pub fn cover_left(height: f32) -> f32 {
    ((height - COVER_SIZE) / 2.).clamp(0., 14.)
}

pub(crate) fn text_left(height: f32) -> f32 {
    cover_left(height) + COVER_SIZE + 6.
}

// 封面和周围留白共用点击区域，右界与歌词悬停区域相接。
pub(crate) fn cover_hit(local: POINT, height: f32, scale: f32) -> bool {
    local.x >= 0
        && local.y >= 0
        && (local.x as f32 / scale) < text_left(height)
        && local.y < (height * scale).round() as i32
}

const EDGE: f32 = 6.;
const SNAP: f32 = 10.;
const FULL_RANGE: u32 = 100_000;

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Position {
    #[default]
    Auto,
    Left,
    Right,
}
use Position::*;
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum BackgroundStyle {
    #[default]
    Cover,
    Transparent,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PanelWidth(u32);

impl Default for PanelWidth {
    fn default() -> Self {
        Self(268)
    }
}

impl PanelWidth {
    pub const MAX: Self = Self(480);
    pub(crate) const RANGE: std::ops::RangeInclusive<u32> = 190..=Self::MAX.0;

    pub fn clamped(width: u32) -> Self {
        Self(width.clamp(*Self::RANGE.start(), *Self::RANGE.end()))
    }

    pub fn logical(self) -> f32 {
        self.0 as f32
    }

    pub fn pixels(self, scale: f32) -> i32 {
        (self.logical() * scale).round() as i32
    }

    pub fn fit(self, limit: i32, scale: f32) -> Self {
        if self.pixels(scale) <= limit {
            return self;
        }
        Self(((limit as f32 / scale).floor() as u32).max(*Self::RANGE.start()))
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum LyricsAlignment {
    Left = 0,
    #[default]
    Center = 1,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LyricsStyle {
    pub alignment: LyricsAlignment,
    pub size: u32,
    pub single: bool,
}

impl LyricsStyle {
    pub const SIZE_RANGE: std::ops::RangeInclusive<u32> = 10..=20;
    pub fn secondary_size(self) -> f32 {
        (self.size as f32 * 0.875).min(15.)
    }
}

impl Default for LyricsStyle {
    fn default() -> Self {
        Self {
            alignment: LyricsAlignment::default(),
            size: 14,
            single: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorMode {
    System,
    Dark,
    Light,
}
impl ColorMode {
    pub fn light(self, system: bool) -> bool {
        match self {
            Self::System => system,
            Self::Dark => false,
            Self::Light => true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[repr(u32)]
pub enum MouseAction {
    None,
    Player,
    Settings,
    Mute,
    Toggle,
    Previous,
    Next,
}

impl MouseAction {
    pub const OPTIONS: [(Self, &'static str); 7] = [
        (Self::None, "无操作"),
        (Self::Player, "显示 / 隐藏播放器"),
        (Self::Settings, "打开 / 关闭设置"),
        (Self::Mute, "静音 / 取消静音"),
        (Self::Toggle, "播放 / 暂停"),
        (Self::Previous, "上一曲"),
        (Self::Next, "下一曲"),
    ];
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gesture {
    Click,
    Right,
    Middle,
    Back,
    Forward,
}

impl Gesture {
    pub const ALL: [(Self, &'static str, &'static str); 5] = [
        (Self::Click, "mouseClick", "单击封面"),
        (Self::Right, "mouseRight", "右键封面"),
        (Self::Middle, "mouseMiddle", "中键点击"),
        (Self::Back, "mouseBack", "侧键（后退）"),
        (Self::Forward, "mouseForward", "侧键（前进）"),
    ];
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Layout {
    pub color_mode: ColorMode,
    pub desktop_zoom: u32,
    pub floating: Option<(i32, i32)>,
    pub(crate) position: Position,
    pub(crate) taskbar_offset: i32,
    pub width: PanelWidth,
    pub(crate) taskbar_first: bool,
    pub progress_top: bool,
    pub progress_gradient: bool,
    pub background: BackgroundStyle,
    pub background_transparency: u32,
    pub desktop_capsule: bool,
    pub mouse: [MouseAction; Gesture::ALL.len()],
    pub rotate_cover: bool,
    pub edge_auto_hide: bool,
    pub tab_width: u32,
    pub pause_shrink: bool,
    pub click_through: bool,
    pub hide_fullscreen: bool,
    pub lyrics_style: LyricsStyle,
    pub lyrics_hidden: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            color_mode: ColorMode::System,
            position: Auto,
            taskbar_offset: 0,
            desktop_zoom: 130,
            floating: None,
            width: PanelWidth::default(),
            taskbar_first: true,
            progress_top: true,
            progress_gradient: false,
            background: BackgroundStyle::default(),
            background_transparency: 50,
            desktop_capsule: true,
            mouse: [
                MouseAction::Player,
                MouseAction::Settings,
                MouseAction::Mute,
                MouseAction::Previous,
                MouseAction::Next,
            ],
            rotate_cover: true,
            edge_auto_hide: true,
            tab_width: 2,
            pause_shrink: false,
            click_through: false,
            hide_fullscreen: false,
            lyrics_style: LyricsStyle::default(),
            lyrics_hidden: false,
        }
    }
}

impl Layout {
    pub fn needs_host_update(&self, next: &Self) -> bool {
        self.position != next.position
            || self.taskbar_offset != next.taskbar_offset
            || self.width != next.width
            || self.taskbar_first != next.taskbar_first
            || self.floating != next.floating
            || (next.floating.is_some()
                && (self.desktop_zoom != next.desktop_zoom
                    || self.desktop_capsule != next.desktop_capsule
                    || self.edge_auto_hide != next.edge_auto_hide
                    || self.tab_width != next.tab_width
                    || self.click_through != next.click_through
                    || self.hide_fullscreen != next.hide_fullscreen
                    || self.pause_shrink != next.pause_shrink))
    }

    // 用两倍坐标比较中心，保留奇数宽度产生的半像素差。托盘只影响居右偏移。
    fn anchor_at(&mut self, x: i32, span: i32, center_delta: i32) {
        self.position = match center_delta.cmp(&0) {
            std::cmp::Ordering::Less => Left,
            std::cmp::Ordering::Greater => Right,
            std::cmp::Ordering::Equal => self.position,
        };
        self.taskbar_offset = if self.position.resolve() == Right {
            x - span
        } else {
            x
        };
    }
}

impl Position {
    fn base(self, tray: i32, width: i32) -> i32 {
        if self == Right {
            (tray - width).max(0)
        } else {
            0
        }
    }

    fn dragged_offset(self, x: i32, tray: i32, width: i32, scale: f32) -> i32 {
        let span = (tray - width).max(0);
        let snap = (SNAP * scale).round() as i32;
        let x = if x.abs() <= snap {
            0
        } else if (x - span).abs() <= snap {
            span
        } else {
            x
        };
        x - self.base(tray, width)
    }

    // 在面板内部寻找连续空白区间，窗口原点和控件命中坐标保持不变。
    fn clip(self, x: i32, width: i32, occupied: &mut [(i32, i32)]) -> (i32, i32) {
        occupied.sort_unstable();
        let mut cursor = 0;
        let mut best = (0, 0);
        for (left, right) in occupied.iter().copied().chain([(x + width, x + width)]) {
            let end = (left - x).min(width);
            if end > cursor {
                match self {
                    Left | Auto => return (cursor, end),
                    Right => best = (cursor, end),
                }
            }
            cursor = cursor.max(right - x);
            if cursor >= width {
                break;
            }
        }
        best
    }
}

pub const CHANGED: u32 = WM_APP + 4;
pub const READY: u32 = WM_APP + 5;

fn notify(thread: u32, message: u32) {
    // SAFETY: 消息不传指针，窗口线程只读取当前监听器的结果。
    unsafe {
        let _ = PostThreadMessageW(thread, message, WPARAM(0), LPARAM(0));
    }
}

unsafe extern "system" fn on_event(
    _: HWINEVENTHOOK,
    _: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if hwnd.is_invalid() || object != OBJID_WINDOW.0 || child != 0 {
        return;
    }
    // SAFETY: 进程外事件回调在安装钩子的消息线程执行。
    unsafe {
        if let Ok(bar) = FindWindowW(w!("Shell_TrayWnd"), None)
            && GetAncestor(hwnd, GA_ROOT) == bar
        {
            notify(GetCurrentThreadId(), CHANGED);
        }
    }
}

#[derive(Default)]
struct Bounds {
    position: Position,
    offset: i32,
    bar: i32,
    tray: i32,
    height: i32,
    occupied: Vec<(i32, i32)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Placement {
    x: i32,
    width: i32,
    left: i32,
    right: i32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Clip {
    pub left: i32,
    pub right: i32,
    pub square_left: bool,
    pub capsule: bool,
    pub highlight: bool,
}

impl Placement {
    fn clip(self) -> Clip {
        Clip {
            left: self.left,
            right: self.right,
            highlight: false,
            capsule: false,
            square_left: self.x + self.left == 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Grip {
    Zoom(Corner),
    Move,
    ResizeLeft,
    ResizeRight,
}

#[derive(Clone, Copy)]
pub struct Drag {
    grip: Grip,
    start: i32,
    origin: Placement,
    position: Position,
    offset: i32,
    width: PanelWidth,
}

pub const MAX_ZOOM: u32 = 400;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corner {
    pub left: bool,
    pub top: bool,
    pub origin: RECT,
    pub start: POINT,
    pub zoom: u32,
}

impl Corner {
    pub fn hit(point: POINT, size: SIZE, scale: f32) -> Option<(bool, bool)> {
        let radius = (9. * scale).round() as i32;
        let side = |v: i32, n: i32| {
            if !(0..n).contains(&v) {
                None
            } else if v < radius {
                Some(true)
            } else if v >= n - radius {
                Some(false)
            } else {
                None
            }
        };
        Some((side(point.x, size.cx)?, side(point.y, size.cy)?))
    }
    pub fn target(self, pt: POINT) -> u32 {
        let dx = (pt.x - self.start.x) as f32 * if self.left { -1. } else { 1. };
        let dy = (pt.y - self.start.y) as f32 * if self.top { -1. } else { 1. };
        let w = (self.origin.right - self.origin.left) as f32;
        let h = (self.origin.bottom - self.origin.top) as f32;
        // 沿对角线投影，始终从按下时的尺寸计算，避免逐帧舍入造成漂移。
        let change = (dx * w + dy * h) / (w * w + h * h);
        ((self.zoom as f32 * (1. + change)).round() as u32).clamp(100, MAX_ZOOM)
    }
    pub fn position(self, width: i32, height: i32) -> POINT {
        POINT {
            x: if self.left {
                self.origin.right - width
            } else {
                self.origin.left
            },
            y: if self.top {
                self.origin.bottom - height
            } else {
                self.origin.top
            },
        }
    }
}

impl Drag {
    pub fn corner(self) -> Option<Corner> {
        if let Grip::Zoom(c) = self.grip {
            Some(c)
        } else {
            None
        }
    }

    pub fn resize_float(self, screen_x: i32, scale: f32) -> (i32, PanelWidth) {
        let left = self.grip == Grip::ResizeLeft;
        let dx = (screen_x - self.start) * if left { -1 } else { 1 };
        let width = PanelWidth::clamped((self.width.logical() + dx as f32 / scale).round() as u32);
        (
            self.origin.x
                + if left {
                    self.origin.width - width.pixels(scale)
                } else {
                    0
                },
            width,
        )
    }

    pub fn moving(self) -> bool {
        self.grip == Grip::Move
    }

    fn target(self, screen_x: i32, scale: f32, tray: i32) -> (i32, PanelWidth) {
        let p = self.origin;
        let dx = screen_x - self.start;
        if self.moving() {
            if dx.abs() < (3. * scale).round() as i32 {
                return (self.offset, self.width);
            }
            return (
                self.position.dragged_offset(p.x + dx, tray, p.width, scale),
                self.width,
            );
        }
        let left = self.grip == Grip::ResizeLeft;
        let (delta, hidden, limit) = if left {
            (-dx, p.left, p.x + p.width)
        } else {
            (dx, p.width - p.right, (tray - p.x).max(p.width))
        };
        // 向内拖动时从可见边缘开始，固定另一侧。
        let delta = if delta < 0 { delta - hidden } else { delta };
        let width =
            PanelWidth::clamped((self.width.logical() + delta as f32 / scale).round() as u32)
                .fit(limit, scale);
        let pixels = width.pixels(scale);
        let x = if left { p.x + p.width - pixels } else { p.x };
        (x - self.position.base(tray, pixels), width)
    }
}

pub struct Monitor {
    bar: HWND,
    shell_message: Option<u32>,
    hooks: Vec<HWINEVENTHOOK>,
    buttons: Option<buttons::Buttons>,
    bounds: Bounds,
    applied: Option<Placement>,
    floating: bool,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        for hook in self.hooks.drain(..) {
            // SAFETY: 在安装钩子的窗口线程注销。
            unsafe {
                let _ = UnhookWinEvent(hook);
            }
        }
    }
}

impl Monitor {
    pub fn new(bar: HWND) -> Self {
        let mut hooks = Vec::new();
        // SAFETY: 限定 Explorer 的进程，只监听结构和位置变化。
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(bar, Some(&mut pid));
            if pid != 0 {
                for (first, last) in [
                    (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
                    (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
                ] {
                    let hook = SetWinEventHook(
                        first,
                        last,
                        None,
                        Some(on_event),
                        pid,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    );
                    if !hook.is_invalid() {
                        hooks.push(hook);
                    }
                }
            }
        }
        Self {
            bar,
            shell_message: None,
            hooks,
            buttons: None,
            bounds: Bounds::default(),
            applied: None,
            floating: false,
        }
    }

    pub fn reset_float(&mut self) {
        self.floating = false;
        self.applied = None;
    }

    pub fn bar_rect(&self) -> windows::core::Result<RECT> {
        let mut rect = RECT::default();
        unsafe {
            GetWindowRect(self.bar, &mut rect)?;
        }
        Ok(rect)
    }

    pub fn float_at(&mut self, x: i32, width: i32) {
        self.floating = true;
        self.applied = Some(Placement {
            x,
            width,
            left: 0,
            right: width,
        });
    }

    // 在任务栏客户区坐标系中计算屏幕中线，兼容任务栏没有占满屏幕的情况。
    fn screen_center_twice(hwnd: HWND, fallback_width: i32) -> i32 {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut origin = POINT::default();
        unsafe {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if GetMonitorInfoW(monitor, &mut info).as_bool()
                && ClientToScreen(hwnd, &mut origin).as_bool()
            {
                return info.rcMonitor.left + info.rcMonitor.right - 2 * origin.x;
            }
        }
        fallback_width
    }

    fn taskbar_bounds(hwnd: HWND) -> windows::core::Result<(RECT, POINT, i32)> {
        let mut bar = RECT::default();
        let mut origin = POINT::default();
        let mut r = RECT::default();
        unsafe {
            GetClientRect(hwnd, &mut bar)?;
            ClientToScreen(hwnd, &mut origin).ok()?;
            let tray = if let Ok(notify) =
                FindWindowExW(Some(hwnd), None, w!("TrayNotifyWnd"), None)
                && GetWindowRect(notify, &mut r).is_ok()
                && r.right > r.left
            {
                (r.left - origin.x).clamp(0, bar.right)
            } else {
                bar.right
            };
            Ok((bar, origin, tray))
        }
    }

    pub fn dock(
        &mut self,
        hwnd: HWND,
        x: i32,
        drag: Drag,
        scale: f32,
    ) -> windows::core::Result<()> {
        let mut drag = drag;
        drag.origin.width = drag.width.pixels(scale);
        let (bar, _, tray) = Self::taskbar_bounds(self.bar)?;
        self.bounds.bar = bar.right;
        self.bounds.tray = tray;
        // 释放后由 update 异步取得最新按钮，不用悬浮前的遮挡位置否决落点。
        self.bounds.occupied.clear();
        self.bounds.offset = self
            .bounds
            .position
            .dragged_offset(x, tray, drag.origin.width, scale);
        self.place(hwnd, drag.origin.width, false).map(|_| ())
    }

    pub fn needs_resize(&self, width: i32) -> bool {
        self.applied.is_some_and(|p| p.width != width)
    }

    pub fn clip(&self) -> Clip {
        let mut clip = self.applied.map(Placement::clip).unwrap_or_default();
        if self.floating {
            clip.square_left = false;
            clip.highlight = true;
        }
        clip
    }

    pub fn visible(&self) -> bool {
        self.applied.is_some_and(|p| p.right > p.left)
    }

    pub fn invalidate(&mut self) {
        if let Some(buttons) = &mut self.buttons {
            buttons.invalidate();
        }
    }

    pub fn shell_changed(&self, msg: &MSG) -> bool {
        self.shell_message == Some(msg.message)
            && matches!(
                msg.wParam.0 as u32,
                HSHELL_WINDOWCREATED
                    | HSHELL_WINDOWDESTROYED
                    | HSHELL_WINDOWREPLACED
                    | HSHELL_MONITORCHANGED
            )
    }

    pub fn stop_shell_events(&mut self, hwnd: HWND) {
        if self.shell_message.take().is_some() {
            // SAFETY: 释放本窗口自己的 Shell 通知注册。
            unsafe {
                let _ = DeregisterShellHookWindow(hwnd);
            }
        }
    }

    pub fn update(
        &mut self,
        hwnd: HWND,
        layout: Layout,
        refresh: bool,
    ) -> windows::core::Result<bool> {
        if !layout.taskbar_first || layout.floating.is_some() {
            self.stop_shell_events(hwnd);
            self.buttons = None;
        } else if self.buttons.is_none() {
            // 部分任务栏增删按钮只发送窗口生命周期通知，不触发 UIA 布局事件。
            // SAFETY: 仅向当前线程持有的面板窗口注册系统消息。
            unsafe {
                let id = RegisterWindowMessageW(w!("SHELLHOOK"));
                if id != 0 && RegisterShellHookWindow(hwnd).as_bool() {
                    self.shell_message = Some(id);
                }
            }
            self.buttons = Some(buttons::Buttons::new(self.bar));
        }
        let (bar, origin, tray) = Self::taskbar_bounds(self.bar)?;
        let mut panel = RECT::default();
        unsafe {
            GetClientRect(hwnd, &mut panel)?;
        }
        if bar.right < panel.right {
            return Ok(false);
        }
        let position = layout.position.resolve();
        let occupied = if let Some(buttons) = &mut self.buttons {
            let Some(rects) = buttons.read(refresh) else {
                return Ok(false);
            };
            occupied_ranges(self.bar, origin, bar, rects)
        } else {
            Vec::new()
        };
        self.bounds = Bounds {
            position,
            offset: layout.taskbar_offset,
            bar: bar.right,
            tray,
            height: panel.bottom,
            occupied,
        };
        self.place(hwnd, panel.right, false)
    }

    pub fn zoom_drag(&self, corner: Corner, width: PanelWidth) -> Option<Drag> {
        Some(Drag {
            grip: Grip::Zoom(corner),
            start: corner.start.x,
            origin: self.applied?,
            position: self.bounds.position,
            offset: self.bounds.offset,
            width,
        })
    }

    pub fn drag_at(
        &self,
        local: POINT,
        height: f32,
        screen_x: i32,
        width: PanelWidth,
        scale: f32,
    ) -> Option<Drag> {
        let p = self.applied?;
        let x = local.x;
        if x < p.left || x >= p.right {
            return None;
        }
        let position = self.bounds.position;
        let edge = (EDGE * scale).round() as i32;
        let grip = if (self.floating || p.x > 0) && x - p.left < edge {
            Grip::ResizeLeft
        } else if (self.floating || p.x + p.width < self.bounds.tray) && p.right - x <= edge {
            Grip::ResizeRight
        } else if cover_hit(local, height, scale) {
            Grip::Move
        } else {
            return None;
        };
        Some(Drag {
            grip,
            start: screen_x,
            origin: p,
            position,
            offset: self.bounds.offset,
            width,
        })
    }

    pub fn drag_to(&mut self, drag: Drag, screen_x: i32, scale: f32) -> PanelWidth {
        let (offset, width) = drag.target(screen_x, scale, self.bounds.tray);
        self.bounds.offset = offset;
        width
    }

    pub fn taskbar_offset(&self) -> Option<i32> {
        (!self.floating).then_some(self.bounds.offset)
    }

    pub fn set_dock_position(&mut self, layout: Layout) {
        self.bounds.position = layout.position.resolve();
        self.bounds.offset = layout.taskbar_offset;
    }

    pub fn finish_drag(&mut self, drag: Drag, mut layout: Layout, width: PanelWidth) -> Layout {
        layout.width = width;
        if let Some(offset) = self.taskbar_offset() {
            layout.taskbar_offset = offset;
            if drag.moving()
                && let Some(p) = self.applied
            {
                let center = Self::screen_center_twice(self.bar, self.bounds.bar);
                layout.anchor_at(
                    p.x,
                    (self.bounds.tray - p.width).max(0),
                    2 * p.x + p.width - center,
                );
                self.bounds.position = layout.position.resolve();
                self.bounds.offset = layout.taskbar_offset;
            }
        }
        layout
    }

    // 拖动期间复用最近一次任务栏查询，不为每个鼠标事件重新枚举图标。
    pub fn place(&mut self, hwnd: HWND, width: i32, moving: bool) -> windows::core::Result<bool> {
        let bounds = &mut self.bounds;
        // 允许向两端越界，但保留可拖动的封面区域。屏幕变化时不改写用户偏移。
        let visible = bounds.height.clamp(1, width);
        let x = (bounds.position.base(bounds.tray, width) + bounds.offset)
            .clamp(-visible / 2, (bounds.bar - visible).max(0));
        let (left, right) = if moving {
            (0, width)
        } else {
            bounds.position.clip(x, width, &mut bounds.occupied)
        };
        let placement = Placement {
            x,
            width,
            left,
            right,
        };
        if self.applied == Some(placement) {
            return Ok(false);
        }
        // SAFETY: 只移动和缩放当前面板。可见范围与圆角由分层窗口的像素透明度控制。
        unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                x,
                0,
                width,
                bounds.height,
                SWP_NOACTIVATE,
            )?;
        }
        self.applied = Some(placement);
        Ok(true)
    }
}

fn occupied_ranges(bar: HWND, origin: POINT, bounds: RECT, buttons: &[RECT]) -> Vec<(i32, i32)> {
    struct Search {
        pid: u32,
        rects: Vec<RECT>,
    }
    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumChildWindows 同步调用，搜索对象在枚举期间有效。
        unsafe {
            let search = &mut *(data.0 as *mut Search);
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == search.pid && IsWindowVisible(hwnd).as_bool() {
                let mut class = [0; 128];
                let len = GetClassNameW(hwnd, &mut class) as usize;
                let name = String::from_utf16_lossy(&class[..len]);
                let mut r = RECT::default();
                if !name.starts_with("Windows.UI.")
                    && name != "Intermediate D3D Window"
                    && GetWindowRect(hwnd, &mut r).is_ok()
                {
                    search.rects.push(r);
                }
            }
        }
        BOOL(1)
    }
    let mut search = Search {
        pid: 0,
        rects: buttons.to_vec(),
    };
    // SAFETY: 借用只持续到同步枚举完成。
    unsafe {
        GetWindowThreadProcessId(bar, Some(&mut search.pid));
        let _ = EnumChildWindows(Some(bar), Some(collect), LPARAM((&raw mut search) as isize));
    }
    search
        .rects
        .into_iter()
        .filter_map(|r| {
            let (l, rgt) = (r.left - origin.x, r.right - origin.x);
            (l >= -2
                && rgt <= bounds.right + 2
                && r.top >= origin.y - 2
                && r.bottom <= origin.y + bounds.bottom + 2
                && rgt > l
                && r.bottom > r.top)
                .then_some((l.max(0), rgt.min(bounds.right)))
        })
        .collect()
}

#[cfg(test)]
#[path = "../tests/unit/layout.rs"]
mod tests;
