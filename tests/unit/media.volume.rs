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
        let players = [
            ("汽水音乐", window::is_soda_process as fn(u32) -> bool),
            ("网易云音乐", window::is_cloud_process),
            ("QQ 音乐", window::is_qq_process),
        ];
        for (name, matches) in players {
            let start = Instant::now();
            if let Some(session) = find_session(matches)? {
                let volume: ISimpleAudioVolume = session.cast()?;
                unsafe {
                    assert!(matches(session.GetProcessId()?));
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
