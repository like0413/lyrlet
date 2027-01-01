//! 贴边细条的背景采样和实色对比度。
use super::*;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};

pub(super) const TIMER: usize = 10;
const FOREGROUND: u32 = WM_APP + 9;
const DARK: u32 = 0xff252525;
const LIGHT: u32 = 0xffdadada;
type Samples = [f32; 7];

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    pub(super) fn tab_length(self, width: i32, height: i32) -> i32 {
        match self {
            Self::Top => (2 * height).min(width),
            Self::Bottom => height.min(width),
            Self::Left | Self::Right => height,
        }
    }

    pub(super) fn rect(self, w: i32, h: i32, t: i32) -> RECT {
        let length = self.tab_length(w, h);
        let (x, y, tw, th) = match self {
            Self::Left => (0, 0, t, length),
            Self::Right => (w - t, 0, t, length),
            Self::Top => ((w - length) / 2, 0, length, t),
            Self::Bottom => ((w - length) / 2, h - t, length, t),
        };
        RECT {
            left: x,
            top: y,
            right: x + tw,
            bottom: y + th,
        }
    }

    // 取朝向屏幕内部、与细条相隔一个像素的行或列。
    pub(super) fn sample_rect(self, tab: RECT) -> RECT {
        match self {
            Self::Left => RECT {
                left: tab.right + 1,
                right: tab.right + 2,
                ..tab
            },
            Self::Right => RECT {
                left: tab.left - 2,
                right: tab.left - 1,
                ..tab
            },
            Self::Top => RECT {
                top: tab.bottom + 1,
                bottom: tab.bottom + 2,
                ..tab
            },
            Self::Bottom => RECT {
                top: tab.top - 2,
                bottom: tab.top - 1,
                ..tab
            },
        }
    }
}

fn luminance(rgb: u32) -> f32 {
    let linear = |shift: u32| {
        let v = ((rgb >> shift) & 255) as f32 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
}

fn contrast(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

// 封顶后再平均，避免单个极亮或极暗的采样点主导整条的颜色。
fn score(lum: f32, samples: &Samples) -> f32 {
    samples
        .iter()
        .map(|&v| contrast(lum, v).min(4.5))
        .sum::<f32>()
        / samples.len() as f32
}

fn track_color(samples: &Samples, previous: u32) -> u32 {
    let advantage = score(luminance(LIGHT), samples) - score(luminance(DARK), samples);
    if advantage > 0.35 {
        LIGHT
    } else if advantage < -0.35 {
        DARK
    } else {
        previous
    }
}

fn played_color(theme: u32, track: u32, samples: &Samples) -> u32 {
    let base = luminance(track);
    let quality = |rgb| {
        let lum = luminance(rgb);
        contrast(lum, base).min(score(lum, samples)).min(3.)
    };
    let mut best = theme | 0xff000000;
    let mut rating = quality(best);
    // 优先保留原色。沿原色到黑、白两条路径找满足双重对比度的最小调整。
    for n in 1..=32 {
        if rating >= 3. {
            break;
        }
        for target in [0, 255] {
            let channel = |shift: u32| {
                let v = (theme >> shift) & 255;
                ((v * (32 - n) + target * n + 16) / 32) << shift
            };
            let rgb = 0xff000000 | channel(16) | channel(8) | channel(0);
            let q = quality(rgb);
            if q > rating {
                best = rgb;
                rating = q;
            }
        }
    }
    best
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Colors {
    pub track: u32,
    pub played: u32,
}

impl Default for Colors {
    fn default() -> Self {
        Self {
            track: DARK,
            played: 0xff56e4cb,
        }
    }
}

unsafe extern "system" fn foreground_changed(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    // 进程外回调在安装线程执行，只发通知，避免重入绘制。
    unsafe {
        let _ = PostThreadMessageW(GetCurrentThreadId(), FOREGROUND, WPARAM(0), LPARAM(0));
    }
}

pub(super) struct Watch {
    hwnd: HWND,
    hook: HWINEVENTHOOK,
    strip: Option<RECT>,
    buffer: Option<layer::Layer>,
    samples: Option<Samples>,
    theme: Option<u32>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER);
            if !self.hook.is_invalid() {
                let _ = UnhookWinEvent(self.hook);
            }
        }
    }
}

impl Watch {
    pub fn new(hwnd: HWND) -> Self {
        unsafe {
            SetTimer(Some(hwnd), TIMER, 1000, None);
            let hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(foreground_changed),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            );
            Self {
                hwnd,
                hook,
                strip: None,
                buffer: None,
                samples: None,
                theme: None,
            }
        }
    }

    pub fn update(&mut self, msg: &MSG, strip: RECT, theme: Option<u32>, colors: &mut Colors) {
        let mut changed = self.theme != theme;
        self.theme = theme;
        let moved = self.strip.replace(strip) != Some(strip);
        let tick = msg.message == WM_TIMER && msg.hwnd == self.hwnd && msg.wParam.0 == TIMER;
        if moved || msg.message == FOREGROUND || tick {
            if moved || self.buffer.is_none() {
                self.buffer =
                    layer::Layer::new(strip.right - strip.left, strip.bottom - strip.top).ok();
            }
            if let Some(rgb) = self
                .buffer
                .as_mut()
                .and_then(|buffer| buffer.sample_strip(self.hwnd, strip.left, strip.top))
            {
                let samples = rgb.map(luminance);
                if self
                    .samples
                    .is_none_or(|old| old.iter().zip(samples).any(|(a, b)| (a - b).abs() > 0.025))
                {
                    self.samples = Some(samples);
                    colors.track = track_color(&samples, colors.track);
                    changed = true;
                }
            }
        }
        if changed && let Some(rgb) = theme {
            colors.played =
                played_color(rgb, colors.track, self.samples.as_ref().unwrap_or(&[1.; 7]));
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/taskbar.tab.rs"]
mod tests;
