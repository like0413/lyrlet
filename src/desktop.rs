use crate::layout::Layout;
use cpui::{Bitmap, Waker};
use cpui_desktop::{SingleInstance, Tray, TrayEvent, TrayItem, TrayMenu};

pub const APP_ID: &str = env!("LYRLET_ID");
pub const NAME: &str = env!("LYRLET_NAME");
const TRAY_ICON: &[u8] = include_bytes!(concat!("../assets/", env!("LYRLET_TRAY")));

mod startup {
    use windows_registry::{CURRENT_USER, Key};

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const APP_KEY: &str = concat!(r"Software\", env!("LYRLET_ID"));
    const PREFERENCE: &str = "startupEnabled";
    use super::NAME;

    fn command() -> std::io::Result<String> {
        let exe = std::env::current_exe()?;
        let path = exe.to_str().ok_or(std::io::ErrorKind::InvalidData)?;
        Ok(format!("\"{path}\""))
    }

    fn registered(key: &Key, command: &str) -> bool {
        key.get_string(NAME)
            .is_ok_and(|value| value.eq_ignore_ascii_case(command))
    }

    fn preference(key: &Key) -> Option<bool> {
        key.get_u32(PREFERENCE).ok().map(|value| value != 0)
    }

    fn set_preference(key: &Key, enabled: bool) -> windows_registry::Result<()> {
        key.set_u32(PREFERENCE, u32::from(enabled))
    }

    fn set_registered(key: &Key, command: &str, enabled: bool) -> windows_registry::Result<()> {
        if enabled {
            key.set_string(NAME, command)
        } else if key.get_value(NAME).is_ok() {
            key.remove_value(NAME)
        } else {
            Ok(())
        }
    }

    pub fn enabled() -> bool {
        match (CURRENT_USER.open(RUN), command()) {
            (Ok(key), Ok(command)) => registered(&key, &command),
            _ => false,
        }
    }

    // 未保存过选择时默认启用自启；用户取消勾选后记住选择，不在下次启动时重新启用。
    pub fn initialize() {
        let desired = CURRENT_USER
            .open(APP_KEY)
            .ok()
            .and_then(|key| preference(&key))
            .unwrap_or(true);
        if let Err(error) = apply(desired) {
            eprintln!("无法应用开机自启设置: {error}");
        }
    }

    fn apply(enabled: bool) -> Result<(), Box<dyn std::error::Error>> {
        let command = command()?;
        set_registered(&CURRENT_USER.create(RUN)?, &command, enabled)?;
        set_preference(&CURRENT_USER.create(APP_KEY)?, enabled)?;
        Ok(())
    }

    pub fn toggle() -> Result<(), Box<dyn std::error::Error>> {
        apply(!enabled())
    }

    #[cfg(test)]
    fn toggle_entry(key: &Key, command: &str) -> windows_registry::Result<()> {
        if registered(key, command) {
            key.remove_value(NAME)
        } else {
            key.set_string(NAME, command)
        }
    }

    #[test]
    fn startup_round_trip() -> windows_registry::Result<()> {
        // 测试使用自动回滚的事务，不触碰实际登录启动项。
        let tx = windows_registry::Transaction::new()?;
        let key = CURRENT_USER
            .options()
            .read()
            .write()
            .create()
            .transaction(&tx)
            .open(r"Software\Lyrlet\Test")?;
        let cmd = command().unwrap();
        assert_eq!(
            cmd,
            format!("\"{}\"", std::env::current_exe().unwrap().display())
        );
        toggle_entry(&key, &cmd)?;
        assert!(registered(&key, &cmd));
        toggle_entry(&key, &cmd)?;
        assert!(key.get_value(NAME).is_err());
        assert_eq!(preference(&key), None);
        assert!(preference(&key).unwrap_or(true));
        set_preference(&key, false)?;
        assert_eq!(preference(&key), Some(false));
        set_preference(&key, true)?;
        assert_eq!(preference(&key), Some(true));
        Ok(())
    }
}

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
        let tray = match Tray::new(APP_ID, &icon) {
            Ok(tray) => {
                tray.wake_with(wake.clone());
                tray.set_tooltip(NAME);
                Some(tray)
            }
            Err(error) => {
                // 托盘不可用时仍允许任务栏面板挂载。
                eprintln!("系统托盘不可用: {error}");
                None
            }
        };
        let desktop = Self {
            instance,
            updater: crate::update::Updater::new(wake),
            tray,
            enabled: true,
            layout: Layout::load(),
        };
        desktop.update_menu();
        Ok(desktop)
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
        let ready = self.updater.ready();
        let exit = self.updater.on_timer(id);
        if ready && !self.updater.ready() {
            self.update_menu();
        }
        exit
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
mod tests {
    use super::*;
    use cpui_desktop::Acquired;

    #[test]
    fn second_launch_restores_hidden_panel() {
        let id = format!("{APP_ID}.test-{}", std::process::id());
        let Acquired::Held(instance) = SingleInstance::acquire(&id).unwrap() else {
            panic!("test instance already running");
        };
        let (tx, rx) = std::sync::mpsc::channel();
        instance.wake_with(Waker::new(move || {
            let _ = tx.send(());
        }));
        let mut desktop = Desktop {
            instance,
            updater: crate::update::Updater::new(Waker::new(|| {})),
            tray: None,
            enabled: false,
            layout: Layout::default(),
        };
        assert!(matches!(
            SingleInstance::acquire(&id).unwrap(),
            Acquired::Forwarded
        ));
        rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        assert_eq!(desktop.poll(), Change::Panel);
        assert!(desktop.enabled);
        assert_eq!(desktop.poll(), Change::None);
    }

    #[test]
    fn tray_icon_is_readable() {
        let icon = Bitmap::from_png(TRAY_ICON).unwrap();
        assert_eq!(icon.size(), (128, 128));
    }
}
