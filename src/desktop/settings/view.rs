use super::{Event, Model, PENDING};
use crate::layout::{
    BackgroundStyle, ColorMode, Gesture, LyricsAlignment, LyricsStyle, MouseAction, Position,
};
use cpui::{App, Bitmap, Color, Key, Theme, Ui};
use cpui_desktop::TrayEvent;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Page {
    General,
    Panel,
    Lyrics,
    Mouse,
    About,
}

pub(super) struct Settings {
    pub model: Model,
    pub logo: Bitmap,
    pub page: Page,
    pub changelog: Option<usize>,
}

pub(super) fn theme(mode: ColorMode) -> Theme {
    if mode.light(crate::taskbar::system_light_theme()) {
        return Theme {
            font_size: 15.,
            font_size_sm: 13.,
            control_height: 36.,
            background: Color::hex(0xf3f3f2),
            surface: Color::hex(0xffffff),
            muted: Color::hex(0xe7e7e6),
            accent: Color::hex(0x007c71),
            accent_hover: Color::hex(0x006c62),
            accent_active: Color::hex(0x005e55),
            ring: Color::hex(0x007c71),
            ..Theme::light()
        };
    }
    Theme {
        font_size: 15.,
        font_size_sm: 13.,
        control_height: 36.,
        background: Color::hex(0x252524),
        surface: Color::hex(0x1e1e1d),
        muted: Color::hex(0x343433),
        border: Color::hex(0x363635),
        accent: Color::hex(0x56d9c7),
        accent_hover: Color::hex(0x75e6d6),
        accent_active: Color::hex(0x3bc4b3),
        ring: Color::hex(0x56d9c7),
        ..Theme::dark()
    }
}

fn emit(event: Event) {
    PENDING.with_borrow_mut(|queue| queue.push(event));
}

fn menu(id: &str) {
    emit(Event::Tray(TrayEvent::Menu(id.to_owned())));
}

fn setting(ui: &mut Ui<'_>, title: &str, control: impl FnOnce(&mut Ui<'_>)) {
    ui.row()
        .w_fill()
        .items_center()
        .bg_surface()
        .rounded_lg()
        .px(16)
        .h(50)
        .gap(12)
        .children(|ui| {
            ui.text(title).w_fill().font_medium();
            control(ui);
        });
}

fn section(ui: &mut Ui<'_>, title: &str) {
    ui.row().px(4).py(8).children(|ui| {
        ui.text(title).text_sm().font_semibold().muted();
    });
}

fn toggle(ui: &mut Ui<'_>, title: &str, mut on: bool, id: &str) {
    setting(ui, title, |ui| {
        if ui.switch(&mut on, "").aria_label(title).changed() {
            menu(id);
        }
    });
}

