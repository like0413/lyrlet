//! 窗口线程消息循环，协调用户输入、媒体更新、挂载恢复和重绘。
use super::*;
use crate::{
    desktop::Change,
    media::{Slider, Update, VolumeInput},
};
use std::sync::mpsc::Sender;

#[derive(Default)]
struct PointerState {
    pressed_session: Option<u64>,
    right_pressed: Option<u64>,
    accept_volume: bool,
    slider: Slider,
}

impl PointerState {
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
            self.right_pressed = None;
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
        } else if window.as_ref().is_some_and(|w| {
            w.hwnd == msg.hwnd && w.drag.is_none() && !panel.sliding() && !w.collapsed()
        }) && matches!(msg.message, WM_RBUTTONDOWN | WM_RBUTTONUP)
        {
            if msg.message == WM_RBUTTONDOWN {
                pointer.right_pressed = panel.session;
            } else if let Some(id) = pointer.right_pressed.take()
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
            let dragging = w.drag;
            if let Some(changed) = pointer.slide(w, &msg, &mut ctx, &mut panel, tx)? {
                dirty = changed;
            } else {
                if msg.message == MOUSE_LEAVE || msg.message == WM_LBUTTONDOWN {
                    pointer.accept_volume = false;
                    pointer.right_pressed = None;
                }
                let dismiss = (msg.message == MOUSE_LEAVE || msg.message == WM_LBUTTONDOWN)
                    && panel.dismiss_volume();
                dirty = window_op!(w.pointer(&msg, &mut ctx, &mut panel)) || dismiss;
                if msg.message == WM_LBUTTONDOWN {
                    pointer.pressed_session = if dismiss || w.drag.is_some() {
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
            drop(window.take());
            ctx = panel_context(panel.light_theme());
            pointer.pressed_session = None;
            pointer.right_pressed = None;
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
