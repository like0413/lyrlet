//! 设置窗口与托盘共用 UI 线程和命令处理，关闭后释放离屏画布。
use super::{Desktop, Layout, TrayEvent, Waker, startup};
use cpui::{Bitmap, Context, CursorIcon, Key, Offscreen};
use std::cell::RefCell;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::{Error, HSTRING, Result, w},
};

mod view;
const CLASS: windows::core::PCWSTR = w!("LyrletSettings");
const WIDTH: f32 = 380.;
const HEIGHT: f32 = 670.;
const TITLE_HEIGHT: f32 = 40.;

pub(super) enum Event {
    Tray(TrayEvent),
    Mouse(crate::layout::Gesture, crate::layout::MouseAction),
    LyricsSize(u32),
    TabWidth(u32),
    TaskbarOffset(i32),
    BackgroundTransparency(u32),
}

struct Model {
    layout: Layout,
    startup: bool,
    update: (String, bool),
}
impl Model {
    fn read(desktop: &Desktop) -> Self {
        Self {
            layout: desktop.layout,
            startup: startup::enabled(),
            update: desktop.updater.settings_status(),
        }
    }
}

struct Window {
    hwnd: HWND,
    wake: Waker,
    app: view::Settings,
    ctx: Context,
    scale: f32,
    renderer: Offscreen,
    cursor: CursorIcon,
}

thread_local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
    static PENDING: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn take_events() -> Vec<Event> {
    PENDING.take()
}

pub(super) fn is_open() -> bool {
    WINDOW.with_borrow(Option::is_some)
}

