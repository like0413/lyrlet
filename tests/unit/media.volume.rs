use super::*;
#[test]
fn fractional_wheel_and_limits() {
    let mut wheel = Mixer::default();
    assert_eq!(wheel.steps(40), 0);
    assert_eq!(wheel.steps(80), 1);
    assert_eq!(wheel.steps(-240), -2);
    assert_eq!(adjusted(0.46, 1), 0.48);
    assert_eq!(adjusted(0.01, -1), 0.);
    assert_eq!(adjusted(0.99, 2), 1.);
}
#[test]
#[ignore = "需要 Windows 音频服务，只读检查会话"]
fn desktop_volume() -> Result<()> {
    use windows::Win32::System::WinRT::*;
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let result = (|| {
        let players = crate::media::players::Players::new();
        for name in ["汽水音乐", "cloudmusic.exe", "QQMusic"] {
            let player = players.resolve(name).unwrap();
            let start = Instant::now();
            if let Some(session) = find_session(player)? {
                let volume: ISimpleAudioVolume = session.cast()?;
                unsafe {
                    assert!(player.matches_process(session.GetProcessId()?));
                    println!(
                        "{name} volume={}, active={}, elapsed={:?}",
                        volume.GetMasterVolume()?,
                        session.GetState()? == AudioSessionStateActive,
                        start.elapsed()
                    );
                }
            } else {
                println!("No {name} audio session");
            }
        }
        Ok(())
    })();
    unsafe {
        RoUninitialize();
    }
    result
}

#[test]
#[ignore = "需要 Windows 音频输出设备，会播放一次调音提示音"]
fn desktop_volume_sound() {
    assert!(play_volume_sound());
    // 等待异步播放完成再退出测试进程。
    std::thread::sleep(Duration::from_millis(500));
}
