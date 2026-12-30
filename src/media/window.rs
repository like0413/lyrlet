use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND},
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::{
            Shell::{SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, PWSTR, w},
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
            // 汽水收进托盘时会暂停渲染。单独显示 HWND 只能看到旧画面，
            // 通过已注册的应用入口让正在运行的客户端自行恢复。
            if !visible && matches!(kind, Kind::Soda) {
                let mut launch = SHELLEXECUTEINFOW {
                    cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                    fMask: SEE_MASK_FLAG_NO_UI,
                    lpVerb: w!("open"),
                    lpFile: w!("shell:AppsFolder\\com.soda.music"),
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                self.restore = None;
                if ShellExecuteExW(&mut launch).is_ok() {
                    self.restore = next.map(|cmd| (player, cmd));
                }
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