fn choice(
    ui: &mut Ui<'_>,
    title: &str,
    mut selected: &'static str,
    items: &[(&'static str, &str)],
) {
    setting(ui, title, |ui| {
        let changed = ui
            .segmented(&mut selected)
            .aria_label(title)
            .children(|group| {
                for &(id, label) in items {
                    group.item(id, label);
                }
            });
        if changed {
            menu(selected);
        }
    });
}

impl App for Settings {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if ui.key_pressed(Key::Escape) && self.changelog.take().is_none() {
            ui.quit();
        }
        ui.column().fill().children(|ui| {
            ui.row()
                .w_fill()
                .h(super::TITLE_HEIGHT)
                .pl(12)
                .pr(6)
                .gap(6)
                .items_center()
                .children(|ui| {
                    ui.image(&self.logo).size(18, 18);
                    ui.text("设置").text_sm().font_medium();
                    ui.spacer();
                    if ui
                        .button("×")
                        .ghost()
                        .w(36)
                        .aria_label("关闭设置")
                        .clicked()
                    {
                        ui.quit();
                    }
                });
            if let Some(version) = &mut self.changelog {
                if changelog(ui, version) {
                    self.changelog = None;
                }
                return;
            }
            ui.column().fill().pt(6).gap(5).children(|ui| {
                ui.row().w_fill().justify_center().pb(13).children(|ui| {
                    ui.tabs(
                        &mut self.page,
                        &[
                            (Page::General, "常规"),
                            (Page::Panel, "面板"),
                            (Page::Lyrics, "歌词"),
                            (Page::Mouse, "交互"),
                            (Page::About, "关于"),
                        ],
                    );
                });
                ui.key(self.page, |ui| {
                    ui.scroll()
                        .fill()
                        .px(18)
                        .pb(18)
                        .gap(5)
                        .children(|ui| self.content(ui));
                });
            });
        });
    }
}

impl Settings {
    fn content(&mut self, ui: &mut Ui<'_>) {
        let m = &self.model;
        let l = m.layout;
        match self.page {
            Page::Panel => {
                section(ui, "通用");
                choice(
                    ui,
                    "背景样式",
                    match l.background {
                        BackgroundStyle::Cover => "background-cover",
                        BackgroundStyle::Transparent => "background-transparent",
                    },
                    &[
                        ("background-cover", "封面模糊"),
                        ("background-transparent", "透明"),
                    ],
                );
                if l.background == BackgroundStyle::Transparent {
                    setting(ui, "背景透明度", |ui| {
                        let mut value = l.background_transparency;
                        if ui
                            .slider(&mut value, 0..=100)
                            .w(138)
                            .aria_label("背景透明度")
                            .changed()
                        {
                            emit(Event::BackgroundTransparency(value));
                        }
                        ui.text(format!("{value}%")).w(44);
                    });
                }
                choice(
                    ui,
                    "进度条样式",
                    if l.progress_gradient {
                        "progress-gradient"
                    } else {
                        "progress-line"
                    },
                    &[("progress-line", "线条"), ("progress-gradient", "竖型渐变")],
                );
                if !l.progress_gradient {
                    choice(
                        ui,
                        "进度条位置",
                        if l.progress_top {
                            "progress-top"
                        } else {
                            "progress-bottom"
                        },
                        &[("progress-top", "顶部"), ("progress-bottom", "底部")],
                    );
                }
                section(ui, "任务栏");
                let position = match l.position {
                    Position::Auto => "auto",
                    Position::Left => "left",
                    Position::Right => "right",
                };
                choice(
                    ui,
                    "面板位置",
                    position,
                    &[("auto", "自动"), ("left", "居左"), ("right", "居右")],
                );
                setting(ui, "水平偏移（px）", |ui| {
                    let mut offset = l.taskbar_offset;
                    if ui
                        .number_input(&mut offset, super::Layout::OFFSET_RANGE)
                        .step(1)
                        .steppers_around()
                        .w(72)
                        .aria_label("任务栏水平偏移")
                        .changed()
                    {
                        emit(Event::TaskbarOffset(offset));
                    }
                });
                choice(
                    ui,
                    "遮挡策略",
                    if l.taskbar_first {
                        "taskbar"
                    } else {
                        "component"
                    },
                    &[("component", "面板优先"), ("taskbar", "任务栏优先")],
                );
                section(ui, "桌面悬浮");
                choice(
                    ui,
                    "样式",
                    if l.desktop_capsule {
                        "desktop-capsule"
                    } else {
                        "desktop-default"
                    },
                    &[("desktop-default", "默认"), ("desktop-capsule", "胶囊")],
                );
                if l.desktop_capsule {
                    toggle(ui, "胶囊封面旋转", l.rotate_cover, "rotate-cover");
                }
                toggle(ui, "贴边自动隐藏", l.edge_auto_hide, "edge-auto-hide");
                setting(ui, "贴边露出宽度", |ui| {
                    let mut width = l.tab_width;
                    if ui
                        .number_input(&mut width, super::Layout::TAB_WIDTH_RANGE)
                        .step(1)
                        .steppers_around()
                        .w(60)
                        .aria_label("贴边露出宽度")
                        .changed()
                    {
                        emit(Event::TabWidth(width));
                    }
                });
                toggle(ui, "暂停时收缩为封面", l.pause_shrink, "pause-shrink");
                toggle(ui, "鼠标穿透", l.click_through, "click-through");
                toggle(ui, "全屏时隐藏", l.hide_fullscreen, "hide-fullscreen");
            }
            Page::General => {
                choice(
                    ui,
                    "颜色模式",
                    match l.color_mode {
                        ColorMode::System => "mode-system",
                        ColorMode::Dark => "mode-dark",
                        ColorMode::Light => "mode-light",
                    },
                    &[
                        ("mode-system", "系统"),
                        ("mode-dark", "深色"),
                        ("mode-light", "浅色"),
                    ],
                );
                toggle(ui, "开机自启", m.startup, "startup");
            }
            Page::Lyrics => {
                toggle(ui, "显示歌词", !l.lyrics_hidden, "lyrics");
                choice(
                    ui,
                    "歌词对齐",
                    match l.lyrics_style.alignment {
                        LyricsAlignment::Left => "lyrics-left",
                        LyricsAlignment::Center => "lyrics-center",
                    },
                    &[("lyrics-left", "左对齐"), ("lyrics-center", "居中")],
                );
                choice(
                    ui,
                    "歌词行数",
                    if l.lyrics_style.single {
                        "lyrics-single"
                    } else {
                        "lyrics-double"
                    },
                    &[("lyrics-single", "单行"), ("lyrics-double", "双行")],
                );
                setting(ui, "字体大小", |ui| {
                    let mut size = l.lyrics_style.size;
                    if ui
                        .number_input(&mut size, LyricsStyle::SIZE_RANGE)
                        .step(1)
                        .steppers_around()
                        .w(60)
                        .aria_label("歌词字体大小")
                        .changed()
                    {
                        emit(Event::LyricsSize(size));
                    }
                });
            }
            Page::Mouse => {
                section(ui, "封面");
                setting(ui, "拖动封面", |ui| {
                    ui.text("移动面板").muted();
                });
                for (gesture, _, title) in Gesture::ALL {
                    if gesture == Gesture::Middle {
                        section(ui, "整个面板");
                    }
                    let mut action = l.mouse[gesture as usize];
                    setting(ui, title, |ui| {
                        if ui
                            .select(&mut action, &MouseAction::OPTIONS)
                            .w(172)
                            .aria_label(title)
                            .changed()
                        {
                            emit(Event::Mouse(gesture, action));
                        }
                    });
                }
            }
            Page::About => {
                ui.column()
                    .w_fill()
                    .items_center()
                    .pt(28)
                    .gap(10)
                    .children(|ui| {
                        ui.image(&self.logo).size(64, 64);
                        ui.heading(env!("LYRLET_NAME"));
                        ui.text(concat!("v", env!("CARGO_PKG_VERSION")))
                            .text_sm()
                            .muted();
                        ui.row().items_center().gap(6).children(|ui| {
                            ui.text(env!("CARGO_PKG_AUTHORS"));
                            ui.text("·").muted();
                            let url = env!("CARGO_PKG_REPOSITORY");
                            if ui
                                .button(url.trim_start_matches("https://"))
                                .link()
                                .aria_label(url)
                                .clicked()
                            {
                                menu("github");
                            }
                        });
                        ui.row().pt(12).gap(10).items_center().children(|ui| {
                            if ui
                                .button(&m.update.0)
                                .outline()
                                .disabled(m.update.1)
                                .clicked()
                            {
                                menu("update");
                            }
                            if ui.button("更新日志").ghost().clicked() {
                                self.changelog = Some(0);
                            }
                        });
                    });
            }
        }
    }
}

fn changelog(ui: &mut Ui<'_>, selected: &mut usize) -> bool {
    // 与发布脚本共用版本标题，只在首次打开时拆分并清理 Markdown。
    static RELEASES: std::sync::LazyLock<Vec<(String, String)>> = std::sync::LazyLock::new(|| {
        include_str!("../../../CHANGELOG.md")
            .split("\n## [")
            .skip(1)
            .filter_map(|entry| {
                let (header, body) = entry.split_once('\n')?;
                let version = header.split_once(']')?.0;
                let body = body.trim();
                if body.is_empty() {
                    return None;
                }
                let title = if version == "未发布" {
                    version.to_owned()
                } else {
                    format!("v{version}")
                };
                Some((title, body.replace("**", "").replace('`', "")))
            })
            .collect()
    });
    static VERSIONS: std::sync::LazyLock<Vec<(usize, &str)>> = std::sync::LazyLock::new(|| {
        RELEASES
            .iter()
            .enumerate()
            .map(|(i, (title, _))| (i, title.as_str()))
            .collect()
    });
    let mut back = false;
    ui.row()
        .w_fill()
        .px(18)
        .py(8)
        .items_center()
        .gap(8)
        .children(|ui| {
            back = ui.button("返回").ghost().aria_label("返回关于").clicked();
            ui.text("更新日志").font_semibold();
            ui.spacer();
            ui.select(selected, &VERSIONS).w(126).aria_label("版本");
        });
    ui.key(("changelog", *selected), |ui| {
        ui.scroll().fill().px(18).pb(18).children(|ui| {
            ui.column()
                .w_fill()
                .bg_surface()
                .rounded_lg()
                .p(16)
                .gap(12)
                .children(|ui| {
                    for line in RELEASES[*selected]
                        .1
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if let Some(title) = line.strip_prefix("### ") {
                            ui.text(title).font_semibold();
                        } else if let Some(text) = line.strip_prefix("- ") {
                            ui.row().w_fill().items_start().gap(8).children(|ui| {
                                ui.text("•").muted().line_height(22);
                                ui.text(text).w_fill().line_height(22);
                            });
                        } else {
                            ui.text(line).w_fill().line_height(22);
                        }
                    }
                });
        });
    });
    back
}
