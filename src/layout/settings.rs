//! 布局设置的读写和设置项映射。注册表键名与旧版设置保持兼容。
use super::{
    BackgroundStyle, ColorMode, FULL_RANGE, Gesture, Layout, LyricsAlignment, LyricsStyle,
    MAX_ZOOM, MouseAction, PanelWidth, Position, Position::*,
};
use windows_registry::{CURRENT_USER, Key};

const POSITIONS: [(Position, &str); 3] = [(Auto, "auto"), (Left, "left"), (Right, "right")];

const BACKGROUNDS: [(BackgroundStyle, &str, &str); 2] = [
    (BackgroundStyle::Cover, "cover", "background-cover"),
    // 延用原可调背景的存储值，区分旧版固定全透明模式。
    (
        BackgroundStyle::Transparent,
        "blur",
        "background-transparent",
    ),
];

const KEY: &str = concat!(r"Software\", env!("LYRLET_ID"));
impl Layout {
    pub const OFFSET_RANGE: std::ops::RangeInclusive<i32> = -32767..=32767;

    fn taskbar_geometry(&self) -> Option<(i32, i32)> {
        use windows::{
            Win32::UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::FindWindowW},
            core::w,
        };
        let bar = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.ok()?;
        let (bounds, _, tray) = super::Monitor::taskbar_bounds(bar).ok()?;
        let scale = unsafe { GetDpiForWindow(bar) } as f32 / 96.;
        let width = self.width.pixels(scale);
        let center = super::Monitor::screen_center_twice(bar, bounds.right);
        (tray > width).then_some((tray - width, center - width))
    }

    pub const TAB_WIDTH_RANGE: std::ops::RangeInclusive<u32> = 1..=12;
    pub fn load() -> Self {
        let Ok(key) = CURRENT_USER.open(KEY) else {
            return Self::default();
        };
        let mut layout = Self::read(&key);
        // 旧版拖动保留原基准，可能在另一端留下很大的偏移。只转换一次，
        // 新版手动输入的数值即使跨过中点也保持不变。
        if layout.position != Auto
            && layout.taskbar_offset != 0
            && key.get_u32("anchorOffsetPx").is_err()
            && let Some((span, midpoint_twice)) = layout.taskbar_geometry()
        {
            let x = layout.taskbar_offset + if layout.position == Right { span } else { 0 };
            layout.anchor_at(x, span, 2 * x - midpoint_twice);
            if let Err(error) = CURRENT_USER
                .create(KEY)
                .and_then(|key| layout.write_position(&key))
            {
                eprintln!("无法保存任务栏定位: {error}");
            }
        }
        layout
    }

    fn read(key: &Key) -> Self {
        let color_mode = match key.get_string("colorMode").as_deref() {
            Ok("light") => ColorMode::Light,
            Ok("dark") => ColorMode::Dark,
            _ => ColorMode::System,
        };
        let mut layout = Self {
            color_mode,
            ..Self::default()
        };
        if let Ok(zoom) = key.get_u32("desktopZoom")
            && (100..=MAX_ZOOM).contains(&zoom)
        {
            layout.desktop_zoom = zoom;
        }
        if let Ok(coords) = key.get_string("floating")
            && let Some((x, y)) = coords.split_once(',')
        {
            layout.floating = x.parse().ok().zip(y.parse().ok());
        }
        if let Ok(width) = key.get_u32("panelWidth")
            && PanelWidth::RANGE.contains(&width)
        {
            layout.width = PanelWidth(width);
        }
        if let Ok(value) = key.get_string("position") {
            if value == "custom" {
                if let Ok(ratio) = key.get_u32("panelOffset")
                    && ratio <= FULL_RANGE
                    && let Some((span, midpoint_twice)) = layout.taskbar_geometry()
                {
                    let x = (span as f64 * ratio as f64 / FULL_RANGE as f64).round() as i32;
                    layout.anchor_at(x, span, 2 * x - midpoint_twice);
                }
            } else if let Some(&(position, _)) = POSITIONS.iter().find(|p| p.1 == value) {
                layout.position = position;
                layout.taskbar_offset = key
                    .get_u32("anchorOffsetPx")
                    .or_else(|_| key.get_u32("taskbarOffsetPx"))
                    .map(|v| v as i32)
                    .ok()
                    .filter(|v| Self::OFFSET_RANGE.contains(v))
                    .unwrap_or_default();
            }
        }
        let flag = |name: &str, default: bool| match key.get_u32(name) {
            Ok(0) => false,
            Ok(1) => true,
            _ => default,
        };
        layout.desktop_capsule = flag("desktopCapsule", layout.desktop_capsule);
        for (gesture, key_name, _) in Gesture::ALL {
            if let Ok(id) = key.get_u32(key_name)
                && let Some(&(action, _)) =
                    MouseAction::OPTIONS.iter().find(|(a, _)| *a as u32 == id)
            {
                layout.mouse[gesture as usize] = action;
            }
        }
        layout.rotate_cover = flag("rotateCover", layout.rotate_cover);
        layout.edge_auto_hide = flag("edgeAutoHide", layout.edge_auto_hide);
        if let Ok(width) = key.get_u32("edgeTabWidth")
            && Self::TAB_WIDTH_RANGE.contains(&width)
        {
            layout.tab_width = width;
        }
        layout.pause_shrink = flag("pauseShrink", layout.pause_shrink);
        layout.click_through = flag("clickThrough", layout.click_through);
        layout.hide_fullscreen = flag("hideFullscreen", layout.hide_fullscreen);
        layout.lyrics_style.alignment = match key.get_u32("lyricsCentered") {
            Ok(0) => LyricsAlignment::Left,
            Ok(1) => LyricsAlignment::Center,
            _ => layout.lyrics_style.alignment,
        };
        if let Ok(size) = key.get_u32("lyricsFontSize")
            && LyricsStyle::SIZE_RANGE.contains(&size)
        {
            layout.lyrics_style.size = size;
        }
        layout.lyrics_style.single = flag("lyricsSingleLine", layout.lyrics_style.single);
        layout.lyrics_hidden = flag("lyricsHidden", layout.lyrics_hidden);
        layout.progress_gradient = key
            .get_string("progressStyle")
            .is_ok_and(|s| s == "vertical-gradient");
        if let Ok(value) = key.get_string("progressPosition") {
            layout.progress_top = value != "bottom";
        }
        if let Ok(value @ 0..=100) = key.get_u32("blurTransparency") {
            layout.background_transparency = value;
        }
        if let Ok(value) = key.get_string("backgroundStyle") {
            if value == "transparent" {
                layout.background = BackgroundStyle::Transparent;
                layout.background_transparency = 100;
            } else if let Some((style, ..)) = BACKGROUNDS.iter().find(|b| b.1 == value) {
                layout.background = *style;
            }
        }
        layout.taskbar_first = match key.get_string("occlusion").as_deref() {
            Ok("component") => false,
            Ok("taskbar") => true,
            _ => layout.taskbar_first,
        };
        layout
    }

    pub fn save_changes(self, previous: Self) -> windows_registry::Result<()> {
        self.write(&CURRENT_USER.create(KEY)?, Some(previous))
    }

    fn write_position(self, key: &Key) -> windows_registry::Result<()> {
        let id = POSITIONS.iter().find(|p| p.0 == self.position).unwrap().1;
        key.set_string("position", id)?;
        key.set_u32("anchorOffsetPx", self.taskbar_offset as u32)
    }

    // 只有读写兼容性测试需要全量写入。滑块、步进按钮和拖动共用增量保存。
    fn write(self, key: &Key, previous: Option<Self>) -> windows_registry::Result<()> {
        let all = previous.is_none();
        let old = previous.unwrap_or_default();
        if all || self.position != old.position || self.taskbar_offset != old.taskbar_offset {
            self.write_position(key)?;
        }
        if all || self.floating != old.floating {
            let coords = self
                .floating
                .map(|(x, y)| format!("{x},{y}"))
                .unwrap_or_default();
            key.set_string("floating", coords)?;
        }
        if all || self.color_mode != old.color_mode {
            key.set_string(
                "colorMode",
                match self.color_mode {
                    ColorMode::System => "system",
                    ColorMode::Dark => "dark",
                    ColorMode::Light => "light",
                },
            )?;
        }
        for (gesture, name, _) in Gesture::ALL {
            let i = gesture as usize;
            if all || self.mouse[i] != old.mouse[i] {
                key.set_u32(name, self.mouse[i] as u32)?;
            }
        }
        let number = |name: &str, field: fn(&Self) -> u32| {
            let value = field(&self);
            if all || value != field(&old) {
                key.set_u32(name, value)?;
            }
            windows_registry::Result::Ok(())
        };
        number("desktopCapsule", |s| s.desktop_capsule.into())?;
        number("rotateCover", |s| s.rotate_cover.into())?;
        number("edgeTabWidth", |s| s.tab_width)?;
        number("edgeAutoHide", |s| s.edge_auto_hide.into())?;
        number("pauseShrink", |s| s.pause_shrink.into())?;
        number("clickThrough", |s| s.click_through.into())?;
        number("hideFullscreen", |s| s.hide_fullscreen.into())?;
        number("lyricsCentered", |s| s.lyrics_style.alignment as u32)?;
        number("lyricsFontSize", |s| s.lyrics_style.size)?;
        number("lyricsSingleLine", |s| s.lyrics_style.single.into())?;
        number("lyricsHidden", |s| s.lyrics_hidden.into())?;
        number("desktopZoom", |s| s.desktop_zoom)?;
        number("panelWidth", |s| s.width.0)?;
        if all || self.progress_gradient != old.progress_gradient {
            key.set_string(
                "progressStyle",
                if self.progress_gradient {
                    "vertical-gradient"
                } else {
                    "line"
                },
            )?;
        }
        if all || self.progress_top != old.progress_top {
            key.set_string(
                "progressPosition",
                if self.progress_top { "top" } else { "bottom" },
            )?;
        }
        // 旧 transparent 模式隐含 100%，更改透明度时同时迁移样式。
        if all
            || self.background != old.background
            || self.background_transparency != old.background_transparency
        {
            let id = BACKGROUNDS
                .iter()
                .find(|b| b.0 == self.background)
                .unwrap()
                .1;
            key.set_string("backgroundStyle", id)?;
            key.set_u32("blurTransparency", self.background_transparency)?;
        }
        if all || self.taskbar_first != old.taskbar_first {
            key.set_string(
                "occlusion",
                if self.taskbar_first {
                    "taskbar"
                } else {
                    "component"
                },
            )?;
        }
        Ok(())
    }

    pub fn select(&mut self, id: &str) {
        match id {
            "desktop-default" => self.desktop_capsule = false,
            "desktop-capsule" => self.desktop_capsule = true,
            "rotate-cover" => self.rotate_cover = !self.rotate_cover,
            "edge-auto-hide" => self.edge_auto_hide = !self.edge_auto_hide,
            "pause-shrink" => self.pause_shrink = !self.pause_shrink,
            "click-through" => self.click_through = !self.click_through,
            "hide-fullscreen" => self.hide_fullscreen = !self.hide_fullscreen,
            "lyrics-single" => self.lyrics_style.single = true,
            "lyrics-double" => self.lyrics_style.single = false,
            "lyrics-left" => self.lyrics_style.alignment = LyricsAlignment::Left,
            "lyrics-center" => self.lyrics_style.alignment = LyricsAlignment::Center,
            "lyrics" => self.lyrics_hidden = !self.lyrics_hidden,
            "progress-line" => self.progress_gradient = false,
            "progress-gradient" => self.progress_gradient = true,
            "progress-top" => self.progress_top = true,
            "progress-bottom" => self.progress_top = false,
            "mode-system" => self.color_mode = ColorMode::System,
            "mode-dark" => self.color_mode = ColorMode::Dark,
            "mode-light" => self.color_mode = ColorMode::Light,
            "component" => self.taskbar_first = false,
            "taskbar" => self.taskbar_first = true,
            _ => {
                if let Some((style, ..)) = BACKGROUNDS.iter().find(|b| b.2 == id) {
                    self.background = *style;
                } else if let Some(p) = POSITIONS.iter().find(|p| p.1 == id)
                    && self.position != p.0
                {
                    self.taskbar_offset = 0;
                    self.position = p.0;
                }
            }
        }
    }
}

impl Position {
    pub(super) fn resolve(self) -> Self {
        if self != Auto {
            return self;
        }
        let alignment = CURRENT_USER
            .open(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced")
            .and_then(|key| key.get_u32("TaskbarAl"))
            .unwrap_or(1);
        if alignment == 0 { Right } else { Left }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/layout.settings.rs"]
mod tests;