pub(super) fn close() {
    if let Some(hwnd) = WINDOW.with_borrow(|s| s.as_ref().map(|w| w.hwnd)) {
        // SAFETY: 在创建窗口的线程销毁，WM_DESTROY 会清理窗口状态。
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

pub(crate) fn sync_taskbar_offset(offset: i32) {
    WINDOW.with_borrow_mut(|slot| {
        if let Some(win) = slot
            && win.app.model.layout.taskbar_offset != offset
        {
            win.app.model.layout.taskbar_offset = offset;
            if win.app.page == view::Page::Panel {
                win.refresh();
            }
        }
    });
}

// 连续调整设置时复用自启状态、更新信息和主题。
pub(super) fn sync_layout(layout: Layout) {
    WINDOW.with_borrow_mut(|slot| {
        if let Some(win) = slot {
            if win.app.model.layout.color_mode != layout.color_mode {
                win.ctx.set_theme(view::theme(layout.color_mode));
            }
            win.app.model.layout = layout;
            win.refresh();
        }
    });
}

pub(super) fn sync(desktop: &Desktop) {
    WINDOW.with_borrow_mut(|slot| {
        if let Some(win) = slot {
            win.ctx.set_theme(view::theme(desktop.layout.color_mode));
            win.app.model = Model::read(desktop);
            win.refresh();
        }
    });
}

fn renderer(scale: f32) -> Result<Offscreen> {
    Offscreen::new(WIDTH, HEIGHT, scale)
        .map(|r| r.with_threads(1))
        .map_err(|_| Error::from_hresult(E_FAIL))
}

impl Window {
    fn refresh(&self) {
        // SAFETY: 窗口由当前 UI 线程持有，只请求下一次绘制。
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn paint(&mut self, dc: HDC) {
        let pending = PENDING.with_borrow(Vec::len);
        let output = self.ctx.frame(&mut self.renderer, &mut self.app);
        if pending == 0 && PENDING.with_borrow(|q| !q.is_empty()) {
            self.wake.wake();
        }
        self.cursor = output.cursor;
        // SAFETY: CPUI 的退出请求只关闭设置窗口。动画和光标闪烁按需唤醒。
        unsafe {
            if output.quit || output.close_window {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            let _ = KillTimer(Some(self.hwnd), 1);
            let delay = if output.repaint {
                Some(16)
            } else {
                output.wake.map(|t| {
                    t.saturating_duration_since(std::time::Instant::now())
                        .as_millis()
                        .clamp(10, u32::MAX as u128) as u32
                })
            };
            if let Some(ms) = delay {
                SetTimer(Some(self.hwnd), 1, ms, None);
            }
        }
        let frame = self.renderer.snapshot();
        let (w, h) = (frame.width as i32, frame.height as i32);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: CPUI 快照为自上而下的连续 32 位像素，绘制期间始终有效。
        unsafe {
            StretchDIBits(
                dc,
                0,
                0,
                w,
                h,
                0,
                0,
                w,
                h,
                Some(frame.pixels.as_ptr().cast()),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
    }
}

fn fit(monitor: HMONITOR, dpi: u32) -> Result<(RECT, f32)> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        GetMonitorInfoW(monitor, &mut info).ok()?;
    }
    let r = info.rcWork;
    let scale = (dpi as f32 / 96.)
        .min((r.right - r.left - 16) as f32 / WIDTH)
        .min((r.bottom - r.top - 16) as f32 / HEIGHT);
    Ok((r, scale.max(0.5)))
}

fn shape(hwnd: HWND, scale: f32) {
    let corner = (16. * scale).round() as i32;
    // SAFETY: 设置成功后区域归系统所有，失败时由调用方回收。
    unsafe {
        let region = CreateRoundRectRgn(
            0,
            0,
            (WIDTH * scale).round() as i32 + 1,
            (HEIGHT * scale).round() as i32 + 1,
            corner,
            corner,
        );
        if !region.is_invalid() && SetWindowRgn(hwnd, Some(region), true) == 0 {
            let _ = DeleteObject(region.into());
        }
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: 回调只处理本线程创建的窗口。可能同步派发消息的调用不跨越状态借用。
    unsafe {
        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                WINDOW.with_borrow_mut(|s| {
                    if let Some(win) = s {
                        win.paint(dc)
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_DESTROY => {
                WINDOW.take();
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                let r = *(lp.0 as *const RECT);
                let monitor = MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST);
                if let Ok((_, scale)) = fit(monitor, wp.0 as u16 as u32)
                    && let Ok(new) = renderer(scale)
                {
                    WINDOW.with_borrow_mut(|s| {
                        if let Some(w) = s {
                            w.scale = scale;
                            w.renderer = new;
                            w.ctx.input.pointer = None;
                            w.refresh();
                        }
                    });
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        r.left,
                        r.top,
                        (WIDTH * scale).round() as i32,
                        (HEIGHT * scale).round() as i32,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    shape(hwnd, scale);
                }
                return LRESULT(0);
            }
            WM_NCHITTEST => {
                let mut point = POINT {
                    x: lp.0 as i16 as i32,
                    y: (lp.0 >> 16) as i16 as i32,
                };
                let _ = ScreenToClient(hwnd, &mut point);
                if WINDOW.with_borrow(|s| {
                    s.as_ref().is_some_and(|w| {
                        (point.y as f32) < TITLE_HEIGHT * w.scale
                            && (point.x as f32) < (WIDTH - 42.) * w.scale
                    })
                }) {
                    return LRESULT(HTCAPTION as isize);
                }
                return LRESULT(HTCLIENT as isize);
            }
            WM_TIMER if wp.0 == 1 => {
                let _ = KillTimer(Some(hwnd), 1);
                let _ = InvalidateRect(Some(hwnd), None, false);
                return LRESULT(0);
            }
            WM_SETCURSOR if lp.0 as u16 == HTCLIENT as u16 => {
                let cursor = WINDOW.with_borrow(|s| match s.as_ref().map(|w| w.cursor) {
                    Some(CursorIcon::Pointer) => IDC_HAND,
                    Some(CursorIcon::Text) => IDC_IBEAM,
                    Some(CursorIcon::ResizeHorizontal) => IDC_SIZEWE,
                    _ => IDC_ARROW,
                });
                if let Ok(cursor) = LoadCursorW(None, cursor) {
                    SetCursor(Some(cursor));
                    return LRESULT(1);
                }
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | 0x02a3 | WM_CAPTURECHANGED
            | WM_MOUSEWHEEL | WM_KEYDOWN | WM_CHAR => {
                if msg == WM_MOUSEMOVE {
                    let mut tracking = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        ..Default::default()
                    };
                    let _ = TrackMouseEvent(&mut tracking);
                } else if msg == WM_LBUTTONDOWN {
                    SetCapture(hwnd);
                }
                WINDOW.with_borrow_mut(|s| {
                    let Some(w) = s else { return };
                    let input = &mut w.ctx.input;
                    input.shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                    input.command = GetKeyState(VK_CONTROL.0 as i32) < 0;
                    match msg {
                        WM_MOUSEWHEEL => {
                            let mut pt = POINT {
                                x: lp.0 as i16 as i32,
                                y: (lp.0 >> 16) as i16 as i32,
                            };
                            if !ScreenToClient(hwnd, &mut pt).as_bool() {
                                return;
                            }
                            input.pointer = Some((pt.x as f32 / w.scale, pt.y as f32 / w.scale));
                            // CPUI 仅对整格滚轮做缓动，精细滚动直接跟随输入。
                            let delta = (wp.0 >> 16) as i16;
                            input.scroll_notches |= delta % WHEEL_DELTA as i16 == 0;
                            input.scroll_at.get_or_insert_with(std::time::Instant::now);
                            input.scroll -= delta as f32 * 55. / WHEEL_DELTA as f32;
                        }
                        WM_KEYDOWN => {
                            let key = match VIRTUAL_KEY(wp.0 as u16) {
                                VK_TAB => Key::Tab,
                                VK_ESCAPE => Key::Escape,
                                VK_RETURN => Key::Enter,
                                VK_SPACE => Key::Space,
                                VK_LEFT => Key::Left,
                                VK_RIGHT => Key::Right,
                                VK_UP => Key::Up,
                                VK_DOWN => Key::Down,
                                VK_BACK => Key::Backspace,
                                VK_DELETE => Key::Delete,
                                VK_HOME => Key::Home,
                                VK_END => Key::End,
                                VK_A if input.command => Key::SelectAll,
                                _ => return,
                            };
                            input.push_key(key);
                        }
                        WM_CHAR => {
                            if let Some(c) = char::from_u32(wp.0 as u32)
                                .filter(|c| c.is_ascii_digit() || matches!(c, '-' | '+'))
                            {
                                input.text.push(c);
                            } else {
                                return;
                            }
                        }
                        0x02a3 => input.pointer = None,
                        WM_CAPTURECHANGED => {
                            if !input.down {
                                return;
                            }
                            input.down = false;
                            input.cancel = true;
                        }
                        _ => {
                            input.pointer = Some((
                                lp.0 as i16 as f32 / w.scale,
                                (lp.0 >> 16) as i16 as f32 / w.scale,
                            ));
                            if msg == WM_LBUTTONDOWN {
                                input.down = true;
                                input.pressed = true;
                            }
                            if msg == WM_LBUTTONUP {
                                input.down = false;
                                input.released = true;
                            }
                        }
                    }
                    w.refresh();
                });
                // 按下和松开必须分帧交给 CPUI，移动消息允许合并。
                if msg != WM_MOUSEMOVE {
                    let _ = UpdateWindow(hwnd);
                }
                if msg == WM_LBUTTONUP && GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

pub(super) fn show(desktop: &Desktop) -> Result<()> {
    // SAFETY: 类、消息队列及窗口状态均由当前线程管理。再次打开只激活已有窗口。
    unsafe {
        if let Some(hwnd) = WINDOW.with_borrow(|s| s.as_ref().map(|w| w.hwnd)) {
            sync(desktop);
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
            return Ok(());
        }
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: CLASS,
            lpfnWndProc: Some(procedure),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(Some(instance), windows::core::PCWSTR(1 as _)).unwrap_or_default(),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(Error::from_thread());
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let (mut dpi, mut y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut y);
        let (work, scale) = fit(monitor, dpi)?;
        let (width, height) = (
            (WIDTH * scale).round() as i32,
            (HEIGHT * scale).round() as i32,
        );
        let renderer = renderer(scale)?;
        let logo = Bitmap::from_png(include_bytes!("../../assets/tray.png"))
            .map_err(|_| Error::from_hresult(E_FAIL))?;
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            CLASS,
            &HSTRING::from(format!("{} 设置", super::NAME)),
            WS_POPUP | WS_SYSMENU,
            work.left + (work.right - work.left - width) / 2,
            work.top + (work.bottom - work.top - height) / 2,
            width,
            height,
            None,
            None,
            Some(instance),
            None,
        )?;
        let mut ctx = Context::new(view::theme(desktop.layout.color_mode));
        ctx.set_locale(cpui::Locale::zh_cn());
        WINDOW.set(Some(Window {
            hwnd,
            wake: desktop.wake.clone(),
            app: view::Settings {
                model: Model::read(desktop),
                page: view::Page::Panel,
                changelog: None,
                logo,
            },
            scale,
            renderer,
            ctx,
            cursor: CursorIcon::Default,
        }));
        shape(hwnd, scale);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/unit/desktop.settings.rs"]
mod tests;
