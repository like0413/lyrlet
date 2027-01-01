//! Windows 媒体会话的选择、订阅和控制。Watch 释放时取消该会话的全部订阅。
use super::{
    Action, Event, Manager, Playback, Session, Update, VolumeInput,
    players::{LyricsProvider, Player, Players},
    volume, window,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    time::{Duration, Instant},
};
use windows::{
    Foundation::TypedEventHandler,
    Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    core::Result,
};

/// 会话编号只在真正替换订阅时递增。暂时断开时保留原播放器和面板。
pub(super) struct Sessions {
    players: Players,
    standby: Vec<Standby>,
    pub active: Option<Watch>,
    pub id: u64,
    pub recheck: Option<Instant>,
    pub disconnected: bool,
}

impl Sessions {
    pub fn new() -> Self {
        Self {
            players: Players::new(),
            standby: Vec::new(),
            active: None,
            id: 0,
            recheck: None,
            disconnected: false,
        }
    }
    pub fn has_standby(&self) -> bool {
        !self.standby.is_empty()
    }

    /// 返回 true 时，调用方才需要重置单曲状态。
    pub fn refresh(
        &mut self,
        manager: &Manager,
        tx: &Sender<Event>,
        reselect: bool,
        publish: &impl Fn(Update),
    ) -> bool {
        let waiting = self.disconnected;
        let Some(selected) = checked_selection(
            supported_session(
                manager,
                &self.players,
                tx,
                &mut self.standby,
                self.active.as_ref().map(|w| &w.session),
            ),
            &mut self.recheck,
        ) else {
            return false;
        };
        // 其他应用加入或退出时，保留当前播放器的订阅、滚动位置和窗口还原状态。
        if !waiting
            && self.id != 0
            && self.active.as_ref().map(|watch| &watch.session)
                == selected.as_ref().map(|(session, _)| session)
        {
            return false;
        }
        // GetSessions 可能返回同一播放器的新包装对象。仅状态变化时按来源保留订阅。
        if !waiting
            && reselect
            && let (Some(w), Some((s, _))) = (&self.active, &selected)
            && let (Ok(a), Ok(b)) = (w.session.SourceAppUserModelId(), s.SourceAppUserModelId())
            && a == b
        {
            return false;
        }
        let Some(next) = checked_selection(
            selected
                .map(|(session, player)| Watch::new(session, player, self.id + 1, tx.clone()))
                .transpose(),
            &mut self.recheck,
        ) else {
            return false;
        };
        self.recheck = replace_watch(&mut self.active, next, self.id + 1, waiting, publish);
        self.disconnected = self.recheck.is_some();
        if self.disconnected {
            return false;
        }

        self.id += 1;

        true
    }
}

// 空会话按事件等待，查询或订阅出错则安排一次重查，避免启动时错过播放器。
fn checked_selection<T>(result: Result<T>, retry: &mut Option<Instant>) -> Option<T> {
    *retry = result
        .is_err()
        .then(|| Instant::now() + Duration::from_secs(1));
    result.ok()
}

// 监视未选中的播放器，以便它从暂停恢复时也能接管面板。
struct Standby(Session, i64);
impl Drop for Standby {
    fn drop(&mut self) {
        let _ = self.0.RemovePlaybackInfoChanged(self.1);
    }
}

// 播放中优先跟随系统当前会话。全部暂停时保留原播放器，便于再次点击播放。
fn priority(playing: bool, current: bool, previous: bool) -> (bool, bool, bool) {
    if playing {
        (true, current, previous)
    } else {
        (false, previous, current)
    }
}

