//! 任务栏窗口的创建、绘制与命中检测。消息循环见 events，悬浮交互见 floating。
use crate::{
    desktop::Desktop,
    layout,
    media::{self, Event, Updates},
    ui::{Panel, Surface},
};
use cpui::{Context, SubpixelOrder, TextAntialias, Theme};
use std::sync::{Arc, mpsc};

use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::{Error, w},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const WAKE: u32 = WM_APP + 1;
const FRAME_TIMER: usize = 1;
const PROGRESS_TIMER: usize = 5;
const LAYOUT_TIMER: usize = 2;
const REMOUNT: u32 = WM_APP + 2;
const DESKTOP_WAKE: u32 = WM_APP + 3;
const CAPTURE_LOST: u32 = WM_APP + 6;
const PANEL_WHEEL: u32 = WM_APP + 7;
const APPEARANCE: u32 = WM_APP + 8;
const MOUSE_LEAVE: u32 = 0x02a3;
const CLASS: windows::core::PCWSTR = w!("LyrletPanel");

mod events;
mod floating;
mod layer;
mod tab;

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: 系统在窗口所属线程调用，像素由分层窗口保留。
    unsafe {
        match msg {
            WM_MOUSEWHEEL => {
                // 滚轮坐标为屏幕坐标，只接收命中可见面板的消息，不转发给任务栏。
                let pt = POINT {
                    x: lp.0 as i16 as i32,
                    y: (lp.0 >> 16) as i16 as i32,
                };
                if WindowFromPoint(pt) == hwnd {
                    let _ = PostMessageW(Some(hwnd), PANEL_WHEEL, wp, lp);
                }
                LRESULT(0)
            }
            WM_RBUTTONDOWN | WM_RBUTTONUP | WM_CONTEXTMENU => LRESULT(0),
            WM_CAPTURECHANGED => {
                let _ = PostMessageW(Some(hwnd), CAPTURE_LOST, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            // 光标由消息循环按照当前可见边缘选择，避免父任务栏重置光标。
            WM_SETCURSOR => LRESULT(1),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_CLOSE => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
                let _ = PostThreadMessageW(GetCurrentThreadId(), APPEARANCE, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            WM_DESTROY | WM_DPICHANGED_AFTERPARENT | WM_DISPLAYCHANGE => {
                let _ = PostThreadMessageW(
                    GetCurrentThreadId(),
                    REMOUNT,
                    WPARAM(hwnd.0 as usize),
                    LPARAM(0),
                );
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

struct Window {
    child: HWND,
    bar_scale: f32,
    desktop_zoom: u32,
    desktop_dpi: f32,
    zoom_limit: u32,
    logical_height: f32,
    height: i32,
    grab: POINT,
    float: Option<floating::Float>,
    desktop_capsule: bool,
    edge_auto_hide: bool,
    tab_width: u32,
    behavior: floating::Behavior,
    surface: Surface,
    layer: layer::Layer,
    shadow: Option<layer::Shadow>,
    shadow_opacity: u32,
    monitor: layout::Monitor,
    hwnd: HWND,
    scale: f32,
    frame_ms: Option<u32>,
    progress_timer: bool,
    drag: Option<layout::Drag>,
}
impl Drop for Window {
    fn drop(&mut self) {
        self.behavior.tab_watch = None;
        // SAFETY: 只销毁本线程创建且仍有效的子窗口。
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                self.monitor.stop_shell_events(self.child);
                let _ = DestroyWindow(self.hwnd);
            }
            if self.child != self.hwnd && IsWindow(Some(self.child)).as_bool() {
                let _ = DestroyWindow(self.child);
            }
        }
    }
}

impl Window {
    fn attach(instance: HINSTANCE, panel: &mut Panel) -> Result<Option<Self>> {
        // SAFETY: 父句柄仅借用，窗口类已在当前进程注册。
        unsafe {
            let Ok(parent) = FindWindowW(w!("Shell_TrayWnd"), None) else {
                return Ok(None);
            };
            let mut rect = RECT::default();
            GetClientRect(parent, &mut rect)?;
            let scale = GetDpiForWindow(parent) as f32 / 96.;
            panel.width = panel.width.fit(rect.right, scale);
            let width = panel.width.pixels(scale);
            if scale <= 0. || rect.right < width || rect.bottom <= 0 || rect.bottom > rect.right {
                return Ok(None);
            }
            panel.height = rect.bottom as f32 / scale;
            let surface = Surface::new(panel.height, scale)?;
            let layer = layer::Layer::new(layout::PanelWidth::MAX.pixels(scale), rect.bottom)?;
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_LAYERED,
                CLASS,
                &windows::core::HSTRING::from(crate::desktop::NAME),
                WS_CHILD | WS_CLIPSIBLINGS,
                0,
                0,
                width,
                rect.bottom,
                Some(parent),
                None,
                Some(instance),
                None,
            )?;
            let window = Self {
                child: hwnd,
                bar_scale: scale,
                desktop_zoom: 100,
                desktop_dpi: scale,
                zoom_limit: layout::MAX_ZOOM,
                logical_height: panel.height,
                height: rect.bottom,
                grab: POINT::default(),
                float: None,
                desktop_capsule: false,
                behavior: floating::Behavior::default(),
                edge_auto_hide: layout::Layout::default().edge_auto_hide,
                tab_width: layout::Layout::default().tab_width,
                surface,
                layer,
                shadow: None,
                shadow_opacity: 0,
                monitor: layout::Monitor::new(parent),
                hwnd,
                scale,
                frame_ms: None,
                progress_timer: false,
                drag: None,
            };
            if GetAncestor(hwnd, GA_PARENT) != parent
                || GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CHILD.0 == 0
            {
                return Err("任务栏挂载失败".into());
            }
            Ok(Some(window))
        }
    }

    fn render(
        &mut self,
        ctx: &mut Context,
        panel: &mut Panel,
        region: Option<cpui::Rect>,
        enabled: bool,
    ) -> Result<()> {
        if self.collapsed() || self.behavior.hidden {
            return Ok(());
        }
        let capsule = self.desktop_capsule && self.float.is_some();
        let cover_only = self.behavior.compact && self.behavior.folded == 1.;
        let shape_changed = panel.capsule != capsule || panel.cover_only != cover_only;
        panel.cover_only = cover_only;
        panel.height = if cover_only {
            self.height as f32 / self.scale
        } else {
            self.logical_height
        };
        panel.capsule = capsule;
        panel.resizing = !panel.moving && self.drag.is_some_and(|d| !d.moving());
        panel.advance(std::time::Instant::now());
        let width = panel.width.pixels(self.scale);
        let resizing = self.monitor.needs_resize(width);
        let mut region = if resizing || shape_changed {
            None
        } else {
            region
        };
        let active = enabled && panel.session.is_some();
        if resizing || (active && self.monitor.visible()) {
            region = self
                .surface
                .render(ctx, panel, region.is_some())
                .or(region)
                .map(|r| panel.include_cover(r));
            if let Some(r) = &mut region
                && panel.rotating_cover()
                && self.surface.progress(panel).is_some()
            {
                *r = cpui::Rect::new(
                    0.,
                    0.,
                    (r.x + r.w).max(panel.height).min(panel.width.logical()),
                    panel.height,
                );
            }
        }
        // 先备好完整帧，防止窗口放大时同步绘制仍读到旧尺寸。
        if resizing {
            self.monitor.place(self.hwnd, width, false)?;
        }
        let visible = active && self.monitor.visible();
        // 完全被任务栏按钮挡住的歌名无需滚动。遮挡变化时会重新计算。
        let clip = self.monitor.clip();
        let hidden_title = (clip.left > 0 || clip.right < width)
            && panel.scroll_bounds().is_some_and(|r| {
                (r.x + r.w) * self.scale <= clip.left as f32
                    || r.x * self.scale >= clip.right as f32
            });
        let frame_ms = if visible && !hidden_title && !self.behavior.compact {
            panel.next_frame_ms()
        } else {
            None
        };
        if frame_ms != self.frame_ms {
            // SAFETY: 定时器属于当前子窗口，窗口销毁时系统也会自动清理。
            unsafe {
                if let Some(ms) = frame_ms {
                    if SetTimer(Some(self.hwnd), FRAME_TIMER, ms, None) == 0 {
                        return Err(Error::from_thread().into());
                    }
                } else {
                    KillTimer(Some(self.hwnd), FRAME_TIMER)?;
                }
            }
            self.frame_ms = frame_ms;
        }
        if visible && region.is_none_or(|r| r.w > 0.) {
            let bounds = region.map(|r| RECT {
                left: (r.x * self.scale).floor() as i32,
                top: (r.y * self.scale).floor() as i32,
                right: ((r.x + r.w) * self.scale).ceil() as i32,
                bottom: ((r.y + r.h) * self.scale).ceil() as i32,
            });
            self.present(bounds)?;
        }
        unsafe {
            if region.is_none() && visible != IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
        if self.float.is_some() {
            self.shadow_opacity = if panel.background == layout::BackgroundStyle::Cover {
                100
            } else {
                100 - panel.background_transparency
            };
            if visible {
                self.sync_shadow();
            } else {
                self.shadow = None;
            }
        }
        Ok(())
    }

    fn present(&mut self, dirty: Option<RECT>) -> Result<()> {
        self.layer.present(
            self.hwnd,
            self.surface.snapshot(),
            layout::Clip {
                capsule: self.desktop_capsule && self.float.is_some(),
                right: self.visible_width(),
                ..self.monitor.clip()
            },
            dirty,
            self.surface.is_transparent(),
            if self.behavior.folded > 0. {
                Some(layer::Transition::Fold(self.fold_offset()))
            } else {
                self.slide_offset().map(layer::Transition::Edge)
            },
        )?;
        Ok(())
    }

    fn sync_progress_timer(&mut self, panel: &Panel) -> Result<()> {
        // 已有足够快的歌词或旋转帧时不重复唤醒。独立计时器只提交进度差异。
        let needed = self.frame_ms.is_none_or(|ms| ms > 60)
            && !self.collapsed()
            && !self.behavior.hidden
            && !self.behavior.compact
            && self.monitor.visible()
            && panel.needs_progress_tick(std::time::Instant::now());
        if needed != self.progress_timer {
            unsafe {
                if needed {
                    if SetTimer(Some(self.hwnd), PROGRESS_TIMER, 50, None) == 0 {
                        return Err(Error::from_thread().into());
                    }
                } else {
                    let _ = KillTimer(Some(self.hwnd), PROGRESS_TIMER);
                }
            }
            self.progress_timer = needed;
        }
        Ok(())
    }

    fn progress(&mut self, panel: &Panel) -> Result<()> {
        if !self.collapsed()
            && !self.behavior.hidden
            && !self.behavior.compact
            && self.monitor.visible()
            && panel.session.is_some()
            && let Some([left, top, right, bottom]) = self.surface.progress(panel)
        {
            self.present(Some(RECT {
                left: left as i32,
                top: top as i32,
                right: right as i32,
                bottom: bottom as i32,
            }))?;
        }
        Ok(())
    }

    fn track_leave(&self) {
        unsafe {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                ..Default::default()
            };
            let _ = TrackMouseEvent(&mut track);
        }
    }

    fn pointer(&mut self, msg: &MSG, ctx: &mut Context, panel: &mut Panel) -> Result<bool> {
        if matches!(msg.message, MOUSE_LEAVE | CAPTURE_LOST) {
            self.defer_hide();
        }
        if self.collapsed() {
            if msg.message != WM_MOUSEMOVE || unsafe { WindowFromPoint(msg.pt) } != self.hwnd {
                return Ok(false);
            }
            self.start_slide(false);
            self.track_leave();
            ctx.input.pointer = None;
            return Ok(true);
        }
        // 滑动时控件还未到达最终命中位置。
        if self.slide_offset().is_some()
            && matches!(msg.message, WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP)
        {
            return Ok(false);
        }
        let x = msg.lParam.0 as i16 as i32;
        let local = POINT {
            x,
            y: (msg.lParam.0 >> 16) as i16 as i32,
        };
        let size = SIZE {
            cx: panel.width.pixels(self.scale),
            cy: self.height,
        };
        // 胶囊的四个矩形顶点透明，沿可见圆弧保留斜向缩放区域。
        let corner_scale = if self.desktop_capsule {
            self.desktop_dpi.max(size.cy as f32 / 36.)
        } else {
            self.desktop_dpi
        };
        let grip = if panel.showing_volume() {
            None
        } else if let Some(f) = &self.float
            && let Some((left, top)) = layout::Corner::hit(local, size, corner_scale)
        {
            let (x, y) = f.position;
            self.monitor.zoom_drag(
                layout::Corner {
                    left,
                    top,
                    start: msg.pt,
                    zoom: self.desktop_zoom,
                    origin: RECT {
                        left: x,
                        top: y,
                        right: x + size.cx,
                        bottom: y + size.cy,
                    },
                },
                panel.width,
            )
        } else {
            self.monitor
                .drag_at(local, panel.height, msg.pt.x, panel.width, self.scale)
        };
        if msg.message == WM_MOUSEMOVE {
            let cursor = match self.drag.or(grip.filter(|_| !ctx.input.down)) {
                Some(drag) if drag.moving() => IDC_HAND,
                Some(drag) => match drag.corner() {
                    Some(c) if c.left == c.top => IDC_SIZENWSE,
                    Some(_) => IDC_SIZENESW,
                    None => IDC_SIZEWE,
                },
                None if panel.slider_hit(
                    x as f32 / self.scale,
                    (msg.lParam.0 >> 16) as i16 as f32 / self.scale,
                ) =>
                {
                    IDC_HAND
                }
                None => IDC_ARROW,
            };
            // SAFETY: 系统共享光标，无需销毁。
            unsafe {
                let cursor = LoadCursorW(None, cursor)?;
                if GetCursor() != cursor {
                    SetCursor(Some(cursor));
                }
            }
        }
        // 拖动不向 CPUI 传递按下和释放，防止鼠标经过时触发媒体按钮。
        if msg.message == WM_LBUTTONDOWN
            && let Some(drag) = grip
        {
            ctx.input.pointer = None;
            panel.moving = drag.moving();
            self.grab = POINT {
                x: x + self.fold_offset(),
                y: (msg.lParam.0 >> 16) as i16 as i32,
            };
            self.drag = Some(drag);
            unsafe {
                SetCapture(self.hwnd);
            }
            return Ok(true);
        }
        if msg.message == CAPTURE_LOST {
            if unsafe { GetCapture() } != self.hwnd {
                if let Some(drag) = self.drag.take() {
                    panel.moving = false;
                    if let Some(f) = &self.float {
                        let (x, y) = f.position;
                        self.float_to(
                            POINT { x, y },
                            POINT { x, y },
                            panel.width,
                            floating::Placement::Released,
                        )?;
                    } else if drag.moving() {
                        self.monitor
                            .place(self.hwnd, panel.width.pixels(self.scale), false)?;
                    }
                    return Ok(true);
                }
                ctx.input.down = false;
                return Ok(panel.has_lyrics());
            }
            return Ok(false);
        }
        if let Some(drag) = self.drag {
            if msg.message != WM_MOUSEMOVE && msg.message != WM_LBUTTONUP {
                return Ok(false);
            }
            let released = msg.message == WM_LBUTTONUP;
            let mut changed = if drag.moving() {
                panel.moving = !released;
                self.move_panel(drag, msg.pt, panel.width, released)?
            } else if let Some(corner) = drag.corner() {
                self.zoom_panel(corner, msg.pt, panel.width, released)?
            } else if let Some(f) = &self.float {
                let (x, width) = drag.resize_float(msg.pt.x, self.scale);
                let y = f.position.1;
                panel.width = width;
                self.float_to(
                    POINT { x, y },
                    msg.pt,
                    width,
                    floating::Placement::drag(released),
                )?;
                true
            } else {
                let width = self.monitor.drag_to(drag, msg.pt.x, self.scale);
                let changed = panel.width != width;
                panel.width = width;
                changed
            };
            if msg.message == WM_LBUTTONUP {
                if drag.moving() || panel.has_lyrics() {
                    changed = true;
                    if unsafe { WindowFromPoint(msg.pt) } == self.hwnd {
                        let mut point = msg.pt;
                        if unsafe { ScreenToClient(self.hwnd, &mut point) }.as_bool() {
                            ctx.input.pointer =
                                Some((point.x as f32 / self.scale, point.y as f32 / self.scale));
                            self.track_leave();
                        }
                    } else {
                        ctx.input.pointer = None;
                    }
                }
                self.drag = None;
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            return Ok(changed);
        }

        let input = &mut ctx.input;
        let x = x as f32 / self.scale;
        let y = (msg.lParam.0 >> 16) as i16 as f32 / self.scale;
        let previous = input.pointer;
        input.pointer = (msg.message != MOUSE_LEAVE).then_some((x, y));
        // SAFETY: 捕获和释放仅响应当前子窗口的鼠标消息。
        unsafe {
            match msg.message {
                WM_LBUTTONDOWN => {
                    if previous.is_none() {
                        self.track_leave();
                    }
                    SetCapture(self.hwnd);
                    input.pressed = true;
                    input.down = true;
                }
                WM_LBUTTONUP => {
                    let _ = ReleaseCapture();
                    input.released = true;
                    input.down = false;
                }
                WM_MOUSEMOVE => {
                    if previous.is_none() {
                        self.track_leave();
                    }
                    return Ok(input.down
                        || (panel.has_lyrics()
                            && panel.hover_controls(previous)
                                != panel.hover_controls(input.pointer))
                        || panel.hover_target(previous) != panel.hover_target(input.pointer));
                }
                MOUSE_LEAVE => {
                    return Ok(input.down
                        || (panel.has_lyrics() && panel.hover_controls(previous))
                        || panel.hover_target(previous).is_some());
                }
                _ => {}
            }
        }
        Ok(true)
    }
}

fn initialize() -> Result<(HINSTANCE, u32)> {
    // SAFETY: 在创建窗口之前设置 DPI，并建立接收工作线程通知的消息队列。
    let (instance, thread) = unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        // 进程级初始化只做一次，每个 UI 线程仍需建立自己的消息队列。
        static REGISTERED: std::sync::OnceLock<windows::core::Result<()>> =
            std::sync::OnceLock::new();
        REGISTERED
            .get_or_init(|| {
                SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
                let class = WNDCLASSW {
                    hInstance: instance,
                    lpszClassName: CLASS,
                    lpfnWndProc: Some(procedure),
                    hCursor: LoadCursorW(None, IDC_ARROW)?,
                    ..Default::default()
                };
                if RegisterClassW(&class) == 0 {
                    return Err(Error::from_thread());
                }
                Ok(())
            })
            .clone()?;
        let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE);
        (instance, GetCurrentThreadId())
    };
    Ok((instance, thread))
}
pub fn run(single: cpui_desktop::SingleInstance) -> Result<()> {
    let (instance, thread) = initialize()?;
    watch_theme(thread);
    // CPUI 桌面组件通过现有 Win32 消息队列唤醒 UI，空闲时无需轮询。
    let wake = cpui::Waker::new(move || {
        // SAFETY: 通知不含指针，队列已经在 initialize 中建立。
        unsafe {
            let _ = PostThreadMessageW(thread, DESKTOP_WAKE, WPARAM(0), LPARAM(0));
        }
    });
    let mut desktop = Desktop::new(single, wake)?;
    let (tx, rx) = mpsc::channel();
    let queue = Arc::new(Updates::default());
    let updates = queue.clone();
    let sender = tx.clone();
    let lyrics_enabled = !desktop.layout.lyrics_hidden;
    let worker = std::thread::spawn(move || {
        let result = media::run(lyrics_enabled, sender, rx, |update| {
            if updates.push(update) {
                // SAFETY: UI 消息只携带常量，数据通过通道传递。
                unsafe {
                    let _ = PostThreadMessageW(thread, WAKE, WPARAM(0), LPARAM(0));
                }
            }
        });
        if result.is_err() {
            unsafe {
                let _ = PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        result
    });
    let result = events::pump(instance, &tx, queue, &mut desktop);
    let _ = tx.send(Event::Stop);
    // 播放器的 WinRT 调用可能长时间无响应，退出时只等待有限时间。
    let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
    while !worker.is_finished() {
        if std::time::Instant::now() >= until {
            return result;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    worker.join().map_err(|_| "媒体线程异常退出")??;
    result
}

// CPUI 离屏目标默认使用灰度抗锯齿；面板按物理像素一比一输出。
pub(crate) fn system_light_theme() -> bool {
    let Ok(key) = windows_registry::CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
    else {
        return false;
    };
    key.get_u32("SystemUsesLightTheme")
        .or_else(|_| key.get_u32("AppsUseLightTheme"))
        .is_ok_and(|value| value != 0)
}

// 子窗口不一定能收到系统主题的广播消息，因此直接监听个性化注册表键。
fn watch_theme(thread: u32) {
    std::thread::spawn(move || {
        use windows::Win32::System::Registry::*;
        let path = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        loop {
            let mut key = HKEY::default();
            // SAFETY: 仅在本线程使用注册表句柄，等待通知期间保持有效。
            let opened =
                unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path, Some(0), KEY_NOTIFY, &mut key) };
            if opened.is_ok() {
                // SAFETY: 同步等待该键的写入通知，随后立即关闭句柄。
                let result = unsafe {
                    RegNotifyChangeKeyValue(key, false, REG_NOTIFY_CHANGE_LAST_SET, None, false)
                };
                let _ = unsafe { RegCloseKey(key) };
                if result.is_ok() {
                    // SAFETY: 通知只含常量，窗口线程的消息队列已经建立。
                    unsafe {
                        let _ = PostThreadMessageW(thread, APPEARANCE, WPARAM(0), LPARAM(0));
                    }
                    continue;
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    });
}

fn panel_context(light: bool) -> Context {
    fn setting(action: SYSTEM_PARAMETERS_INFO_ACTION) -> Option<u32> {
        let mut value = 0u32;
        // SAFETY: 这里只查询返回 32 位 BOOL 或 UINT 的字体平滑设置。
        unsafe {
            SystemParametersInfoW(action, 0, Some((&raw mut value).cast()), Default::default())
                .ok()?;
        }
        Some(value)
    }
    let mut ctx = Context::new(if light { Theme::light() } else { Theme::dark() });
    if setting(SPI_GETFONTSMOOTHING) == Some(1)
        && setting(SPI_GETFONTSMOOTHINGTYPE) == Some(FE_FONTSMOOTHINGCLEARTYPE)
        && let Some(orientation) = setting(SPI_GETFONTSMOOTHINGORIENTATION)
    {
        let order = if orientation == FE_FONTSMOOTHINGORIENTATIONBGR {
            SubpixelOrder::Bgr
        } else {
            SubpixelOrder::Rgb
        };
        ctx.set_text_antialias(TextAntialias::Subpixel(order));
    }
    ctx
}

#[cfg(test)]
#[path = "../tests/unit/taskbar.rs"]
mod tests;
