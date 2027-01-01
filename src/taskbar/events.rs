//! 窗口线程消息循环，协调用户输入、媒体更新、挂载恢复和重绘。
use super::*;
use crate::{
    desktop::Change,
    layout::{Gesture, MouseAction},
    media::{Action, Slider, Update, VolumeInput},
};
use std::sync::mpsc::Sender;

#[derive(Default)]
struct PointerState {
    pressed_session: Option<u64>,
    auxiliary: Option<(Gesture, u64)>,
    cover: Option<Press>,
    pending: Option<Press>,
    last_immediate: Option<Press>,
    accept_volume: bool,
    slider: Slider,
}

const CLICK_TIMER: usize = 6;

#[derive(Clone, Copy)]
struct Press {
    session: u64,
    point: POINT,
    time: u32,
}

impl Press {
    fn moved(self, point: POINT) -> bool {
        unsafe {
            self.point.x.abs_diff(point.x) >= GetSystemMetrics(SM_CXDRAG).max(1) as u32
                || self.point.y.abs_diff(point.y) >= GetSystemMetrics(SM_CYDRAG).max(1) as u32
        }
    }

    fn pairs(self, next: Self) -> bool {
        unsafe {
            self.session == next.session
                && next.time.wrapping_sub(self.time) <= GetDoubleClickTime()
                && self.point.x.abs_diff(next.point.x) * 2
                    <= GetSystemMetrics(SM_CXDOUBLECLK) as u32
                && self.point.y.abs_diff(next.point.y) * 2
                    <= GetSystemMetrics(SM_CYDOUBLECLK) as u32
        }
    }
}

fn on_cover(msg: &MSG, height: f32, scale: f32) -> bool {
    let local = POINT {
        x: msg.lParam.0 as i16 as i32,
        y: (msg.lParam.0 >> 16) as i16 as i32,
    };
    layout::cover_hit(local, height, scale)
}

fn auxiliary(msg: &MSG, height: f32, scale: f32) -> Option<Gesture> {
    match msg.message {
        WM_RBUTTONDOWN | WM_RBUTTONUP => on_cover(msg, height, scale).then_some(Gesture::Right),
        WM_MBUTTONDOWN | WM_MBUTTONUP => Some(Gesture::Middle),
        WM_XBUTTONDOWN | WM_XBUTTONUP => match msg.wParam.0 >> 16 {
            1 => Some(Gesture::Back),
            2 => Some(Gesture::Forward),
            _ => None,
        },
        _ => None,
    }
}

impl PointerState {
    fn perform(
        &mut self,
        gesture: Gesture,
        id: u64,
        desktop: &Desktop,
        tx: &Sender<Event>,
    ) -> Result<()> {
        let event = match desktop.layout.mouse[gesture as usize] {
            MouseAction::None => return Ok(()),
            MouseAction::Settings => {
                desktop.toggle_settings();
                return Ok(());
            }
            MouseAction::Player => Event::ToggleWindow(id),
            MouseAction::Mute => {
                self.accept_volume = false;
                Event::Volume(id, VolumeInput::ToggleMute)
            }
            MouseAction::Toggle => Event::Command(id, Action::Toggle),
            MouseAction::Previous => Event::Command(id, Action::Previous),
            MouseAction::Next => Event::Command(id, Action::Next),
        };
        tx.send(event)?;
        Ok(())
    }

    fn cancel_click(&mut self, hwnd: HWND) -> Option<Press> {
        self.last_immediate = None;
        let press = self.pending.take()?;
        unsafe {
            let _ = KillTimer(Some(hwnd), CLICK_TIMER);
        }
        Some(press)
    }

    // 双击未绑定时，首次松开立即执行，配对的第二次松开不重复触发开关。
    fn accept_immediate(&mut self, press: Press) -> bool {
        if self
            .last_immediate
            .take()
            .is_some_and(|first| first.pairs(press))
        {
            return false;
        }
        self.last_immediate = Some(press);
        true
    }

