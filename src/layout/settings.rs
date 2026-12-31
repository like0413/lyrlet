//! 布局设置的读写和菜单映射。注册表键名与旧版设置保持兼容。
use super::{
    BackgroundStyle, DragLocks, FULL_RANGE, Layout, MAX_ZOOM, PanelWidth, Position, Position::*,
};
use cpui_desktop::{TrayItem, TrayMenu};
use windows_registry::{CURRENT_USER, Key};

const POSITIONS: [(Position, &str, &str); 3] = [
    (Auto, "auto", "自动"),
    (Left, "left", "居左"),
    (Right, "right", "居右"),
];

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
        // 未单独设置位置或宽度时，使用统一的拖动锁定值。
        let legacy = key.get_u32("dragLocked").unwrap_or(0);
        layout.locks = DragLocks {
            position: key.get_u32("positionLocked").unwrap_or(legacy) == 1,
            width: key.get_u32("widthLocked").unwrap_or(legacy) == 1,
        };
        // 旧版未保存该项，沿用贴边自动隐藏。
        layout.edge_auto_hide = key.get_u32("edgeAutoHide").unwrap_or(1) != 0;
        layout.lyrics_centered = key.get_u32("lyricsCentered").unwrap_or(0) == 1;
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
        key.set_u32("edgeAutoHide", u32::from(self.edge_auto_hide))?;
        key.set_u32("lyricsCentered", u32::from(self.lyrics_centered))?;
        key.set_u32("lyricsHidden", u32::from(self.lyrics_hidden))?;
        key.set_u32("desktopZoom", self.desktop_zoom)?;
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
            .submenu(
                "歌词对齐",
                TrayMenu::new()
                    .item(TrayItem::new("lyrics-left", "左对齐").checked(!self.lyrics_centered))
                    .item(TrayItem::new("lyrics-center", "居中").checked(self.lyrics_centered)),
            )
            .item(TrayItem::new("edge-auto-hide", "贴边自动隐藏").checked(self.edge_auto_hide))
            .item(TrayItem::new("lyrics", "显示歌词").checked(!self.lyrics_hidden))
    }

    pub fn select(&mut self, id: &str) {
        match id {
            "edge-auto-hide" => self.edge_auto_hide = !self.edge_auto_hide,
            "lyrics-left" => self.lyrics_centered = false,
            "lyrics-center" => self.lyrics_centered = true,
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
