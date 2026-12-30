use cpui_desktop::{TrayItem, TrayMenu};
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
use windows_registry::{CURRENT_USER, Key};

mod buttons;

pub const COVER_LEFT: f32 = 14.;
pub const HANDLE: f32 = 6.;
pub const HANDLE_LEFT: f32 = (COVER_LEFT - HANDLE) / 2.;
const EDGE: f32 = 6.;
const SNAP: f32 = 10.;
const FULL_RANGE: u32 = 100_000;

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum Position {
    #[default]
    Auto,
    Left,
    Right,
    Custom(u32),
}
use Position::*;
const POSITIONS: [(Position, &str, &str); 3] = [
    (Auto, "auto", "自动"),
    (Left, "left", "居左"),
    (Right, "right", "居右"),
];

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum BackgroundStyle {
    #[default]
    Cover,
    Transparent,
    Blur,
}

const BACKGROUNDS: [(BackgroundStyle, &str, &str, &str); 3] = [
    (
        BackgroundStyle::Cover,
        "cover",
        "background-cover",
        "模糊封面",
    ),
    (
        BackgroundStyle::Transparent,
        "transparent",
        "background-transparent",
        "透明",
    ),
    (BackgroundStyle::Blur, "blur", "background-blur", "背景模糊"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PanelWidth(u32);

impl Default for PanelWidth {
    fn default() -> Self {
        Self(240)
    }
}

impl PanelWidth {
    pub const MAX: Self = Self(480);
    const RANGE: std::ops::RangeInclusive<u32> = 190..=Self::MAX.0;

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
pub struct DragLocks {
    pub position: bool,
    pub width: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Layout {
    pub floating: Option<(i32, i32)>,
    position: Position,
    pub width: PanelWidth,
    taskbar_first: bool,
    pub progress_top: bool,
    pub background: BackgroundStyle,
    pub lyrics_hidden: bool,
    pub locks: DragLocks,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            position: Auto,
            floating: None,
            width: PanelWidth::default(),
            taskbar_first: false,
            progress_top: true,
            background: BackgroundStyle::default(),
            lyrics_hidden: false,
            locks: DragLocks::default(),
        }
    }
}

const KEY: &str = concat!(r"Software\", env!("LYRLET_ID"));
impl Layout {
    pub fn load() -> Self {
        CURRENT_USER
            .open(KEY)
            .map(|key| Self::read(&key))
            .unwrap_or_default()
    }

    fn read(key: &Key) -> Self {
        let mut layout = Self::default();
        if let Ok(coords) = key.get_string("floating")
            && let Some((x, y)) = coords.split_once(',')
        {
            layout.floating = x.parse().ok().zip(y.parse().ok());
        }
        if let Ok(value) = key.get_string("position") {
            layout.position = if value == "custom" {
                key.get_u32("panelOffset")
                    .ok()
                    .filter(|&v| v <= FULL_RANGE)
                    .map_or(Auto, Custom)
            } else {
                POSITIONS
                    .iter()
                    .find(|p| p.1 == value)
                    .map_or(Auto, |p| p.0)
            };
        }
        if let Ok(width) = key.get_u32("panelWidth")
            && PanelWidth::RANGE.contains(&width)
        {
            layout.width = PanelWidth(width);
        }
        // 未单独设置位置或宽度时，使用统一的拖动锁定值。
        let legacy = key.get_u32("dragLocked").unwrap_or(0);
        layout.locks = DragLocks {
            position: key.get_u32("positionLocked").unwrap_or(legacy) == 1,
            width: key.get_u32("widthLocked").unwrap_or(legacy) == 1,
        };
        layout.lyrics_hidden = key.get_u32("lyricsHidden").unwrap_or(0) == 1;
        if let Ok(value) = key.get_string("progressPosition") {
            layout.progress_top = value != "bottom";
        }
        layout.background = key
            .get_string("backgroundStyle")
            .ok()
            .and_then(|v| BACKGROUNDS.iter().find(|b| b.1 == v).map(|b| b.0))
            .unwrap_or_default();
        layout.taskbar_first = key.get_string("occlusion").is_ok_and(|v| v == "taskbar");
        layout
    }

    pub fn save(self) -> windows_registry::Result<()> {
        self.write(&CURRENT_USER.create(KEY)?)
    }

    fn write(self, key: &Key) -> windows_registry::Result<()> {
        let id = if let Custom(offset) = self.position {
            key.set_u32("panelOffset", offset)?;
            "custom"
        } else {
            POSITIONS.iter().find(|p| p.0 == self.position).unwrap().1
        };
        key.set_string("position", id)?;
        key.set_string(
            "floating",
            self.floating
                .map(|(x, y)| format!("{x},{y}"))
                .unwrap_or_default(),
        )?;
        key.set_u32("lyricsHidden", u32::from(self.lyrics_hidden))?;
        key.set_u32("panelWidth", self.width.0)?;
        key.set_u32("positionLocked", u32::from(self.locks.position))?;
        key.set_u32("widthLocked", u32::from(self.locks.width))?;
        key.set_string(
            "progressPosition",
            if self.progress_top { "top" } else { "bottom" },
        )?;
        key.set_string(
            "backgroundStyle",
            BACKGROUNDS
                .iter()
                .find(|b| b.0 == self.background)
                .unwrap()
                .1,
        )?;
        key.set_string(
            "occlusion",
            if self.taskbar_first {
                "taskbar"
            } else {
                "component"
            },
        )
    }

    pub fn menu(self, menu: TrayMenu) -> TrayMenu {
        let mut positions = TrayMenu::new();
        for (position, id, label) in POSITIONS {
            positions = positions.item(
                TrayItem::new(id, label)
                    .checked(self.floating.is_none() && self.position == position),
            );
        }
        positions = positions.item(
            TrayItem::new(
                "custom",
                if self.floating.is_some() {
                    "桌面悬浮"
                } else {
                    "自定义"
                },
            )
            .checked(self.floating.is_some() || matches!(self.position, Custom(_)))
            .disabled(true),
        );
        menu.submenu("面板位置", positions)
            .submenu(
                "允许拖动",
                TrayMenu::new()
                    .item(TrayItem::new("lock-position", "位置").checked(!self.locks.position))
                    .item(TrayItem::new("lock-width", "宽度").checked(!self.locks.width)),
            )
            .submenu(
                "遮挡策略",
                TrayMenu::new()
                    .item(TrayItem::new("component", "面板优先").checked(!self.taskbar_first))
                    .item(TrayItem::new("taskbar", "任务栏优先").checked(self.taskbar_first)),
            )
            .submenu(
                "进度条位置",
                TrayMenu::new()
                    .item(TrayItem::new("progress-top", "顶部").checked(self.progress_top))
                    .item(TrayItem::new("progress-bottom", "底部").checked(!self.progress_top)),
            )
            .submenu(
                "背景样式",
                BACKGROUNDS
                    .iter()
                    .fold(TrayMenu::new(), |menu, (style, _, id, label)| {
                        menu.item(TrayItem::new(*id, *label).checked(self.background == *style))
                    }),
            )
            .item(TrayItem::new("lyrics", "显示歌词").checked(!self.lyrics_hidden))
    }

    pub fn select(&mut self, id: &str) {
        match id {
            "lyrics" => self.lyrics_hidden = !self.lyrics_hidden,
            "lock-position" => self.locks.position = !self.locks.position,
            "lock-width" => self.locks.width = !self.locks.width,
            "progress-top" => self.progress_top = true,
            "progress-bottom" => self.progress_top = false,
            "component" => self.taskbar_first = false,
            "taskbar" => self.taskbar_first = true,
            _ => {
                if let Some((style, ..)) = BACKGROUNDS.iter().find(|b| b.2 == id) {
                    self.background = *style;
                } else if let Some(p) = POSITIONS.iter().find(|p| p.1 == id) {
                    self.floating = None;
                    self.position = p.0;
                }
            }
        }
    }
}

impl Position {
    fn resolve(self) -> Self {
        if self != Auto {
            return self;
        }
        let alignment = CURRENT_USER
            .open(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced")
            .and_then(|key| key.get_u32("TaskbarAl"))
            .unwrap_or(1);
        if alignment == 0 { Right } else { Left }
    }
    fn custom(x: i32, span: i32) -> Self {
        Custom((x.clamp(0, span) as f64 * FULL_RANGE as f64 / span.max(1) as f64).round() as u32)
    }

    fn x(self, bar: i32, tray: i32, width: i32) -> i32 {
        match self {
            Right => (tray - width).clamp(0, bar - width),
            Custom(offset) => ((tray.min(bar) - width).max(0) as f64 * offset as f64
                / FULL_RANGE as f64)
                .round() as i32,
            _ => 0,
        }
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
                    Left | Auto | Custom(_) => return (cursor, end),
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
}

impl Placement {
    fn clip(self) -> Clip {
        Clip {
            left: self.left,
            right: self.right,
            square_left: self.x + self.left == 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Grip {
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
    width: PanelWidth,
}

impl Drag {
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

    fn target(self, screen_x: i32, scale: f32, tray: i32) -> (Position, PanelWidth) {
        let p = self.origin;
        let dx = screen_x - self.start;
        if self.moving() {
            if dx.abs() < (3. * scale).round() as i32 {
                return (self.position, self.width);
            }
            let x = p.x + dx;
            let span = (tray - p.width).max(0);
            let snap = (SNAP * scale).round() as i32;
            let position = if x <= snap {
                Left
            } else if x >= span - snap {
                Right
            } else {
                Position::custom(x, span)
            };
            return (position, self.width);
        }
        let left = self.grip == Grip::ResizeLeft;
        let (delta, hidden, limit) = if left {
            (-dx, p.left, p.x + p.width)
        } else {
            (dx, p.width - p.right, tray - p.x)
        };
        // 向内拖动时从可见边缘开始，固定另一侧。
        let delta = if delta < 0 { delta - hidden } else { delta };
        let width =
            PanelWidth::clamped((self.width.logical() + delta as f32 / scale).round() as u32)
                .fit(limit, scale);
        let position = if matches!(self.position, Custom(_)) {
            let pixels = width.pixels(scale);
            let x = if left { p.x + p.width - pixels } else { p.x };
            Position::custom(x, (tray - pixels).max(0))
        } else {
            self.position
        };
        (position, width)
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

    pub fn dock(
        &mut self,
        hwnd: HWND,
        x: i32,
        drag: Drag,
        scale: f32,
    ) -> windows::core::Result<()> {
        let span = (self.bounds.tray - drag.origin.width).max(0);
        let snap = (SNAP * scale).round() as i32;
        self.bounds.position = if x <= snap {
            Left
        } else if x >= span - snap {
            Right
        } else {
            Position::custom(x, span)
        };
        self.end_move(hwnd, drag, scale)
    }

    pub fn needs_resize(&self, width: i32) -> bool {
        self.applied.is_some_and(|p| p.width != width)
    }

    pub fn clip(&self) -> Clip {
        let mut clip = self.applied.map(Placement::clip).unwrap_or_default();
        if self.floating {
            clip.square_left = false;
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
        let mut bar = RECT::default();
        let mut panel = RECT::default();
        let mut origin = POINT::default();
        // SAFETY: 句柄由当前窗口持有，坐标统一转换为任务栏客户区物理像素。
        unsafe {
            GetClientRect(self.bar, &mut bar)?;
            GetClientRect(hwnd, &mut panel)?;
            ClientToScreen(self.bar, &mut origin).ok()?;
        }
        if bar.right < panel.right {
            return Ok(false);
        }
        let position = layout.position.resolve();
        let mut tray = bar.right;
        {
            let mut r = RECT::default();
            // SAFETY: 只查询当前主任务栏下的通知区域。
            unsafe {
                if let Ok(notify) = FindWindowExW(Some(self.bar), None, w!("TrayNotifyWnd"), None)
                    && GetWindowRect(notify, &mut r).is_ok()
                    && r.right > r.left
                {
                    tray = (r.left - origin.x).clamp(0, bar.right);
                }
            }
        }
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
            bar: bar.right,
            tray,
            height: panel.bottom,
            occupied,
        };
        self.place(hwnd, panel.right, false)
    }

    pub fn drag_at(
        &self,
        x: i32,
        screen_x: i32,
        width: PanelWidth,
        scale: f32,
        locks: DragLocks,
    ) -> Option<Drag> {
        let p = self.applied?;
        if x < p.left || x >= p.right {
            return None;
        }
        let position = self.bounds.position;
        let edge = (EDGE * scale).round() as i32;
        let left_edge = if locks.position {
            edge
        } else {
            (HANDLE_LEFT * scale).round() as i32
        };
        let grip = if !locks.position
            && x >= (HANDLE_LEFT * scale).round() as i32
            && x < ((HANDLE_LEFT + HANDLE) * scale).round() as i32
        {
            Grip::Move
        } else if locks.width {
            return None;
        } else if (self.floating || position != Left) && x - p.left < left_edge {
            Grip::ResizeLeft
        } else if (self.floating || position != Right) && p.right - x <= edge {
            Grip::ResizeRight
        } else {
            return None;
        };
        Some(Drag {
            grip,
            start: screen_x,
            origin: p,
            position,
            width,
        })
    }

    pub fn drag_to(&mut self, drag: Drag, screen_x: i32, scale: f32) -> PanelWidth {
        let (position, width) = drag.target(screen_x, scale, self.bounds.tray);
        self.bounds.position = position;
        width
    }

    pub fn end_move(&mut self, hwnd: HWND, drag: Drag, scale: f32) -> windows::core::Result<()> {
        let b = &mut self.bounds;
        let width = drag.origin.width;
        let x = b.position.x(b.bar, b.tray, width);
        // 任务栏优先时，不能将手柄放在已被图标占用的位置。
        let (left, right) = b.position.clip(x, width, &mut b.occupied);
        if left > (HANDLE_LEFT * scale).round() as i32
            || right < ((HANDLE_LEFT + HANDLE) * scale).round() as i32
        {
            b.position = drag.position;
        }
        self.place(hwnd, width, false)?;
        Ok(())
    }

    pub fn finish_drag(&self, drag: Drag, mut layout: Layout, width: PanelWidth) -> Layout {
        layout.width = width;
        if !self.floating && self.bounds.position != drag.position {
            layout.position = self.bounds.position;
        }
        layout
    }

    // 拖动期间复用最近一次任务栏查询，不为每个鼠标事件重新枚举图标。
    pub fn place(&mut self, hwnd: HWND, width: i32, moving: bool) -> windows::core::Result<bool> {
        let bounds = &mut self.bounds;
        let x = bounds.position.x(bounds.bar, bounds.tray, width);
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
mod tests {
    use super::*;

    #[test]
    fn preferences_round_trip_and_invalid_values_fall_back() -> windows_registry::Result<()> {
        let tx = windows_registry::Transaction::new()?;
        let key = CURRENT_USER
            .options()
            .read()
            .write()
            .create()
            .transaction(&tx)
            .open(r"Software\LyrletLayoutTest")?;
        let layout = Layout {
            position: Right,
            floating: Some((-1250, 150)),
            width: PanelWidth(325),
            taskbar_first: true,
            progress_top: true,
            background: BackgroundStyle::Blur,
            lyrics_hidden: true,
            locks: DragLocks {
                position: true,
                width: false,
            },
        };
        key.set_u32("dragLocked", 1)?;
        assert_eq!(
            Layout::read(&key).locks,
            DragLocks {
                position: true,
                width: true
            }
        );
        layout.write(&key)?;
        assert_eq!(Layout::read(&key), layout);
        let custom = Layout {
            position: Custom(35791),
            floating: None,
            ..layout
        };
        custom.write(&key)?;
        assert_eq!(Layout::read(&key), custom);
        key.set_u32("panelOffset", FULL_RANGE + 1)?;
        assert_eq!(Layout::read(&key).position, Auto);
        key.set_string("progressPosition", "invalid")?;
        key.set_string("position", "center")?;
        key.set_u32("panelWidth", u32::MAX)?;
        key.set_string("occlusion", "invalid")?;
        key.set_u32("lyricsHidden", 0)?;
        key.set_u32("positionLocked", 2)?;
        key.set_u32("widthLocked", 2)?;
        key.set_string("backgroundStyle", "invalid")?;
        assert_eq!(Layout::read(&key), Layout::default());
        Ok(())
    }

    #[test]
    fn menu_choices_are_independent() {
        let mut layout = Layout::default();
        for (p, id, _) in POSITIONS {
            layout.select(id);
            layout.select("taskbar");
            assert_eq!(layout.position, p);
            assert!(layout.taskbar_first);
            layout.select("component");
            assert_eq!(layout.position, p);
            assert!(!layout.taskbar_first);
        }
        layout.select("lyrics");
        assert!(layout.lyrics_hidden);
        layout.select("lyrics");
        assert!(!layout.lyrics_hidden);
        layout.select("lock-position");
        assert!(layout.locks.position && !layout.locks.width);
        layout.select("lock-width");
        assert!(layout.locks.position && layout.locks.width);
        layout.select("lock-position");
        assert!(!layout.locks.position && layout.locks.width);
        layout.select("lock-width");
        assert_eq!(layout.locks, DragLocks::default());
        assert!(layout.progress_top);
        layout.select("progress-bottom");
        assert!(!layout.progress_top);
        assert_eq!(layout.position, Right);
        layout.select("progress-top");
        assert!(layout.progress_top);
        for (style, _, id, _) in BACKGROUNDS {
            layout.select(id);
            assert_eq!(layout.background, style);
        }
        assert_eq!(layout.background, BackgroundStyle::Blur);
        layout.select("background-cover");
        layout.select("auto");
        assert_eq!(layout, Layout::default());
    }

    #[test]
    fn defaults_match_expected_appearance_and_behavior() {
        let layout = Layout::default();
        assert_eq!(layout.position, Auto);
        assert!(layout.progress_top);
        assert_eq!(layout.background, BackgroundStyle::Cover);
        assert!(!layout.locks.position && !layout.locks.width);
    }

    #[test]
    fn only_the_visible_screen_left_edge_is_square() {
        for (x, left, square) in [
            (0, 0, true),
            (0, 20, false),
            (80, 0, false),
            (1300, 0, false),
        ] {
            let placement = Placement {
                x,
                width: 300,
                left,
                right: 300,
            };
            assert_eq!(placement.clip().square_left, square);
        }
    }

    #[test]
    fn dragging_tracks_the_exposed_edge_at_fractional_dpi() {
        let width = PanelWidth::default();
        for (position, grip, sign) in [(Left, Grip::ResizeRight, 1), (Right, Grip::ResizeLeft, -1)]
        {
            let origin = Placement {
                x: position.x(1920, 1600, 300),
                width: 300,
                left: 0,
                right: 300,
            };
            let drag = Drag {
                start: 500,
                width,
                grip,
                position,
                origin,
            };
            let at = |delta| drag.target(500 + delta * sign, 1.25, 1600).1;
            assert_eq!(at(50), PanelWidth(280));
            assert_eq!(at(-500), PanelWidth(190));
            assert_eq!(at(500), PanelWidth(480));
            let clipped = Drag {
                origin: Placement {
                    left: 25,
                    right: 275,
                    ..origin
                },
                ..drag
            };
            assert_eq!(clipped.target(500, 1.25, 1600).1, width);
            assert_eq!(
                clipped.target(500 - 25 * sign, 1.25, 1600).1,
                PanelWidth(200)
            );
        }
    }

    #[test]
    fn moving_snaps_and_resizing_keeps_the_opposite_edge_fixed() {
        let drag = Drag {
            start: 600,
            width: PanelWidth::default(),
            grip: Grip::Move,
            position: Custom(FULL_RANGE / 2),
            origin: Placement {
                x: 500,
                width: 300,
                left: 0,
                right: 300,
            },
        };
        let at = |x| drag.target(x, 1.25, 1300).0;
        assert_eq!(at(112), Left);
        assert_eq!(at(1088), Right);
        assert_eq!(at(602), drag.position);
        assert_eq!(at(350), Custom(FULL_RANGE / 4));
        assert_eq!(at(350).x(2400, 2300, 300), 500);
        for (grip, x, expected) in [(Grip::ResizeLeft, 550, 450), (Grip::ResizeRight, 650, 500)] {
            let (position, width) = Drag { grip, ..drag }.target(x, 1.25, 1300);
            assert_eq!(width, PanelWidth(280));
            assert_eq!(position.x(1920, 1300, width.pixels(1.25)), expected);
        }
    }

    #[test]
    fn positions_use_client_and_tray_bounds() {
        assert_eq!(Left.x(1920, 1600, 300), 0);
        assert_eq!(Right.x(1920, 1600, 300), 1300);
        assert_eq!(Right.x(1920, 1920, 300), 1620);
        assert_eq!(Right.x(320, 210, 300), 0);
    }

    #[test]
    fn clip_preserves_anchor_and_merges_overlaps() {
        let mut ranges = [(240, 280), (100, 121), (160, 185), (115, 135)];
        assert_eq!(Left.clip(100, 200, &mut ranges), (35, 60));
        assert_eq!(Right.clip(100, 200, &mut ranges), (180, 200));
        assert_eq!(Left.clip(100, 200, &mut [(0, 400)]), (0, 0));
        assert_eq!(Right.clip(100, 200, &mut []), (0, 200));
        assert_eq!(Right.clip(100, 200, &mut [(270, 320)]), (0, 170));
    }
}
