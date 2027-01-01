use super::{Update, VolumeInput, players::Player};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Media::Audio::*,
        System::Com::{CLSCTX_ALL, CoCreateInstance},
    },
    core::{Interface, PCSTR, Result},
};

fn play_volume_sound() -> bool {
    static DING: &[u8] = include_bytes!("../../assets/sound_ding.wav");
    // SAFETY: SND_MEMORY 读取完整 WAV，静态数据在异步播放期间一直有效。
    // 连续调节时跳过尚未播完的提示音，播放失败也不回退到系统默认音。
    unsafe {
        PlaySoundA(
            PCSTR(DING.as_ptr()),
            None,
            SND_MEMORY | SND_ASYNC | SND_NOSTOP | SND_NODEFAULT | SND_SYSTEM,
        )
        .as_bool()
    }
}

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
            VolumeInput::Set(_) | VolumeInput::ToggleMute => {
                self.pending = 0;
                0
            }
        };
        if steps == 0 && matches!(input, VolumeInput::Wheel(_)) {
            return None;
        }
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
            _ => find_session(player).ok()??,
        };
        let volume: ISimpleAudioVolume = session.cast().ok()?;
        // SAFETY: 仅在媒体线程使用已核对进程的会话，保留用户的静音设置。
        unsafe {
            let (level, changed) = match input {
                VolumeInput::ToggleMute => {
                    let muted = volume.GetMute().ok()?.as_bool();
                    volume.SetMute(!muted, std::ptr::null()).ok()?;
                    self.cached = Some((Instant::now(), session));
                    return Some(Update::Muted(!muted));
                }
                // 滑块只在百分比变化时发消息，无需再读一次音量。
                VolumeInput::Set(percent) => (f32::from(percent.min(100)) / 100., true),
                VolumeInput::Wheel(_) => {
                    let previous = volume.GetMasterVolume().ok()?;
                    let level = adjusted(previous, steps);
                    (level, level != previous)
                }
            };
            if changed {
                volume.SetMasterVolume(level, std::ptr::null()).ok()?;
                play_volume_sound();
            }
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
pub(super) fn muted(player: &Player) -> Option<bool> {
    let volume: ISimpleAudioVolume = find_session(player).ok()??.cast().ok()?;
    unsafe { volume.GetMute().ok().map(|value| value.as_bool()) }
}

fn adjusted(level: f32, steps: i32) -> f32 {
    ((level * 100.).round() + steps as f32 * 2.).clamp(0., 100.) / 100.
}

// 枚举输出端点以兼容单独指定输出设备的播放器。暂停时可使用非活动会话。
fn find_session(player: &Player) -> Result<Option<IAudioSessionControl2>> {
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
                if pid == 0 || !player.matches_process(pid) {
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
#[path = "../../tests/unit/media.volume.rs"]
mod tests;
