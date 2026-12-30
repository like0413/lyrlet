use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, WAIT_TIMEOUT},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
        },
        System::Variant::VARIANT,
        UI::{
            Accessibility::{
                CUIAutomation, IUIAutomation, IUIAutomationInvokePattern, TreeScope_Descendants,
                UIA_AutomationIdPropertyId, UIA_InvokePatternId,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{Owned, PCWSTR, PWSTR, w},
};

pub(super) fn matches_qq(source: &str) -> bool {
    ["Tencent.QQMusic", "QQMusic.exe", "QQMusic"]
        .iter()
        .any(|id| source.eq_ignore_ascii_case(id))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Player {
    hwnd: HWND,
    pid: u32,
}

#[derive(Default)]
pub(super) struct Toggle {
    // 只有从托盘唤出的同一窗口才允许再次隐藏。
    restore: Option<(Player, SHOW_WINDOW_CMD)>,
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Qq,
    Cloud,
    Soda,
}

// 持有主进程的同步句柄，避免后台渲染进程残留或 PID 重用影响退出判断。
pub(super) struct PlayerProcess {
    kind: Kind,
    handle: Option<Owned<HANDLE>>,
}

impl PlayerProcess {
    pub(super) fn new(kind: Kind) -> Self {
        let mut process = Self { kind, handle: None };
        process.attach();
        process
    }

    fn attach(&mut self) -> bool {
        let Some(player) = main_window(self.kind) else {
            return false;
        };
        // SAFETY: 只申请等待权限，不阻塞 UI。无法取得句柄时用已验证的主窗口判断。
        self.handle = unsafe {
            OpenProcess(PROCESS_SYNCHRONIZE, false, player.pid)
                .ok()
                .map(|h| Owned::new(h))
        };
        true
    }

    pub(super) fn running(&mut self) -> bool {
        if let Some(handle) = &self.handle {
            return unsafe { WaitForSingleObject(**handle, 0) } == WAIT_TIMEOUT;
        }
        self.attach()
    }
}

impl Toggle {
    pub fn toggle(&mut self, kind: Kind) {
        let Some(player) = main_window(kind) else {
            self.restore = None;
            return;
        };
        let hwnd = player.hwnd;
        // SAFETY: 每次点击都重新验证进程和窗口，不发送关闭或播放命令。
        unsafe {
            let visible = IsWindowVisible(hwnd).as_bool();
            let minimized = IsIconic(hwnd).as_bool();
            let foreground = GetForegroundWindow();
            let in_front = foreground == hwnd || GetAncestor(foreground, GA_ROOTOWNER) == hwnd;
            let restore = self
                .restore
                .filter(|(saved, _)| *saved == player)
                .map(|(_, cmd)| cmd);
            let (command, next) = action(visible, minimized, in_front, restore);
            // 汽水收进托盘时暂停渲染。让客户端处理托盘点击，避免再次启动应用。
            if !visible && matches!(kind, Kind::Soda) && invoke_soda_tray().unwrap_or(false) {
                self.restore = next.map(|cmd| (player, cmd));
                return;
            }
            if !ShowWindowAsync(hwnd, command).as_bool() {
                return;
            }
            self.restore = next.map(|cmd| (player, cmd));
            if command == SW_RESTORE || command == SW_SHOW {
                // 跨进程显示是异步的，窗口仍隐藏时置前可能失败。
                // 仅在右键唤起时短暂等待，期间不阻塞面板的绘制线程。
                for _ in 0..8 {
                    let mut pid = 0;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    if pid != player.pid {
                        self.restore = None;
                        return;
                    }
                    if IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() {
                        let _ = SetForegroundWindow(hwnd);
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        }
    }
}

fn soda_icon(name: &str) -> bool {
    matches!(name.trim(), "汽水音乐" | "SodaMusic")
}

fn invoke_soda_tray() -> windows::core::Result<bool> {
    // SAFETY: 媒体线程已初始化 WinRT MTA。仅查找通知图标，排除同名的任务栏应用按钮。
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let condition = automation.CreatePropertyCondition(
            UIA_AutomationIdPropertyId,
            &VARIANT::from("NotifyItemIcon"),
        )?;
        for class in [
            w!("Shell_TrayWnd"),
            w!("TopLevelWindowForOverflowXamlIsland"),
            w!("NotifyIconOverflowWindow"),
        ] {
            let Ok(root) =
                FindWindowW(class, None).and_then(|hwnd| automation.ElementFromHandle(hwnd))
            else {
                continue;
            };
            let Ok(icons) = root.FindAll(TreeScope_Descendants, &condition) else {
                continue;
            };
            for i in 0..icons.Length()? {
                let Ok(icon) = icons.GetElement(i) else {
                    continue;
                };
                if icon
                    .CurrentName()
                    .is_ok_and(|name| soda_icon(&name.to_string()))
                {
                    let invoke: IUIAutomationInvokePattern =
                        icon.GetCurrentPatternAs(UIA_InvokePatternId)?;
                    invoke.Invoke()?;
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn action(
    visible: bool,
    minimized: bool,
    in_front: bool,
    restore: Option<SHOW_WINDOW_CMD>,
) -> (SHOW_WINDOW_CMD, Option<SHOW_WINDOW_CMD>) {
    // QQ 音乐收进托盘时也可能带有最小化标记，恢复目标优先取决于可见性。
    if !visible {
        (if minimized { SW_RESTORE } else { SW_SHOW }, Some(SW_HIDE))
    } else if minimized {
        (SW_RESTORE, Some(SW_MINIMIZE))
    } else if let Some(saved) = restore {
        (saved, None)
    } else if in_front {
        (SW_MINIMIZE, None)
    } else {
        (SW_SHOW, Some(SW_MINIMIZE))
    }
}

fn main_window(kind: Kind) -> Option<Player> {
    let (class, matches): (PCWSTR, fn(u32) -> bool) = match kind {
        Kind::Soda => (w!("Chrome_WidgetWin_1"), is_soda_process),
        Kind::Cloud => (w!("OrpheusBrowserHost"), is_cloud_process),
        Kind::Qq => (w!("TXGuiFoundation"), is_qq_process),
    };
    let mut after = None;
    let mut best = None;
    let mut largest = 0;
    // SAFETY: 只查询目标播放器使用的顶层窗口。辅助窗口也使用同一窗口类，
    // 先排除工具窗、从属窗和无标题窗，再按还原尺寸挑选主窗口。
    unsafe {
        while let Ok(hwnd) = FindWindowExW(None, after, class, None) {
            after = Some(hwnd);
            if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0
                || GetWindow(hwnd, GW_OWNER).is_ok()
                || GetWindowTextLengthW(hwnd) == 0
            {
                continue;
            }
            let mut placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if GetWindowPlacement(hwnd, &mut placement).is_err() {
                continue;
            }
            let r = placement.rcNormalPosition;
            let area = i64::from(r.right - r.left) * i64::from(r.bottom - r.top);
            if area <= largest {
                continue;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if matches(pid) {
                largest = area;
                best = Some(Player { hwnd, pid });
            }
        }
    }
    best
}

pub(super) fn is_qq_process(pid: u32) -> bool {
    process_is(pid, "QQMusic.exe")
}

pub(super) fn is_cloud_process(pid: u32) -> bool {
    process_is(pid, "cloudmusic.exe")
}

pub(super) fn is_soda_process(pid: u32) -> bool {
    process_is(pid, "SodaMusic.exe")
}

fn process_is(pid: u32, exe: &str) -> bool {
    // SAFETY: 仅申请查询映像路径所需权限，调用结束即关闭句柄。
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let read = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        read.is_ok()
            && String::from_utf16_lossy(&path[..len as usize])
                .rsplit('\\')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(exe))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "需要网易云音乐主窗口"]
    fn desktop_cloud_window() {
        assert!(main_window(Kind::Cloud).is_some());
    }

    #[test]
    #[ignore = "需要汽水音乐主窗口"]
    fn desktop_soda_window() {
        let player = main_window(Kind::Soda).expect("汽水音乐主窗口");
        assert!(is_soda_process(player.pid));
        let mut process = PlayerProcess::new(Kind::Soda);
        assert!(process.handle.is_some());
        assert!(process.running());
    }

    #[test]
    fn process_handle_detects_exit() {
        use std::{
            os::windows::{io::IntoRawHandle, process::CommandExt},
            process::{Command, Stdio},
        };
        use windows::Win32::System::Threading::{CREATE_NO_WINDOW, GetCurrentProcessId};
        let mut process = PlayerProcess {
            kind: Kind::Soda,
            handle: Some(unsafe {
                Owned::new(OpenProcess(PROCESS_SYNCHRONIZE, false, GetCurrentProcessId()).unwrap())
            }),
        };
        assert!(process.running());
        let mut child = Command::new(std::env::current_exe().unwrap())
            .arg("--list")
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        assert!(child.wait().unwrap().success());
        process.handle = Some(unsafe { Owned::new(HANDLE(child.into_raw_handle())) });
        assert!(!process.running());
    }

    #[test]
    fn matches_only_soda_notification_names() {
        assert!(soda_icon(" 汽水音乐"));
        assert!(soda_icon("汽水音乐"));
        assert!(!soda_icon("汽水音乐助手"));
        assert!(!soda_icon("汽水音乐 - 浏览器"));
    }

    #[test]
    #[ignore = "需要已收进托盘的汽水音乐，短暂唤起并还原窗口"]
    fn soda_tray_roundtrip() {
        use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED).unwrap();
        }
        let player = main_window(Kind::Soda).unwrap();
        unsafe {
            assert!(!IsWindowVisible(player.hwnd).as_bool());
        }
        let mut toggle = Toggle::default();
        for _ in 0..2 {
            let start = std::time::Instant::now();
            for visible in [true, false] {
                toggle.toggle(Kind::Soda);
                assert_eq!(toggle.restore.is_some(), visible);
                while unsafe { IsWindowVisible(player.hwnd).as_bool() } != visible {
                    assert!(start.elapsed().as_secs() < 2);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                assert!(main_window(Kind::Soda) == Some(player));
                if visible {
                    println!("托盘唤起耗时 {:?}", start.elapsed());
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
        unsafe {
            RoUninitialize();
        }
    }

    #[test]
    fn qq_music_sources_only() {
        assert!(matches_qq("Tencent.QQMusic"));
        assert!(matches_qq("QQMusic.exe"));
        assert!(matches_qq("tencent.qqmusic"));
        for other in [
            "MSEdge",
            "chrome.exe",
            "cloudmusic.exe",
            "QQMusicHelper.exe",
            "Other.QQMusic",
            "",
        ] {
            assert!(!matches_qq(other));
        }
    }

    #[test]
    fn returns_to_tray_or_minimized_even_if_foreground_request_was_denied() {
        for (visible, minimized, open, close) in [
            (false, true, SW_RESTORE, SW_HIDE),
            (false, false, SW_SHOW, SW_HIDE),
            (true, true, SW_RESTORE, SW_MINIMIZE),
            (true, false, SW_SHOW, SW_MINIMIZE),
        ] {
            let (cmd, restore) = action(visible, minimized, false, None);
            assert_eq!(cmd, open);
            for foreground in [true, false] {
                assert_eq!(action(true, false, foreground, restore), (close, None));
            }
        }
    }

    #[test]
    fn manual_minimize_overrides_previous_tray_origin() {
        assert_eq!(
            action(true, true, false, Some(SW_HIDE)),
            (SW_RESTORE, Some(SW_MINIMIZE))
        );
        assert_eq!(action(true, false, true, None), (SW_MINIMIZE, None));
    }
}
