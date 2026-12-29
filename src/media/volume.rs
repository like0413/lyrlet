use super::{Player, Update, VolumeInput, window};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Media::Audio::*,
        System::Com::{CLSCTX_ALL, CoCreateInstance},
    },
    core::{Interface, Result},
};

#[derive(Default)]
pub(super) struct Mixer {
    pending: i32,
    cached: Option<(Instant, IAudioSessionControl2)>,
}

impl Mixer {
    fn steps(&mut self, delta: i16) -> i32 {
        // 精密滚轮可能将一格拆成多条消息。
        self.pending += i32::from(delta);
        let steps = self.pending / 120;
        self.pending %= 120;
        steps
    }

    pub(super) fn adjust(
        &mut self,
        input: VolumeInput,
        player: &Player,
        paused: bool,
    ) -> Option<Update> {
        let steps = match input {
            VolumeInput::Wheel(delta) => self.steps(delta),
            VolumeInput::Set(_) => {
                self.pending = 0;
                0
            }
        };
        if steps == 0 && matches!(input, VolumeInput::Wheel(_)) {
            return None;
        }
        let matches: fn(u32) -> bool = match player {
            Player::QqMusic { .. } => window::is_qq_process,
            Player::CloudMusic { .. } => window::is_cloud_process,
        };
        // 连续操作复用同一会话，暂停时允许复用非活动会话。播放状态变化会重置缓存。
        let session = match self.cached.take() {
            Some((last, session))
                if last.elapsed() < Duration::from_millis(1200)
                    && unsafe { session.GetState() }.is_ok_and(|s| {
                        s == AudioSessionStateActive || (paused && s == AudioSessionStateInactive)
                    }) =>
            {
                session
            }
            _ => find_session(matches).ok()??,
        };
        let volume: ISimpleAudioVolume = session.cast().ok()?;
        // SAFETY: 仅在媒体线程使用已核对进程的会话，保留用户的静音设置。
        unsafe {
            let level = match input {
                VolumeInput::Set(percent) => f32::from(percent.min(100)) / 100.,
                VolumeInput::Wheel(_) => adjusted(volume.GetMasterVolume().ok()?, steps),
            };
            volume.SetMasterVolume(level, std::ptr::null()).ok()?;
            self.cached = Some((Instant::now(), session));
            if matches!(input, VolumeInput::Set(_)) {
                return None;
            }
            Some(Update::Volume {
                // SetMasterVolume 已写入该值，无需再次查询主音量。
                percent: (level * 100.).round() as u8,
                muted: volume.GetMute().ok()?.as_bool(),
            })
        }
    }
}
fn adjusted(level: f32, steps: i32) -> f32 {
    ((level * 100.).round() + steps as f32 * 2.).clamp(0., 100.) / 100.
}

// 枚举输出端点以兼容单独指定输出设备的播放器。暂停时可使用非活动会话。
fn find_session(matches: fn(u32) -> bool) -> Result<Option<IAudioSessionControl2>> {
    // SAFETY: 媒体线程已初始化 WinRT MTA，COM 接口在同一线程释放。
    unsafe {
        let manager: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = manager.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut fallback = None;
        for i in 0..devices.GetCount()? {
            let Ok(sessions) = devices
                .Item(i)
                .and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
                .and_then(|m| m.GetSessionEnumerator())
            else {
                continue;
            };
            for j in 0..sessions.GetCount().unwrap_or(0) {
                let Ok(s) = sessions
                    .GetSession(j)
                    .and_then(|s| s.cast::<IAudioSessionControl2>())
                else {
                    continue;
                };
                let Ok(pid) = s.GetProcessId() else { continue };
                if pid == 0 || !matches(pid) {
                    continue;
                }
                match s.GetState() {
                    Ok(state) if state == AudioSessionStateActive => return Ok(Some(s)),
                    Ok(state) if state == AudioSessionStateInactive => fallback = Some(s),
                    _ => {}
                }
            }
        }
        Ok(fallback)
    }
}

#[cfg(test)]
mod tests {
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
            if let Some(s) = find_session(window::is_cloud_process)? {
                let v: ISimpleAudioVolume = s.cast()?;
                unsafe {
                    assert!(window::is_cloud_process(s.GetProcessId()?));
                    println!(
                        "Cloud Music volume={}, active={}",
                        v.GetMasterVolume()?,
                        s.GetState()? == AudioSessionStateActive
                    );
                }
            }
            let start = std::time::Instant::now();
            if let Some(session) = find_session(window::is_qq_process)? {
                let volume: ISimpleAudioVolume = session.cast()?;
                unsafe {
                    assert!(window::is_qq_process(session.GetProcessId()?));
                    println!(
                        "QQ Music volume={}, active={}, elapsed={:?}",
                        volume.GetMasterVolume()?,
                        session.GetState()? == AudioSessionStateActive,
                        start.elapsed()
                    );
                }
            } else {
                println!("No QQ Music audio session");
            }
            Ok(())
        })();
        unsafe {
            RoUninitialize();
        }
        result
    }
}
