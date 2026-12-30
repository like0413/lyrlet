use crate::{
    desktop::{Change, Desktop},
    layout,
    media::{self, Event, Update, VolumeInput},
    ui::{Panel, Surface},
};
use cpui::{Context, SubpixelOrder, TextAntialias, Theme};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
    mpsc::{self, Sender},
};

#[derive(Default)]
struct Updates(Mutex<Vec<Update>>);
impl Updates {
    fn push(&self, update: Update) -> bool {
        use Update::*;
        let mut queue = self.0.lock().unwrap();
        let wake = queue.is_empty();
        // 保留状态间的顺序，切歌时移除上一首的时间轴和歌词。
        queue.retain(|old| {
            !matches!(
                (&update, old),
                (Session(_), _)
                    | (Track(..), Progress(_) | Lyrics(_))
                    | (Art(_) | NoArt, Art(_) | NoArt)
            ) && std::mem::discriminant(old) != std::mem::discriminant(&update)
        });
        queue.push(update);
        wake
    }
    fn drain(&self) -> Vec<Update> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}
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
const LAYOUT_TIMER: usize = 2;
const REMOUNT: u32 = WM_APP + 2;
const DESKTOP_WAKE: u32 = WM_APP + 3;
const CAPTURE_LOST: u32 = WM_APP + 6;
const PANEL_WHEEL: u32 = WM_APP + 7;
const APPEARANCE: u32 = WM_APP + 8;
const MOUSE_LEAVE: u32 = 0x02a3;
const CLASS: windows::core::PCWSTR = w!("LyrletPanel");

