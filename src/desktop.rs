use crate::layout::Layout;
use cpui::{Bitmap, Waker};
use cpui_desktop::{SingleInstance, Tray, TrayEvent, TrayItem, TrayMenu};

pub const APP_ID: &str = env!("LYRLET_ID");
pub const NAME: &str = env!("LYRLET_NAME");
const TRAY_ICON: &[u8] = include_bytes!(concat!("../assets/", env!("LYRLET_TRAY")));

mod licenses;
mod startup;

// CPUI 的托盘使用原生 HMENU。Windows 11 需要进程先允许菜单跟随应用主题。
fn follow_menu_theme() {
    use windows::{
        Win32::System::LibraryLoader::{
            GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
        },
        core::{PCSTR, w},
    };
    // SAFETY: 只加载系统目录的 UxTheme，模块随进程保留。Windows 11 的
    // SetPreferredAppMode 是未公开导出，缺失时保留 Windows 默认菜单样式。
    unsafe {
        let Ok(module) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
        else {
            return;
        };
        if let Some(proc) = GetProcAddress(module, PCSTR(135usize as *const u8)) {
            type SetPreferredAppMode = unsafe extern "system" fn(i32) -> i32;
            let set_mode: SetPreferredAppMode = std::mem::transmute(proc);
            const ALLOW_DARK: i32 = 1;
            set_mode(ALLOW_DARK);
        }
    }
}

pub struct Desktop {
    instance: SingleInstance,
    updater: crate::update::Updater,
    tray: Option<Tray>,
    tray_retry: Option<(usize, Waker, Bitmap)>,
    pub enabled: bool,
    pub layout: Layout,
}

#[derive(PartialEq, Debug)]
pub enum Change {
    None,
    Panel,
    Exit,
}

impl Desktop {
    pub fn new(instance: SingleInstance, wake: Waker) -> Result<Self, cpui::ImageError> {
        instance.wake_with(wake.clone());
        follow_menu_theme();
        startup::initialize();
        let icon = Bitmap::from_png(TRAY_ICON)?;
        let tray = Self::create_tray(&icon, &wake);
        let tray_retry = tray.is_none().then(|| {
            crate::diagnostic(
                "tray",
                format_args!("托盘创建失败，开机自启注册状态 {}", startup::enabled()),
            );
            let id =
                unsafe { windows::Win32::UI::WindowsAndMessaging::SetTimer(None, 0, 3000, None) };
            (id, wake.clone(), icon)
        });
        let desktop = Self {
            instance,
            updater: crate::update::Updater::new(wake),
            tray,
            tray_retry,
            enabled: true,
            layout: Layout::load(),
        };
        desktop.update_menu();
        Ok(desktop)
    }

    fn create_tray(icon: &Bitmap, wake: &Waker) -> Option<Tray> {
        let tray = Tray::new(APP_ID, icon).ok()?;
        tray.wake_with(wake.clone());
        tray.set_tooltip(NAME);
        Some(tray)
    }

    fn update_menu(&self) {
        if let Some(tray) = &self.tray {
            tray.set_menu(
                &self
                    .layout
                    .menu(TrayMenu::new())
                    .item(TrayItem::new("startup", "开机自启").checked(startup::enabled()))
                    .separator()
                    .item(self.updater.item())
                    .submenu(
                        "关于",
                        TrayMenu::new()
                            .item(
                                TrayItem::new(
                                    "version",
                                    concat!(env!("LYRLET_NAME"), " v", env!("CARGO_PKG_VERSION")),
                                )
                                .disabled(true),
                            )
                            .item(TrayItem::new("licenses", "开源许可")),
                    )
                    .item(TrayItem::new(
                        "exit",
                        if self.updater.ready() {
                            "退出并更新".into()
                        } else {
                            format!("退出 {NAME}")
                        },
                    )),
            );
        }
    }

    pub fn commit_drag(&mut self, layout: Layout) {
        if layout == self.layout {
            return;
        }
        self.layout = layout;
        if let Err(error) = layout.save() {
            eprintln!("无法保存面板布局: {error}");
        }
        self.update_menu();
    }

    pub fn on_timer(&mut self, id: usize) -> bool {
        if let Some((timer, wake, icon)) = &self.tray_retry
            && *timer == id
        {
            if let Some(tray) = Self::create_tray(icon, wake) {
                self.tray = Some(tray);
                self.stop_retry();
                self.update_menu();
            }
            return false;
        }
        let ready = self.updater.ready();
        let exit = self.updater.on_timer(id);
        if ready && !self.updater.ready() {
            self.update_menu();
        }
        exit
    }

    fn stop_retry(&mut self) {
        if let Some((id, _, _)) = self.tray_retry.take()
            && id != 0
        {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(None, id);
            }
        }
    }

    pub fn poll(&mut self) -> Change {
        let was_enabled = self.enabled;
        let previous = self.layout;
        if let Some(tray) = &self.tray {
            for event in tray.events() {
                match event {
                    TrayEvent::Clicked => self.enabled = !self.enabled,
                    TrayEvent::Menu(id) if id == "startup" => {
                        if let Err(error) = startup::toggle() {
                            eprintln!("无法更改开机自启: {error}");
                        }
                        self.update_menu();
                    }
                    TrayEvent::Menu(id) if id == "licenses" => {
                        if let Err(error) = licenses::show() {
                            crate::diagnostic("licenses", format_args!("打开开源许可失败 {error}"));
                        }
                    }
                    TrayEvent::Menu(id) if id == "update" => {
                        if self.updater.select() {
                            return Change::Exit;
                        }
                        self.update_menu();
                    }
                    TrayEvent::Menu(id) if id == "exit" => {
                        if self.updater.request_exit() {
                            return Change::Exit;
                        }
                        self.update_menu();
                    }
                    TrayEvent::Menu(id) => self.layout.select(&id),
                    _ => {}
                }
            }
        }
        if self.updater.poll() {
            self.update_menu();
        }
        if self.instance.activations().next().is_some() {
            self.enabled = true;
        }
        if previous != self.layout
            && let Err(error) = self.layout.save()
        {
            eprintln!("无法保存面板布局: {error}");
        }
        if was_enabled == self.enabled && previous == self.layout {
            return Change::None;
        }
        if previous != self.layout {
            self.update_menu();
        }
        Change::Panel
    }
}

#[cfg(test)]
#[path = "../tests/unit/desktop.rs"]
mod tests;

impl Drop for Desktop {
    fn drop(&mut self) {
        self.stop_retry();
    }
}