fn supported_session(
    manager: &Manager,
    players: &Players,
    tx: &Sender<Event>,
    standby: &mut Vec<Standby>,
    active: Option<&Session>,
) -> Result<Option<(Session, Player)>> {
    let sessions = manager.GetSessions()?;
    let current = manager
        .GetCurrentSession()
        .and_then(|s| s.SourceAppUserModelId())
        .ok();
    let previous = active.and_then(|s| s.SourceAppUserModelId().ok());
    let mut failure = None;
    let mut candidates = Vec::new();
    for i in 0..sessions.Size()? {
        let (session, source) = match sessions
            .GetAt(i)
            .and_then(|s| Ok((s.clone(), s.SourceAppUserModelId()?)))
        {
            Ok(pair) => pair,
            Err(error) => {
                failure = Some(error);
                continue;
            }
        };
        if let Some(player) = players.resolve(&source.to_string()) {
            let rank = priority(
                playback(&session).is_ok_and(|p| p.playing),
                current.as_ref() == Some(&source),
                previous.as_ref() == Some(&source),
            );
            candidates.push((rank, session, player));
        }
    }
    if candidates.is_empty()
        && let Some(error) = failure
    {
        return Err(error);
    }
    candidates.sort_by_key(|item| std::cmp::Reverse(item.0));
    let mut candidates = candidates.into_iter();
    let selected = candidates.next().map(|(_, s, p)| (s, p.clone()));
    *standby = candidates
        .filter_map(|(_, s, _)| {
            let tx = tx.clone();
            let token = s
                .PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                    let _ = tx.send(Event::Reselect);
                    Ok(())
                }))
                .ok()?;
            Some(Standby(s, token))
        })
        .collect();
    Ok(selected)
}

#[derive(Default)]
struct Pending {
    track: AtomicBool,
    timeline: AtomicBool,
    playback: AtomicBool,
}

fn notify_once(flag: &AtomicBool, tx: &Sender<Event>, event: Event) {
    if !flag.swap(true, Ordering::AcqRel) {
        let _ = tx.send(event);
    }
}

pub(super) struct Watch {
    pending: Arc<Pending>,
    process: window::PlayerProcess,
    missing_since: Option<Instant>,
    pub(super) session: Session,
    track: Option<i64>,
    playback: Option<i64>,
    timeline: Option<i64>,
    player: Player,
    toggle: window::Toggle,
    volume: volume::Mixer,
    last_playback: Option<Playback>,
}

impl Watch {
    pub(super) fn estimated_playback(&self) -> Option<Playback> {
        self.last_playback.filter(|_| self.player.extrapolate)
    }
    pub(super) fn has_timeline(&self) -> bool {
        self.timeline.is_some()
    }
    pub(super) fn lyrics(&self) -> Option<&dyn LyricsProvider> {
        self.player.lyrics.as_deref()
    }
    pub(super) fn toggle_window(&mut self) {
        self.toggle.toggle(&self.player)
    }
    pub(super) fn adjust_volume(&mut self, input: VolumeInput) -> Option<Update> {
        self.volume.adjust(
            input,
            &self.player,
            self.last_playback.is_some_and(|s| !s.playing),
        )
    }
    pub(super) fn command(&mut self, action: Action, publish: &impl Fn(Update)) {
        let _ = control(&self.session, action);
        self.refresh_playback(publish);
    }
    pub(super) fn acknowledge(&self, event: &Event) {
        let flag = match event {
            Event::Track(_) => &self.pending.track,
            Event::Timeline(_) => &self.pending.timeline,
            Event::Playback(_) => &self.pending.playback,
            _ => return,
        };
        flag.store(false, Ordering::Release);
    }

    fn keep_panel(&mut self) -> bool {
        if self.process.running(&self.player) {
            self.missing_since = None;
            return true;
        }
        // 主窗口可能正在重建。只有无法取得进程句柄时才给三秒确认时间。
        !self.process.has_handle()
            && self
                .missing_since
                .get_or_insert_with(Instant::now)
                .elapsed()
                < Duration::from_secs(3)
    }

    pub(super) fn refresh_playback(&mut self, publish: &impl Fn(Update)) -> bool {
        let Ok(mut state) = playback(&self.session) else {
            return false;
        };
        state.extrapolate = self.player.extrapolate;
        if self.last_playback != Some(state) {
            if self
                .last_playback
                .is_some_and(|last| last.playing != state.playing)
            {
                self.volume = volume::Mixer::default();
            }
            self.last_playback = Some(state);
            publish(Update::Playback(state));
            return true;
        }
        false
    }

