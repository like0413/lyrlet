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
    pub fn load() -> Self {
        CURRENT_USER
            .open(KEY)
            .map(|key| Self::read(&key))
            .unwrap_or_default()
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
        key.set_string(
            "colorMode",
            match self.color_mode {
                ColorMode::System => "system",
                ColorMode::Dark => "dark",
                ColorMode::Light => "light",
            },
        )?;
        key.set_u32("desktopCapsule", u32::from(self.desktop_capsule))?;
        for (gesture, name, _) in Gesture::ALL {
            key.set_u32(name, self.mouse[gesture as usize] as u32)?;
        }
        key.set_u32("rotateCover", u32::from(self.rotate_cover))?;
        key.set_u32("edgeAutoHide", u32::from(self.edge_auto_hide))?;
        key.set_u32("lyricsCentered", self.lyrics_style.alignment as u32)?;
        key.set_u32("lyricsFontSize", self.lyrics_style.size)?;
        key.set_u32("lyricsSingleLine", u32::from(self.lyrics_style.single))?;
        key.set_u32("lyricsHidden", u32::from(self.lyrics_hidden))?;
        key.set_u32("blurTransparency", self.background_transparency)?;
        key.set_u32("desktopZoom", self.desktop_zoom)?;
        key.set_u32("panelWidth", self.width.0)?;
        key.set_string(
            "progressStyle",
            if self.progress_gradient {
                "vertical-gradient"
            } else {
                "line"
            },
        )?;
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

    pub fn select(&mut self, id: &str) {
        match id {
            "desktop-default" => self.desktop_capsule = false,
            "desktop-capsule" => self.desktop_capsule = true,
            "rotate-cover" => self.rotate_cover = !self.rotate_cover,
            "edge-auto-hide" => self.edge_auto_hide = !self.edge_auto_hide,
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
                } else if let Some(p) = POSITIONS.iter().find(|p| p.1 == id) {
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
