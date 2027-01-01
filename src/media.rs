//! 面板与媒体线程之间的消息协议及事件循环。
mod artwork;
mod mailbox;
mod players;
mod progress;
mod session;
mod track;
mod volume;
mod window;

use crate::cover::Cover;
pub(crate) use mailbox::{Slider, Updates};
use session::Sessions;
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, Sender},
    time::{Duration, Instant},
};
use track::TrackReader;
use windows::{
    Foundation::TypedEventHandler,
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::Result,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Previous,
    Toggle,
    Next,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct Playback {
    pub extrapolate: bool,
    pub playing: bool,
    pub rate_milli: u32,
    pub enabled: [bool; 3],
    toggle: bool,
}

impl Playback {
    pub fn poll_interval(self) -> Option<Duration> {
        self.extrapolate.then_some(Duration::from_secs(3))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Timeline {
    pub position_ms: f64,
    pub duration_ms: u64,
    pub sampled_at: Instant,
}

impl Timeline {
    pub fn fraction(self) -> f64 {
        if self.duration_ms == 0 {
            0.
        } else {
            (self.position_ms / self.duration_ms as f64).clamp(0., 1.)
        }
    }
}

pub enum Update {
    Session(Option<u64>),
    Track(String, String),
    Art(Cover),
    NoArt,
    Playback(Playback),
    Progress(Timeline),
    Lyrics(Option<crate::lyrics::Sheet>),
    Muted(bool),
    Volume { percent: u8, muted: bool },
}

pub enum VolumeInput {
    ToggleMute,
    Wheel(i16),
    Set(u8),
}

pub enum Event {
    Artwork,
    Rebind,
    Reselect,
    Lyrics(bool),
    Track(u64),
    Playback(u64),
    Timeline(u64),
    Command(u64, Action),
    ToggleWindow(u64),
    Volume(u64, VolumeInput),
    Slider(u64, Slider),
    Stop,
}

impl Event {
    // 切换播放器后，旧订阅的回调和未消费的控制指令都应失效。
    fn session_id(&self) -> Option<u64> {
        match self {
            Self::Track(n)
            | Self::Timeline(n)
            | Self::Playback(n)
            | Self::Command(n, _)
            | Self::Volume(n, _)
            | Self::Slider(n, _)
            | Self::ToggleWindow(n) => Some(*n),
            Self::Artwork | Self::Rebind | Self::Reselect | Self::Lyrics(_) | Self::Stop => None,
        }
    }
}

pub fn run(
    lyrics: bool,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    publish: impl Fn(Update),
) -> Result<()> {
    // SAFETY: 专用线程首次初始化 WinRT，所有会话和事件在反初始化前释放。
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let result = listen(lyrics, tx, rx, publish);
    unsafe {
        RoUninitialize();
    }
    result
}

// 登录时媒体服务可能尚未就绪。等待期间仍响应退出和歌词设置。
fn connect_media<T>(
    rx: &Receiver<Event>,
    lyrics: &mut bool,
    delay: Duration,
    mut connect: impl FnMut() -> Result<T>,
) -> Result<Option<T>> {
    for attempt in 0.. {
        match connect() {
            Ok(connection) => return Ok(Some(connection)),
            Err(error) if attempt >= 30 => return Err(error),
            Err(_) => {}
        }
        let deadline = Instant::now() + delay;
        loop {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => return Ok(None),
                Ok(Event::Lyrics(enabled)) => *lyrics = enabled,
                Err(RecvTimeoutError::Timeout) => break,
                Ok(_) => {}
            }
        }
    }
    unreachable!()
}

fn wait_for_session(rx: &Receiver<Event>, deadline: Instant) -> Option<Event> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Some(Event::Rebind);
    }
    match rx.recv_timeout(remaining) {
        Ok(event) => Some(event),
        Err(RecvTimeoutError::Timeout) => Some(Event::Rebind),
        Err(RecvTimeoutError::Disconnected) => None,
    }
}

fn listen(
    mut lyrics: bool,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    publish: impl Fn(Update),
) -> Result<()> {
    let Some((manager, token)) = connect_media(&rx, &mut lyrics, Duration::from_secs(2), || {
        let manager = Manager::RequestAsync()?.join()?;
        let notify = tx.clone();
        let token = manager.SessionsChanged(&TypedEventHandler::new(move |_, _| {
            let _ = notify.send(Event::Rebind);
            Ok(())
        }))?;
        Ok((manager, token))
    })?
    else {
        return Ok(());
    };
    let notify = tx.clone();
    let current_token = manager
        .CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
            let _ = notify.send(Event::Reselect);
            Ok(())
        }))
        .ok();
    let mut sessions = Sessions::new();
    let mut track = TrackReader::default();
    let mut artwork = artwork::Worker::new(tx.clone());
    let mut first = Some(Event::Rebind);
    while let Some(mut event) = first.take().or_else(|| {
        if let Some(deadline) = sessions.recheck
            && (sessions.disconnected || track.deadline().is_none_or(|t| t >= deadline))
        {
            wait_for_session(&rx, deadline)
        } else {
            track.receive(&rx, sessions.id)
        }
    }) {
        if matches!(event, Event::Stop) {
            break;
        }
        if matches!(event, Event::Artwork) {
            if let Some((job, image)) = artwork.take()
                && !sessions.disconnected
            {
                track.complete(job, image, &publish);
            }
            continue;
        }
        if matches!(event, Event::Rebind | Event::Reselect) {
            if !sessions.refresh(&manager, &tx, matches!(event, Event::Reselect), &publish) {
                continue;
            }
            event = Event::Rebind;
            track = TrackReader::default();
        }
        if let Event::Lyrics(enabled) = event {
            lyrics = enabled;
            track.reset_lyrics();
            if enabled && let Some(watch) = &sessions.active {
                track.load_lyrics(watch, &publish);
            } else {
                if let Some(provider) = sessions.active.as_ref().and_then(|watch| watch.lyrics()) {
                    provider.clear();
                }
                publish(Update::Lyrics(None));
            }
            continue;
        }
        let has_standby = sessions.has_standby();
        let Some(watch) = &mut sessions.active else {
            continue;
        };
        if event.session_id().is_some_and(|n| n != sessions.id) {
            continue;
        }
        watch.acknowledge(&event);
        if let Event::Slider(n, value) = event {
            event = Event::Volume(n, VolumeInput::Set(value.take()));
        }
        match event {
            Event::ToggleWindow(_) => watch.toggle_window(),
            Event::Volume(_, input) => {
                if let Some(update) = watch.adjust_volume(input) {
                    publish(update);
                }
            }
            // 断开时仍可唤起主窗口和调音量，不向失效会话发送命令。
            _ if sessions.disconnected => continue,
            Event::Command(_, action) => watch.command(action, &publish),
            Event::Timeline(_) => track.refresh_timeline(watch, lyrics, &publish),
            Event::Playback(_) => {
                if watch.refresh_playback(&publish) && has_standby {
                    let _ = tx.send(Event::Reselect);
                }
                track.refresh_timeline(watch, lyrics, &publish);
            }
            Event::Rebind | Event::Track(_) => {
                if matches!(event, Event::Rebind) {
                    watch.refresh_playback(&publish);
                }
                track.refresh(watch, lyrics, &publish, &mut artwork);
            }
            _ => {}
        }
    }
    if let Some(t) = current_token {
        let _ = manager.RemoveCurrentSessionChanged(t);
    }
    manager.RemoveSessionsChanged(token)
}

#[cfg(test)]
#[path = "../tests/unit/media.rs"]
mod tests;