    fn new(session: Session, player: Player, id: u64, sender: Sender<Event>) -> Result<Self> {
        let mut watch = Self {
            pending: Arc::default(),
            missing_since: None,
            process: window::PlayerProcess::new(&player),
            toggle: window::Toggle::default(),
            session,
            track: None,
            playback: None,
            timeline: None,
            player,
            volume: volume::Mixer::default(),
            last_playback: None,
        };
        let tx = sender.clone();
        let pending = watch.pending.clone();
        watch.track = Some(
            watch
                .session
                .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                    notify_once(&pending.track, &tx, Event::Track(id));
                    Ok(())
                }))?,
        );
        if watch.player.timeline {
            let tx = sender.clone();
            // 时间轴是可选能力，注册失败不影响原有的歌曲信息和控制。
            let pending = watch.pending.clone();
            watch.timeline = watch
                .session
                .TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
                    notify_once(&pending.timeline, &tx, Event::Timeline(id));
                    Ok(())
                }))
                .ok();
        }
        let pending = watch.pending.clone();
        watch.playback = Some(watch.session.PlaybackInfoChanged(&TypedEventHandler::new(
            move |_, _| {
                notify_once(&pending.playback, &sender, Event::Playback(id));
                Ok(())
            },
        ))?);
        Ok(watch)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(provider) = self.lyrics() {
            provider.clear();
        }
        if let Some(token) = self.timeline {
            let _ = self.session.RemoveTimelinePropertiesChanged(token);
        }
        if let Some(token) = self.track {
            let _ = self.session.RemoveMediaPropertiesChanged(token);
        }
        if let Some(token) = self.playback {
            let _ = self.session.RemovePlaybackInfoChanged(token);
        }
    }
}

// 新会话准备好后再切换。旧会话暂时消失时，只更新播放状态，不发空会话通知。
fn replace_watch(
    active: &mut Option<Watch>,
    next: Option<Watch>,
    id: u64,
    waiting: bool,
    publish: &impl Fn(Update),
) -> Option<Instant> {
    if next.is_none()
        && let Some(watch) = active
        && watch.keep_panel()
    {
        if !waiting {
            let paused = Playback {
                rate_milli: 1000,
                ..Default::default()
            };
            watch.last_playback = Some(paused);
            publish(Update::Playback(paused));
        }
        return Some(Instant::now() + Duration::from_secs(1));
    }
    *active = next;
    publish(Update::Session(active.as_ref().map(|_| id)));
    if let Some(watch) = active
        && volume::muted(&watch.player) == Some(true)
    {
        publish(Update::Muted(true));
    }
    None
}

fn playback(s: &Session) -> Result<Playback> {
    let info = s.GetPlaybackInfo()?;
    let playing = info.PlaybackStatus()? == Status::Playing;
    let c = info.Controls()?;
    let toggle = c.IsPlayPauseToggleEnabled()?;
    let can_play = toggle
        || if playing {
            c.IsPauseEnabled()?
        } else {
            c.IsPlayEnabled()?
        };
    Ok(Playback {
        extrapolate: false,
        playing,
        rate_milli: info
            .PlaybackRate()
            .and_then(|r| r.Value())
            .ok()
            .filter(|v| (0.1..=8.).contains(v))
            .map_or(1000, |v| (v * 1000.).round() as u32),
        toggle,
        enabled: [c.IsPreviousEnabled()?, can_play, c.IsNextEnabled()?],
    })
}

fn control(s: &Session, action: Action) -> Result<bool> {
    let state = playback(s)?;
    if !state.enabled[action as usize] {
        return Ok(false);
    }
    match action {
        Action::Previous => s.TrySkipPreviousAsync()?,
        Action::Next => s.TrySkipNextAsync()?,
        Action::Toggle if state.toggle => s.TryTogglePlayPauseAsync()?,
        Action::Toggle if state.playing => s.TryPauseAsync()?,
        Action::Toggle => s.TryPlayAsync()?,
    }
    .join()
}

#[cfg(test)]
#[path = "../../tests/unit/media.session.rs"]
mod tests;