mod backdrop;
mod floating;
mod layer;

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
    logical_height: f32,
    height: i32,
    grab: POINT,
    float: Option<floating::Float>,
    surface: Surface,
    layer: layer::Layer,
    monitor: layout::Monitor,
    hwnd: HWND,
    scale: f32,
    frame_ms: Option<u32>,
    drag: Option<layout::Drag>,
    blur_capture: Option<[i32; 4]>,
    blur_retry: Option<std::time::Instant>,
}
impl Drop for Window {
    fn drop(&mut self) {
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
                logical_height: panel.height,
                height: rect.bottom,
                grab: POINT::default(),
                float: None,
                surface,
                layer,
                monitor: layout::Monitor::new(parent),
                hwnd,
                scale,
                frame_ms: None,
                drag: None,
                blur_capture: None,
                blur_retry: None,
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
        if self.collapsed() {
            return Ok(());
        }
        panel.resizing = self.drag.is_some_and(|d| !d.moving());
        panel.advance(std::time::Instant::now());
        let width = panel.width.pixels(self.scale);
        let resizing = self.monitor.needs_resize(width);
        let mut region = if resizing { None } else { region };
        let active = enabled && panel.session.is_some();
        if resizing || (active && self.monitor.visible()) {
            region = self.surface.render(ctx, panel, region.is_some()).or(region);
        }
        // 先备好完整帧，防止窗口放大时同步绘制仍读到旧尺寸。
        if resizing {
            self.monitor.place(self.hwnd, width, false)?;
        }
        let blur = panel.background == layout::BackgroundStyle::Blur;
        if blur && !self.monitor.needs_resize(width) && !panel.moving && !panel.resizing {
            let mut rect = RECT::default();
            // SAFETY: 只查询当前子窗口的屏幕矩形。
            unsafe { GetWindowRect(self.hwnd, &mut rect)? };
            let key = [rect.left, rect.top, rect.right, rect.bottom];
            if self.blur_capture != Some(key)
                && self
                    .blur_retry
                    .is_none_or(|t| std::time::Instant::now() >= t)
            {
                let bitmap = backdrop::capture(rect, (24. * self.scale).round() as i32, self.scale)
                    .and_then(|image| {
                        cpui::Bitmap::from_rgba(image.width(), image.height(), image.into_raw())
                    });
                self.blur_capture = bitmap.as_ref().map(|_| key);
                self.blur_retry = bitmap
                    .is_none()
                    .then(|| std::time::Instant::now() + std::time::Duration::from_secs(1));
                panel.set_blur_backdrop(bitmap);
                if active && self.monitor.visible() {
                    let _ = self.surface.render(ctx, panel, false);
                }
                region = None;
            }
        } else if !blur {
            self.blur_retry = None;
            self.blur_capture = None;
        }
        let visible = active && self.monitor.visible();
        // 完全被任务栏按钮挡住的歌名无需滚动。遮挡变化时会重新计算。
        let clip = self.monitor.clip();
        let hidden_title = (clip.left > 0 || clip.right < width)
            && panel.scroll_bounds().is_some_and(|r| {
                (r.x + r.w) * self.scale <= clip.left as f32
                    || r.x * self.scale >= clip.right as f32
            });
        let frame_ms = if visible && !hidden_title {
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
        Ok(())
    }

    fn present(&mut self, dirty: Option<RECT>) -> Result<()> {
        self.layer.present(
            self.hwnd,
            self.surface.snapshot(),
            self.monitor.clip(),
            dirty,
            self.surface.is_transparent(),
            self.slide_offset(),
        )?;
        Ok(())
    }

    fn progress(&mut self, panel: &Panel) -> Result<()> {
        if !self.collapsed()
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
        let grip = if panel.showing_volume() {
            None
        } else {
            self.monitor
                .drag_at(x, msg.pt.x, panel.width, self.scale, panel.locks)
        };
        if msg.message == WM_MOUSEMOVE {
            let cursor = match self.drag.or(grip.filter(|_| !ctx.input.down)) {
                Some(drag) if drag.moving() => IDC_HAND,
                Some(_) => IDC_SIZEWE,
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
                x,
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
                        self.monitor.end_move(self.hwnd, drag, self.scale)?;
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
                        || (previous.is_none() && panel.has_lyrics())
                        || panel.hover_target(previous) != panel.hover_target(input.pointer));
                }
                MOUSE_LEAVE => {
                    return Ok(input.down
                        || panel.has_lyrics()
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
    let result = pump(instance, &tx, queue, &mut desktop);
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
fn system_light_theme() -> bool {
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

fn pump(
    instance: HINSTANCE,
    tx: &Sender<Event>,
    queue: Arc<Updates>,
    desktop: &mut Desktop,
) -> Result<()> {
    let mut panel = Panel::default();
    panel.progress_top = desktop.layout.progress_top;
    panel.locks = desktop.layout.locks;
    panel.background = desktop.layout.background;
    panel.system_light = system_light_theme();
    let mut ctx = panel_context(panel.light_theme());
    let mut window: Option<Window> = None;
    let mut pressed_session = None;
    let mut right_pressed = None;
    let mut lyrics_hidden = desktop.layout.lyrics_hidden;
    let mut slider = Arc::new(AtomicU8::new(u8::MAX));
    let mut accept_volume = false;
    let mut timer = 0;
    let mut msg = MSG {
        message: REMOUNT,
        ..Default::default()
    };
    // Explorer 在挂载、拖动或绘制途中重启时，保留媒体会话并延迟重建窗口。
    macro_rules! window_op {
        ($expr:expr) => {
            match $expr {
                Ok(value) => value,
                Err(error) => {
                    eprintln!("面板操作失败，稍后重新挂载 {error}");
                    if timer == 0 {
                        timer = unsafe { SetTimer(None, 0, 1500, None) };
                        if timer == 0 {
                            return Err(Error::from_thread().into());
                        }
                    }
                    msg = MSG {
                        message: REMOUNT,
                        ..Default::default()
                    };
                    continue;
                }
            }
        };
    }
    loop {
        let mut dirty = false;
        let mut refresh = false;
        let mut region = None;
        let remount = msg.message == REMOUNT
            && (msg.wParam.0 == 0
                || window.as_ref().is_some_and(|w| {
                    w.hwnd.0 as usize == msg.wParam.0 || w.child.0 as usize == msg.wParam.0
                }));
        let thread_timer = msg.message == WM_TIMER && msg.hwnd.is_invalid();
        if thread_timer && desktop.on_timer(msg.wParam.0) {
            break;
        }
        let retry = thread_timer && timer != 0 && msg.wParam.0 == timer;
        if remount || retry {
            refresh = true;
        } else if let Some(w) = &mut window
            && w.hwnd == msg.hwnd
            && ((msg.message == WM_TIMER && msg.wParam.0 == floating::HIDE)
                || msg.message == WM_INPUT)
        {
            let dismiss = msg.message == WM_TIMER || floating::outside_press(&msg);
            if dismiss && w.hide_if_idle() {
                if w.frame_ms.take().is_some() {
                    unsafe {
                        let _ = KillTimer(Some(w.hwnd), FRAME_TIMER);
                    }
                }
                ctx.input.pointer = None;
                window_op!(w.advance_slide());
            }
        } else if msg.message == WM_TIMER
            && msg.wParam.0 == floating::SLIDE
            && let Some(w) = &mut window
            && w.hwnd == msg.hwnd
        {
            window_op!(w.advance_slide());
        } else if msg.message == layout::CHANGED
            || window
                .as_ref()
                .is_some_and(|w| w.hwnd == msg.hwnd && w.monitor.shell_changed(&msg))
        {
            if let Some(w) = &mut window
                && w.float.is_none()
            {
                w.monitor.invalidate();
                // SAFETY: 同一窗口重复设置同一计时器，等待 Explorer 图标动画结束。
                unsafe {
                    SetTimer(Some(w.hwnd), LAYOUT_TIMER, 300, None);
                }
            }
        } else if msg.message == WM_TIMER
            && msg.wParam.0 == LAYOUT_TIMER
            && window.as_ref().is_some_and(|w| w.hwnd == msg.hwnd)
        {
            unsafe {
                let _ = KillTimer(Some(msg.hwnd), LAYOUT_TIMER);
            }
            refresh = true;
        } else if msg.message == WM_TIMER
            && msg.wParam.0 == FRAME_TIMER
            && window
                .as_ref()
                .is_some_and(|w| w.hwnd == msg.hwnd && w.frame_ms.is_some())
        {
            region = panel.scroll_bounds();
            panel.scroll_tick(std::time::Instant::now());
            dirty = true;
        } else if msg.message == PANEL_WHEEL {
            if let Some(w) = &window
                && w.hwnd == msg.hwnd
                && w.drag.is_none()
                && desktop.enabled
                && w.monitor.visible()
                && !w.collapsed()
                && !ctx.input.down
                && !panel.sliding()
                && let Some(id) = panel.session
            {
                w.track_leave();
                accept_volume = true;
                tx.send(Event::Volume(
                    id,
                    VolumeInput::Wheel((msg.wParam.0 >> 16) as i16),
                ))?;
            }
        } else if msg.message == APPEARANCE {
            let previous_light = panel.light_theme();
            panel.system_light = system_light_theme();
            if previous_light != panel.light_theme() {
                let pointer = ctx.input.pointer;
                ctx = panel_context(panel.light_theme());
                ctx.input.pointer = pointer;
                region = None;
                refresh = true;
                dirty = true;
            }
        } else if window.as_ref().is_some_and(|w| {
            w.hwnd == msg.hwnd && w.drag.is_none() && !panel.sliding() && !w.collapsed()
        }) && matches!(msg.message, WM_RBUTTONDOWN | WM_RBUTTONUP)
        {
            if msg.message == WM_RBUTTONDOWN {
                right_pressed = panel.session;
            } else if let Some(id) = right_pressed.take()
                && panel.session == Some(id)
            {
                tx.send(Event::ToggleWindow(id))?;
            }
        } else if let Some(w) = &mut window
            && msg.hwnd == w.hwnd
            && matches!(
                msg.message,
                WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | MOUSE_LEAVE | CAPTURE_LOST
            )
        {
            let x = msg.lParam.0 as i16 as f32 / w.scale;
            let y = (msg.lParam.0 >> 16) as i16 as f32 / w.scale;
            let start = msg.message == WM_LBUTTONDOWN && !w.collapsed() && panel.slider_hit(x, y);
            let dragging = w.drag;
            if start || panel.sliding() {
                if start {
                    slider = Arc::new(AtomicU8::new(u8::MAX));
                    dirty = true;
                    ctx.input.pointer = None;
                    pressed_session = None;
                    right_pressed = None;
                    // 滚轮回执可能晚于拖动开始，不能覆盖当前滑块位置。
                    accept_volume = false;
                    unsafe {
                        SetCapture(w.hwnd);
                    }
                }
                match msg.message {
                    WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                        let released = msg.message == WM_LBUTTONUP;
                        if let Some(percent) = panel.slide(x, !released)
                            && let Some(id) = panel.session
                        {
                            if slider.swap(percent, Ordering::AcqRel) == u8::MAX {
                                tx.send(Event::Slider(id, slider.clone()))?;
                            }
                            dirty = true;
                        }
                        if released {
                            unsafe {
                                let _ = ReleaseCapture();
                            }
                            if unsafe { WindowFromPoint(msg.pt) } == w.hwnd {
                                ctx.input.pointer = Some((x, y));
                                w.track_leave();
                            } else {
                                panel.dismiss_volume();
                                ctx.input.pointer = None;
                            }
                            dirty = true;
                        }
                    }
                    CAPTURE_LOST if unsafe { GetCapture() } != w.hwnd => {
                        dirty = panel.dismiss_volume();
                    }
                    _ => {}
                }
            } else {
                if msg.message == MOUSE_LEAVE || msg.message == WM_LBUTTONDOWN {
                    accept_volume = false;
                    right_pressed = None;
                }
                let dismiss = (msg.message == MOUSE_LEAVE || msg.message == WM_LBUTTONDOWN)
                    && panel.dismiss_volume();
                dirty = window_op!(w.pointer(&msg, &mut ctx, &mut panel)) || dismiss;
                if msg.message == WM_LBUTTONDOWN {
                    pressed_session = if dismiss || w.drag.is_some() {
                        None
                    } else {
                        panel.session
                    };
                }
            }
            if let Some(drag) = dragging
                && w.drag.is_none()
            {
                let mut layout = w.monitor.finish_drag(drag, desktop.layout, panel.width);
                layout.floating = w.float.as_ref().map(|f| f.position);
                desktop.commit_drag(layout);
                refresh = true;
            }
        } else if !matches!(msg.message, WAKE | DESKTOP_WAKE | layout::READY) {
            // SAFETY: 消息由下方 GetMessageW 取得。
            unsafe {
                DispatchMessageW(&msg);
            }
        }

        if matches!(msg.message, DESKTOP_WAKE | REMOUNT) {
            match desktop.poll() {
                Change::Exit => break,
                Change::Panel => {
                    if lyrics_hidden != desktop.layout.lyrics_hidden {
                        lyrics_hidden = desktop.layout.lyrics_hidden;
                        tx.send(Event::Lyrics(!lyrics_hidden))?;
                    }
                    let previous_light = panel.light_theme();
                    panel.progress_top = desktop.layout.progress_top;
                    panel.locks = desktop.layout.locks;
                    panel.set_background(desktop.layout.background);
                    if previous_light != panel.light_theme() {
                        let pointer = ctx.input.pointer;
                        ctx = panel_context(panel.light_theme());
                        ctx.input.pointer = pointer;
                        region = None;
                    }
                    refresh = true;
                    pressed_session = None;
                    dirty = true;
                }
                Change::None => {}
            }
        }
        let mut progress_changed = false;
        for update in queue.drain() {
            if matches!(update, Update::Volume { .. }) && !accept_volume {
                continue;
            }
            if matches!(update, Update::Session(_)) {
                accept_volume = false;
                if panel.sliding() {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
            }
            if matches!(update, Update::Progress(_)) {
                progress_changed = true;
            } else {
                region = None;
                dirty = true;
            }
            panel.apply(update);
        }
        if std::mem::take(&mut panel.lyrics_dirty) {
            dirty = true;
            region = None;
        }
        // 无会话或用户隐藏面板时，释放位图、Explorer 钩子和 UIA 订阅，只保留托盘和媒体监听。
        let active = desktop.enabled && panel.session.is_some();
        if (remount || !active) && window.is_some() {
            drop(window.take());
            ctx = panel_context(panel.light_theme());
            pressed_session = None;
            right_pressed = None;
            accept_volume = false;
            panel.moving = false;
            panel.resizing = false;
            panel.clicked = None;
        }
        // 隐藏期间仍会收到新封面，保留当前图即可。
        if window.is_none() {
            panel.release_render_cache();
        }
        if active && window.is_none() && (timer == 0 || retry) {
            panel.width = desktop.layout.width;
            window = Window::attach(instance, &mut panel).unwrap_or_else(|error| {
                eprintln!("任务栏挂载失败 {error}");
                None
            });
            refresh = true;
            dirty = true;
            region = None;
        }
        // SAFETY: 无 HWND 的线程计时器仅在需要显示且找不到宿主时存在。
        unsafe {
            if active && window.is_none() && timer == 0 {
                timer = SetTimer(None, 0, 1500, None);
                if timer == 0 {
                    return Err(Error::from_thread().into());
                }
            } else if timer != 0 && (!active || window.is_some()) {
                KillTimer(None, timer)?;
                timer = 0;
            }
        }
        if (refresh || msg.message == layout::READY)
            && let Some(w) = &mut window
            && w.drag.is_none()
        {
            if w.float.is_some() != desktop.layout.floating.is_some() {
                window_op!(w.restore_host(desktop.layout, panel.width));
                dirty = true;
            }
            if w.float.is_none() {
                dirty |= window_op!(w.monitor.update(w.hwnd, desktop.layout, refresh));
            }
        }
        if progress_changed
            && (!dirty || region.is_some())
            && desktop.enabled
            && let Some(w) = &mut window
        {
            window_op!(w.progress(&panel));
        }
        if dirty && let Some(w) = &mut window {
            window_op!(w.render(&mut ctx, &mut panel, region, desktop.enabled));
            // 鼠标按下到松开之间可能切换播放器，避免误控新会话。
            if let (Some(id), Some(action)) = (pressed_session, panel.clicked.take())
                && panel.session == Some(id)
            {
                tx.send(Event::Command(id, action))?;
            }
            if msg.message == WM_LBUTTONUP {
                pressed_session = None;
            }
        }
        // SAFETY: msg 是可写的本地结构，接收窗口消息与线程通知。
        match unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 {
            -1 => return Err(Error::from_thread().into()),
            0 => break,
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/taskbar.rs"]
mod tests;
