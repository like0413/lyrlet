use super::players::Player;
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        UI::WindowsAndMessaging::*,
    },
    core::Owned,
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct WindowId {
    hwnd: HWND,
    pid: u32,
}

#[derive(Default)]
pub(super) struct Toggle {
    // 只有从托盘唤出的同一窗口才允许再次隐藏。
    restore: Option<(WindowId, SHOW_WINDOW_CMD)>,
}

// 持有主进程的同步句柄，避免后台渲染进程残留或 PID 重用影响退出判断。
pub(super) struct PlayerProcess {
    handle: Option<Owned<HANDLE>>,
}

impl PlayerProcess {
    pub(super) fn new(profile: &Player) -> Self {
        let mut process = Self { handle: None };
        process.attach(profile);
        process
    }

    fn attach(&mut self, profile: &Player) -> bool {
        let Some(player) = main_window(profile) else {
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

    pub(super) fn running(&mut self, profile: &Player) -> bool {
        if let Some(handle) = &self.handle {
            return unsafe { WaitForSingleObject(**handle, 0) } == WAIT_TIMEOUT;
        }
        self.attach(profile)
    }
}

impl Toggle {
    pub fn toggle(&mut self, profile: &Player) {
        let Some(player) = main_window(profile) else {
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
            if !visible && profile.restore_from_tray.is_some_and(|restore| restore()) {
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

fn main_window(profile: &Player) -> Option<WindowId> {
    let mut after = None;
    let mut best = None;
    let mut largest = 0;
    // SAFETY: 只查询目标播放器使用的顶层窗口。辅助窗口也使用同一窗口类，
    // 先排除工具窗、从属窗和无标题窗，再按还原尺寸挑选主窗口。
    unsafe {
        while let Ok(hwnd) = FindWindowExW(None, after, profile.window_class, None) {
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
            if profile.matches_process(pid) {
                largest = area;
                best = Some(WindowId { hwnd, pid });
            }
        }
    }
    best
}

#[cfg(test)]
#[path = "../../tests/unit/media.window.rs"]
mod tests;
