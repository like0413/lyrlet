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