    fn click(
        &mut self,
        hwnd: HWND,
        press: Press,
        desktop: &Desktop,
        tx: &Sender<Event>,
    ) -> Result<()> {
        if desktop.layout.mouse[Gesture::Double as usize] == MouseAction::None {
            if self.accept_immediate(press) {
                self.perform(Gesture::Click, press.session, desktop, tx)?;
            }
            return Ok(());
        }
        if let Some(first) = self.cancel_click(hwnd) {
            if first.pairs(press) {
                return self.perform(Gesture::Double, press.session, desktop, tx);
            }
            if first.session == press.session {
                self.perform(Gesture::Click, first.session, desktop, tx)?;
            }
        }
        if unsafe { SetTimer(Some(hwnd), CLICK_TIMER, GetDoubleClickTime(), None) } != 0 {
            self.pending = Some(press);
            return Ok(());
        }
        self.perform(Gesture::Click, press.session, desktop, tx)
    }

    fn slide(
        &mut self,
        w: &Window,
        msg: &MSG,
        ctx: &mut Context,
        panel: &mut Panel,
        tx: &Sender<Event>,
    ) -> Result<Option<bool>> {
        let x = msg.lParam.0 as i16 as f32 / w.scale;
        let y = (msg.lParam.0 >> 16) as i16 as f32 / w.scale;
        let start = msg.message == WM_LBUTTONDOWN && !w.collapsed() && panel.slider_hit(x, y);
        if !start && !panel.sliding() {
            return Ok(None);
        }
        let mut dirty = false;
        if start {
            self.slider = Slider::default();
            dirty = true;
            ctx.input.pointer = None;
            self.pressed_session = None;
            self.auxiliary = None;
            // 滚轮回执可能晚于拖动开始，不能覆盖当前滑块位置。
            self.accept_volume = false;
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
                    if let Some(event) = self.slider.change(id, percent) {
                        tx.send(event)?;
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

        Ok(Some(dirty))
    }
}

pub(super) fn pump(
    instance: HINSTANCE,
    tx: &Sender<Event>,
    queue: Arc<Updates>,
    desktop: &mut Desktop,
) -> Result<()> {
    let mut panel = Panel::default();
    panel.progress_top = desktop.layout.progress_top;
    panel.progress_gradient = desktop.layout.progress_gradient;
    panel.rotate_cover = desktop.layout.rotate_cover;
    panel.background_transparency = desktop.layout.background_transparency;
    panel.lyrics_style = desktop.layout.lyrics_style;
    panel.background = desktop.layout.background;
    panel.system_light = desktop.layout.color_mode.light(system_light_theme());
    let mut ctx = panel_context(panel.light_theme());
    let mut window: Option<Window> = None;
    let mut pointer = PointerState::default();
    let mut lyrics_hidden = desktop.layout.lyrics_hidden;
    let mut timer = 0;
    // 发布版没有控制台。记录失败阶段，持续重试时限制磁盘写入频率。
    let mut last_failure = None;
    let mut report_failure = |stage: &str, error: &dyn std::fmt::Debug| {
        let now = std::time::Instant::now();
        if last_failure.is_none_or(|last| now.duration_since(last).as_secs() >= 60) {
            crate::diagnostic("panel", format_args!("{stage} 失败，将重试挂载 {error:?}"));
            last_failure = Some(now);
        }
    };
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
                    report_failure(stringify!($expr), &error);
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
                pointer.accept_volume = true;
                tx.send(Event::Volume(
                    id,
                    VolumeInput::Wheel((msg.wParam.0 >> 16) as i16),
                ))?;
            }
        } else if msg.message == APPEARANCE {
            desktop.sync_settings_theme();
            let previous_light = panel.light_theme();
            panel.system_light = desktop.layout.color_mode.light(system_light_theme());
            if previous_light != panel.light_theme() {
                let position = ctx.input.pointer;
                ctx = panel_context(panel.light_theme());
                ctx.input.pointer = position;
                region = None;
                refresh = true;
                dirty = true;
            }
        } else if msg.message == WM_TIMER
            && msg.wParam.0 == CLICK_TIMER
            && window.as_ref().is_some_and(|w| w.hwnd == msg.hwnd)
        {
            if !matches!((pointer.pending,pointer.cover),(Some(a),Some(b)) if a.pairs(b))
                && let Some(first) = pointer.cancel_click(msg.hwnd)
                && Some(first.session) == panel.session
            {
                pointer.perform(Gesture::Click, first.session, desktop, tx)?;
            }
        } else if let Some(w) = &window
            && w.hwnd == msg.hwnd
            && w.drag.is_none()
            && !panel.sliding()
            && !w.collapsed()
            && w.slide_offset().is_none()
            && !ctx.input.down
            && matches!(
                msg.message,
                WM_RBUTTONDOWN
                    | WM_RBUTTONUP
                    | WM_MBUTTONDOWN
                    | WM_MBUTTONUP
                    | WM_XBUTTONDOWN
                    | WM_XBUTTONUP
            )
        {
            let hit = auxiliary(&msg, panel.height, w.scale)
                .filter(|&g| g != Gesture::Right || !panel.showing_volume())
                .zip(panel.session)
                .filter(|_| unsafe { WindowFromPoint(msg.pt) } == w.hwnd);
            if matches!(
                msg.message,
                WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
            ) {
                w.track_leave();
                pointer.auxiliary = hit;
            } else if let Some((gesture, id)) = pointer
                .auxiliary
                .take()
                .filter(|pressed| Some(*pressed) == hit)
            {
                pointer.perform(gesture, id, desktop, tx)?;
            }
        } else if let Some(w) = &mut window
            && msg.hwnd == w.hwnd
            && matches!(
                msg.message,
                WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | MOUSE_LEAVE | CAPTURE_LOST
            )
        {
            let mut dragging = w.drag;
            let mut clicked = false;
            // 只捕获按下，越过系统拖动阈值后才真正移动或保存布局。
            if let Some(press) = pointer.cover
                && matches!(msg.message, WM_MOUSEMOVE | WM_LBUTTONUP)
            {
                if press.moved(msg.pt) {
                    panel.moving = w.drag.is_some_and(|drag| drag.moving());
                    pointer.cover = None;
                    pointer.cancel_click(w.hwnd);
                } else if msg.message == WM_LBUTTONUP {
                    pointer.cover = None;
                    clicked = true;
                    dragging = None;
                    w.drag = None;
                    panel.moving = false;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    if panel.session == Some(press.session)
                        && unsafe { WindowFromPoint(msg.pt) } == w.hwnd
                    {
                        pointer.click(w.hwnd, press, desktop, tx)?;
                    } else {
                        pointer.cancel_click(w.hwnd);
                    }
                }
            }
            let stationary = pointer.cover.is_some() && msg.message == WM_MOUSEMOVE;
            if clicked || stationary {
                dirty = clicked;
            } else if let Some(changed) = pointer.slide(w, &msg, &mut ctx, &mut panel, tx)? {
                dirty = changed;
            } else {
                if msg.message == MOUSE_LEAVE || msg.message == WM_LBUTTONDOWN {
                    pointer.accept_volume = false;
                    pointer.auxiliary = None;
                }
                let dismiss = (msg.message == MOUSE_LEAVE || msg.message == WM_LBUTTONDOWN)
                    && panel.dismiss_volume();
                // 音量层盖住封面时，第一次按下只收起音量层。
                dirty = if dismiss && msg.message == WM_LBUTTONDOWN {
                    true
                } else {
                    window_op!(w.pointer(&msg, &mut ctx, &mut panel)) || dismiss
                };
                if msg.message == WM_LBUTTONDOWN {
                    pointer.cover = panel
                        .session
                        .filter(|_| w.drag.is_some() && on_cover(&msg, panel.height, w.scale))
                        .map(|session| Press {
                            session,
                            point: msg.pt,
                            time: msg.time,
                        });
                    // 缩放热区也接受封面点击，超过拖动阈值后才进入缩放。
                    if pointer.cover.is_some() {
                        panel.moving = true;
                    }
                    if let (Some(first), Some(second)) = (pointer.pending, pointer.cover)
                        && first.pairs(second)
                    {
                        unsafe {
                            let _ = KillTimer(Some(w.hwnd), CLICK_TIMER);
                        }
                    }
                    pointer.pressed_session = if dismiss || w.drag.is_some() {
                        None
                    } else {
                        panel.session
                    };
                }
            }
            if w.drag.is_none() {
                if pointer.cover.is_some() {
                    pointer.cancel_click(w.hwnd);
                }
                pointer.cover = None;
            }
            if let Some(drag) = dragging
                && w.drag.is_none()
            {
                let mut layout = w.monitor.finish_drag(drag, desktop.layout, panel.width);
                layout.desktop_zoom = w.desktop_zoom;
                layout.floating = w.float.as_ref().map(|f| f.position);
                desktop.commit_drag(layout);
                refresh = true;
            }
        } else if !matches!(msg.message, WAKE | DESKTOP_WAKE | layout::READY) {
            // SAFETY: 消息由下方 GetMessageW 取得。
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        if matches!(msg.message, DESKTOP_WAKE | REMOUNT) {
            let previous = desktop.layout;
            match desktop.poll() {
                Change::Exit => break,
                Change::Panel => {
                    if previous.mouse != desktop.layout.mouse
                        && let Some(w) = &window
                    {
                        pointer.cancel_click(w.hwnd);
                    }
                    if lyrics_hidden != desktop.layout.lyrics_hidden {
                        lyrics_hidden = desktop.layout.lyrics_hidden;
                        tx.send(Event::Lyrics(!lyrics_hidden))?;
                    }
                    let previous_light = panel.light_theme();
                    if previous.color_mode != desktop.layout.color_mode {
                        panel.system_light = desktop.layout.color_mode.light(system_light_theme());
                    }
                    panel.progress_top = desktop.layout.progress_top;
                    panel.progress_gradient = desktop.layout.progress_gradient;
                    panel.rotate_cover = desktop.layout.rotate_cover;
                    panel.background_transparency = desktop.layout.background_transparency;
                    panel.lyrics_style = desktop.layout.lyrics_style;
                    panel.set_background(desktop.layout.background);
                    if previous_light != panel.light_theme() {
                        let position = ctx.input.pointer;
                        ctx = panel_context(panel.light_theme());
                        ctx.input.pointer = position;
                        region = None;
                    }
                    refresh = true;
                    pointer.pressed_session = None;
                    dirty = true;
                }
                Change::None => {}
            }
        }
        let mut progress_changed = false;
        for update in queue.drain() {
            if matches!(update, Update::Volume { .. }) && !pointer.accept_volume {
                continue;
            }
            if matches!(update, Update::Session(_)) {
                if let Some(w) = &window {
                    pointer.cancel_click(w.hwnd);
                }
                pointer.auxiliary = None;
                pointer.accept_volume = false;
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
            pointer.pending = None;
            pointer.last_immediate = None;
            pointer.cover = None;
            drop(window.take());
            ctx = panel_context(panel.light_theme());
            pointer.pressed_session = None;
            pointer.auxiliary = None;
            pointer.accept_volume = false;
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
                report_failure("Window::attach", &error);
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
            dirty |= window_op!(w.sync_host(desktop.layout, panel.width));
            if w.float.is_none() {
                dirty |= window_op!(w.monitor.update(w.hwnd, desktop.layout, refresh));
            }
        }
        let progress_tick = msg.message == WM_TIMER
            && msg.wParam.0 == PROGRESS_TIMER
            && window
                .as_ref()
                .is_some_and(|w| w.hwnd == msg.hwnd && w.progress_timer);
        if (dirty || progress_changed || progress_tick) && desktop.enabled && window.is_some() {
            progress_changed |= panel.advance_progress(std::time::Instant::now());
        }
        if progress_changed
            && (!dirty || region.is_some())
            && desktop.enabled
            && let Some(w) = &mut window
        {
            if w.surface.gradient_changed(&panel) {
                dirty = true;
                region = None;
            } else if !dirty || !panel.rotating_cover() {
                // 有旋转帧时，圆环和封面交给同一次窗口提交。
                window_op!(w.progress(&panel));
            }
        }
        if dirty && let Some(w) = &mut window {
            window_op!(w.render(&mut ctx, &mut panel, region, desktop.enabled));
            // 鼠标按下到松开之间可能切换播放器，避免误控新会话。
            if let (Some(id), Some(action)) = (pointer.pressed_session, panel.clicked.take())
                && panel.session == Some(id)
            {
                tx.send(Event::Command(id, action))?;
            }
            if msg.message == WM_LBUTTONUP {
                pointer.pressed_session = None;
            }
        }
        if (dirty
            || progress_changed
            || progress_tick
            || (msg.message == WM_TIMER && msg.wParam.0 == floating::HIDE)
            || msg.message == WM_INPUT)
            && let Some(w) = &mut window
        {
            window_op!(w.sync_progress_timer(&panel));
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
mod mouse_tests {
    use super::*;

    #[test]
    fn unbound_double_click_only_fires_the_first_click() {
        let mut pointer = PointerState::default();
        let first = Press {
            session: 7,
            point: POINT { x: 24, y: 24 },
            time: 100,
        };
        let later = Press {
            time: 101 + unsafe { GetDoubleClickTime() },
            ..first
        };
        assert!(pointer.accept_immediate(first));
        assert!(!pointer.accept_immediate(Press { time: 101, ..first }));
        assert!(pointer.accept_immediate(later));
        assert!(pointer.accept_immediate(Press {
            time: later.time + 1,
            session: 8,
            ..first
        }));
        pointer.cancel_click(HWND::default());
        assert!(pointer.accept_immediate(Press {
            time: later.time + 2,
            session: 8,
            ..first
        }));
    }

    #[test]
    fn double_click_requires_same_session_time_and_position() {
        let press = Press {
            session: 7,
            point: POINT { x: 20, y: 20 },
            time: u32::MAX - 5,
        };
        assert!(press.pairs(Press { time: 1, ..press }));
        assert!(!press.pairs(Press {
            session: 8,
            ..press
        }));
        assert!(!press.pairs(Press {
            time: 50000,
            ..press
        }));
        let far = POINT { x: 2000, y: 20 };
        assert!(!press.pairs(Press {
            point: far,
            ..press
        }));
        assert!(!press.moved(press.point));
        assert!(press.moved(far));
    }

    #[test]
    fn right_requires_cover_and_panel_buttons_are_distinct() {
        let mut msg = MSG {
            message: WM_RBUTTONUP,
            lParam: LPARAM(24 | (24 << 16)),
            ..Default::default()
        };
        assert_eq!(auxiliary(&msg, 48., 1.), Some(Gesture::Right));
        msg.lParam = LPARAM(150 | (24 << 16));
        assert_eq!(auxiliary(&msg, 48., 1.), None);
        msg.message = WM_MBUTTONUP;
        assert_eq!(auxiliary(&msg, 48., 1.), Some(Gesture::Middle));
        msg.message = WM_XBUTTONDOWN;
        for (key, gesture) in [(1, Gesture::Back), (2, Gesture::Forward)] {
            msg.wParam = WPARAM(key << 16);
            assert_eq!(auxiliary(&msg, 48., 1.), Some(gesture));
        }
    }
}
