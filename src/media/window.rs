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
                UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId, UIA_ClassNamePropertyId,
                UIA_ControlTypePropertyId, UIA_InvokePatternId,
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

    pub(super) fn has_handle(&self) -> bool {
        self.handle.is_some()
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
            if !visible && matches!(kind, Kind::Soda) {
                match invoke_soda_tray() {
                    Ok(false) => crate::diagnostic(
                        "soda",
                        format_args!("未找到汽水音乐托盘图标，尝试恢复现有窗口"),
                    ),
                    Err(error) => crate::diagnostic(
                        "soda",
                        format_args!("托盘调用失败 {error}，尝试恢复现有窗口"),
                    ),
                    Ok(true) => {
                        self.restore = next.map(|cmd| (player, cmd));
                        return;
                    }
                }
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
        let by_id = automation.CreatePropertyCondition(
            UIA_AutomationIdPropertyId,
            &VARIANT::from("NotifyItemIcon"),
        )?;
        let by_class = automation.CreatePropertyCondition(
            UIA_ClassNamePropertyId,
            &VARIANT::from("SystemTray.NormalButton"),
        )?;
        let modern = automation.CreateOrCondition(&by_id, &by_class)?;
        let button = automation.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_ButtonControlTypeId.0),
        )?;
        let bar = FindWindowW(w!("Shell_TrayWnd"), None).ok();
        let notification =
            bar.and_then(|hwnd| FindWindowExW(Some(hwnd), None, w!("TrayNotifyWnd"), None).ok());
        // 旧版图标没有 AutomationId。只在通知区和溢出窗口中按按钮名称匹配。
        for (hwnd, condition) in [
            (bar, &modern),
            (
                FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), None).ok(),
                &modern,
            ),
            (notification, &button),
            (
                FindWindowW(w!("NotifyIconOverflowWindow"), None).ok(),
                &button,
            ),
        ] {
            let Some(hwnd) = hwnd else { continue };
            let Ok(root) = automation.ElementFromHandle(hwnd) else {
                continue;
            };
            let Ok(icons) = root.FindAll(TreeScope_Descendants, condition) else {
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
                    let Ok(invoke) =
                        icon.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    else {
                        continue;
                    };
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
#[path = "../../tests/unit/media.window.rs"]
mod tests;
