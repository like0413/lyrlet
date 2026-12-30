mod progress;
mod qq_lyrics;
mod volume;
mod window;
use crate::cover::{self, Cover};
use progress::Progress;
use std::{
    sync::Arc,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender},
    time::{Duration, Instant},
};
use windows::{
    Foundation::TypedEventHandler,
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    },
    Storage::Streams::{Buffer, DataReader, IRandomAccessStreamReference, InputStreamOptions},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::Result,
};

const LYRICS_CACHE_ATTEMPTS: u8 = 20;
const LYRICS_CACHE_RETRY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Previous,
    Toggle,
    Next,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct Playback {
    pub playing: bool,
    pub rate_milli: u32,
    pub enabled: [bool; 3],
    toggle: bool,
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

    #[cfg(test)]
    pub fn test(fraction: f64) -> Self {
        Self {
            position_ms: fraction * 100000.,
            duration_ms: 100000,
            sampled_at: Instant::now(),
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
    Volume { percent: u8, muted: bool },
}

pub enum VolumeInput {
    Wheel(i16),
    Set(u8),
}

pub enum Event {
    Rebind,
    Reselect,
    Lyrics(bool),
    Track(u64),
    Playback(u64),
    Timeline(u64),
    Command(u64, Action),
    ToggleWindow(u64),
    Volume(u64, VolumeInput),
    Stop,
}

// 在订阅、读取曲目和发送控制命令之前统一选择支持的播放器。
enum Player {
    Soda {
        toggle: window::Toggle,
    },
    Cloud {
        toggle: window::Toggle,
    },
    Qq {
        toggle: window::Toggle,
        lyrics: Arc<qq_lyrics::LyricsIndex>,
    },
}

impl Player {
    fn kind(&self) -> window::Kind {
        match self {
            Self::Qq { .. } => window::Kind::Qq,
            Self::Cloud { .. } => window::Kind::Cloud,
            Self::Soda { .. } => window::Kind::Soda,
        }
    }
    fn from_source(source: &str, lyrics: &Arc<qq_lyrics::LyricsIndex>) -> Option<Self> {
        if source == "汽水音乐" || source.eq_ignore_ascii_case("SodaMusic.exe") {
            return Some(Self::Soda {
                toggle: window::Toggle::default(),
            });
        }
        if source.eq_ignore_ascii_case("cloudmusic.exe") {
            return Some(Self::Cloud {
                toggle: window::Toggle::default(),
            });
        }
        if window::matches_qq(source) {
            return Some(Self::Qq {
                toggle: window::Toggle::default(),
                lyrics: Arc::clone(lyrics),
            });
        }
        None
    }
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

#[test]
fn switching_players_respects_playback_and_pause() {
    assert!(priority(true, false, false) > priority(false, true, true));
    assert!(priority(true, true, false) > priority(true, false, true));
    assert!(priority(false, false, true) > priority(false, true, false));
    assert!(priority(false, true, false) > priority(false, false, false));
}

fn supported_session(
    manager: &Manager,
    lyrics: &Arc<qq_lyrics::LyricsIndex>,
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
    let mut candidates = Vec::new();
    for i in 0..sessions.Size()? {
        let Ok(session) = sessions.GetAt(i) else {
            continue;
        };
        let Ok(source) = session.SourceAppUserModelId() else {
            continue;
        };
        if let Some(player) = Player::from_source(&source.to_string(), lyrics) {
            let rank = priority(
                playback(&session).is_ok_and(|p| p.playing),
                current.as_ref() == Some(&source),
                previous.as_ref() == Some(&source),
            );
            candidates.push((rank, session, player));
        }
    }
    candidates.sort_by_key(|item| std::cmp::Reverse(item.0));
    let mut candidates = candidates.into_iter();
    let selected = candidates.next().map(|(_, s, p)| (s, p));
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

struct Watch {
    process: window::PlayerProcess,
    session: Session,
    track: Option<i64>,
    playback: Option<i64>,
    timeline: Option<i64>,
    player: Player,
    volume: volume::Mixer,
    last_playback: Option<Playback>,
}

impl Watch {
    fn refresh_playback(&mut self, publish: &impl Fn(Update)) {
        let Ok(state) = playback(&self.session) else {
            return;
        };
        if self.last_playback != Some(state) {
            if self
                .last_playback
                .is_some_and(|last| last.playing != state.playing)
            {
                self.volume = volume::Mixer::default();
            }
            self.last_playback = Some(state);
            publish(Update::Playback(state));
        }
    }

    fn new(session: Session, player: Player, id: u64, sender: Sender<Event>) -> Result<Self> {
        let mut watch = Self {
            process: window::PlayerProcess::new(player.kind()),
            session,
            track: None,
            playback: None,
            timeline: None,
            player,
            volume: volume::Mixer::default(),
            last_playback: None,
        };
        let tx = sender.clone();
        watch.track = Some(
            watch
                .session
                .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                    let _ = tx.send(Event::Track(id));
                    Ok(())
                }))?,
        );
        // 汽水音乐 4.0 只在部分状态变化时更新位置，播放中读到的是旧快照。
        if !matches!(watch.player, Player::Soda { .. }) {
            let tx = sender.clone();
            // 时间轴是可选能力，注册失败不影响原有的歌曲信息和控制。
            watch.timeline = watch
                .session
                .TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
                    let _ = tx.send(Event::Timeline(id));
                    Ok(())
                }))
                .ok();
        }
        watch.playback = Some(watch.session.PlaybackInfoChanged(&TypedEventHandler::new(
            move |_, _| {
                let _ = sender.send(Event::Playback(id));
                Ok(())
            },
        ))?);
        Ok(watch)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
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

pub fn run(
    lyrics: bool,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    publish: impl Fn(Update),
) -> Result<()> {
    // QQ 歌词目录只在程序启动时扫描一次，切歌时复用这份索引。
    let lyrics_index = Arc::new(qq_lyrics::LyricsIndex::scan());
    // SAFETY: 专用线程首次初始化 WinRT，所有会话和事件在反初始化前释放。
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let result = listen(lyrics, tx, rx, publish, lyrics_index);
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

#[test]
fn startup_retries_media_and_respects_stop() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut lyrics = true;
    tx.send(Event::Lyrics(false)).unwrap();
    let mut attempts = 0;
    let result = connect_media(&rx, &mut lyrics, Duration::ZERO, || {
        attempts += 1;
        if attempts < 3 {
            Err(windows::core::Error::empty())
        } else {
            Ok(attempts)
        }
    });
    assert_eq!(result.unwrap(), Some(3));
    assert!(!lyrics);
    tx.send(Event::Stop).unwrap();
    assert!(
        connect_media::<()>(&rx, &mut lyrics, Duration::ZERO, || {
            Err(windows::core::Error::empty())
        })
        .unwrap()
        .is_none()
    );
}

// 只有播放会话中断时才定期检查主进程，并补查可能漏掉的会话恢复通知。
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

#[test]
fn disconnected_session_keeps_checking_until_stop() {
    let (tx, rx) = std::sync::mpsc::channel();
    for _ in 0..10 {
        assert!(matches!(
            wait_for_session(&rx, Instant::now()),
            Some(Event::Rebind)
        ));
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    tx.send(Event::Reselect).unwrap();
    assert!(matches!(
        wait_for_session(&rx, deadline),
        Some(Event::Reselect)
    ));
    tx.send(Event::Stop).unwrap();
    assert!(matches!(wait_for_session(&rx, deadline), Some(Event::Stop)));
    drop(tx);
    assert!(wait_for_session(&rx, deadline).is_none());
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
        && watch.process.running()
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
    None
}

fn listen(
    mut lyrics: bool,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    publish: impl Fn(Update),
    lyrics_index: Arc<qq_lyrics::LyricsIndex>,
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
    let mut standby = Vec::new();
    let mut active: Option<Watch> = None;
    let mut id = 0;
    let mut track = TrackReader::default();
    let mut first = Some(Event::Rebind);
    let mut recheck = None;
    while let Some(mut event) = first.take().or_else(|| {
        if let Some(deadline) = recheck {
            wait_for_session(&rx, deadline)
        } else {
            track.receive(&rx, id)
        }
    }) {
        if matches!(event, Event::Stop) {
            break;
        }
        if matches!(event, Event::Rebind | Event::Reselect) {
            let waiting = recheck.is_some();
            let selected = match supported_session(
                &manager,
                &lyrics_index,
                &tx,
                &mut standby,
                active.as_ref().map(|w| &w.session),
            ) {
                Ok(selected) => selected,
                Err(_) if active.is_some() => None,
                Err(_) => continue,
            };
            // 其他应用加入或退出时，保留当前播放器的订阅、滚动位置和窗口还原状态。
            if !waiting
                && id != 0
                && active.as_ref().map(|watch| &watch.session)
                    == selected.as_ref().map(|(session, _)| session)
            {
                continue;
            }
            // GetSessions 可能返回同一播放器的新包装对象。仅状态变化时按来源保留订阅。
            if !waiting
                && matches!(event, Event::Reselect)
                && let (Some(w), Some((s, _))) = (&active, &selected)
                && let (Ok(a), Ok(b)) = (w.session.SourceAppUserModelId(), s.SourceAppUserModelId())
                && a == b
            {
                continue;
            }
            let next = selected
                .and_then(|(session, player)| Watch::new(session, player, id + 1, tx.clone()).ok());
            recheck = replace_watch(&mut active, next, id + 1, waiting, &publish);
            if recheck.is_some() {
                continue;
            }
            event = Event::Rebind;
            id += 1;
            track = TrackReader::default();
        }
        if let Event::Lyrics(enabled) = event {
            lyrics = enabled;
            track.reset_lyrics();
            if enabled && let Some(watch) = &active {
                track.load_lyrics(watch, &publish);
            } else {
                publish(Update::Lyrics(None));
            }
            continue;
        }
        let Some(watch) = &mut active else { continue };
        let session = &watch.session;
        match event {
            Event::ToggleWindow(n) if n == id => match &mut watch.player {
                Player::Qq { toggle, .. } => toggle.toggle(window::Kind::Qq),
                Player::Soda { toggle } => toggle.toggle(window::Kind::Soda),
                Player::Cloud { toggle } => toggle.toggle(window::Kind::Cloud),
            },
            Event::Volume(n, input) if n == id => {
                if let Some(update) = watch.volume.adjust(
                    input,
                    &watch.player,
                    watch.last_playback.is_some_and(|s| !s.playing),
                ) {
                    publish(update);
                }
            }
            // 断开时仍可唤起主窗口和调音量，不向失效会话发送命令。
            _ if recheck.is_some() => continue,
            Event::Command(n, action) if n == id => {
                let _ = control(session, action);
                watch.refresh_playback(&publish);
            }
            Event::Timeline(n) if n == id => {
                track.progress.refresh(session, &publish);
                track.retry_lyrics(watch, lyrics, &publish);
            }
            Event::Playback(n) if n == id => {
                let old = watch.last_playback;
                watch.refresh_playback(&publish);
                if old != watch.last_playback && !standby.is_empty() {
                    let _ = tx.send(Event::Reselect);
                }
                if watch.timeline.is_some() {
                    track.progress.refresh(&watch.session, &publish);
                    track.retry_lyrics(watch, lyrics, &publish);
                }
            }
            Event::Track(n) if n != id => continue,
            Event::Rebind | Event::Track(_) => {
                if matches!(event, Event::Rebind) {
                    watch.refresh_playback(&publish);
                }
                track.refresh(watch, lyrics, &publish);
            }
            _ => {}
        }
    }
    if let Some(t) = current_token {
        let _ = manager.RemoveCurrentSessionChanged(t);
    }
    manager.RemoveSessionsChanged(token)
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

#[derive(PartialEq)]
struct TrackKey {
    title: String,
    artist: String,
    album: String,
}

#[derive(Default)]
struct TrackReader {
    progress: Progress,
    key: Option<TrackKey>,
    cover_hash: Option<u64>,
    retry: Option<Instant>,
    attempts: usize,
    lyrics_duration: Option<u64>,
    lyrics_retry: Option<Instant>,
    lyrics_attempts: u8,
}

impl TrackReader {
    // 只有缺图时才带超时等待，补读期间仍能立即处理控制命令和切歌通知。
    fn receive(&mut self, rx: &Receiver<Event>, id: u64) -> Option<Event> {
        let Some(deadline) = self.retry else {
            return rx.recv().ok();
        };
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => {
                self.retry = None;
                self.attempts += 1;
                Some(Event::Track(id))
            }
            Err(RecvTimeoutError::Disconnected) => None,
        }
    }

    fn refresh(&mut self, watch: &Watch, lyrics: bool, publish: &impl Fn(Update)) {
        let session = &watch.session;
        if let Ok(props) = session
            .TryGetMediaPropertiesAsync()
            .and_then(|op| op.join())
        {
            let key = TrackKey {
                title: props.Title().unwrap_or_default().to_string(),
                artist: props.Artist().unwrap_or_default().to_string(),
                album: props.AlbumTitle().unwrap_or_default().to_string(),
            };
            if self.key.as_ref() != Some(&key) {
                if self.key.is_some() {
                    self.progress.track_changed();
                }
                publish(Update::Track(key.title.clone(), key.artist.clone()));
                let cover_hash = self.cover_hash;
                let progress = std::mem::take(&mut self.progress);
                // 曲目切换会清除上一首的歌词和时间轴。
                *self = Self {
                    key: Some(key),
                    // 同专辑切歌或先推送旧图时，沿用已经显示的封面。
                    cover_hash,
                    progress,
                    ..Self::default()
                };
                // 先更新时间轴，再加载歌词，让匹配可以使用当前歌曲的时长，并让歌词视图
                // 在第一次渲染前就有可用的时钟样本。
                if watch.timeline.is_some() {
                    self.progress.refresh(session, publish);
                }
                if lyrics {
                    self.load_lyrics(watch, publish);
                }
            }
            if watch.timeline.is_some() {
                self.progress.refresh(session, publish);
            }
            if let Ok(bytes) = props.Thumbnail().and_then(read_bytes)
                && self.accept_cover(&bytes, publish)
            {
                self.retry = None;
                self.attempts = 0;
                return;
            }
        }
        self.missing(publish);
    }

    fn reset_lyrics(&mut self) {
        self.lyrics_duration = None;
        self.lyrics_retry = None;
        self.lyrics_attempts = 0;
    }

    fn load_lyrics(&mut self, watch: &Watch, publish: &impl Fn(Update)) -> bool {
        let Player::Qq { lyrics, .. } = &watch.player else {
            return false;
        };
        let Some(key) = &self.key else {
            return false;
        };
        let duration = self.progress.duration_ms();
        let sheet = lyrics
            .load(&key.title, &key.artist, &key.album, duration)
            .filter(|s| {
                duration.is_none_or(|ms| crate::lyrics::duration_matches(ms, s.duration_ms))
            })
            .and_then(crate::lyrics::Sheet::validated);
        match sheet {
            Some(sheet) => {
                self.lyrics_duration = Some(sheet.duration_ms);
                publish(Update::Lyrics(Some(sheet)));
                self.lyrics_retry = None;
                self.lyrics_attempts = 0;
                true
            }
            None => {
                self.lyrics_attempts = self.lyrics_attempts.saturating_add(1);
                self.lyrics_retry = (self.lyrics_attempts < LYRICS_CACHE_ATTEMPTS)
                    .then(|| Instant::now() + LYRICS_CACHE_RETRY);
                false
            }
        }
    }

    // 标题可能早于新时间轴到达。只在有效时长与已加载的歌词冲突时重新选择。
    fn lyrics_due(&mut self, duration: Option<u64>, now: Instant) -> bool {
        if let Some(loaded) = self.lyrics_duration {
            if duration.is_none_or(|ms| crate::lyrics::duration_matches(ms, loaded)) {
                return false;
            }
            self.reset_lyrics();
        }
        self.lyrics_attempts < LYRICS_CACHE_ATTEMPTS
            && self.lyrics_retry.is_none_or(|deadline| now >= deadline)
    }

    fn retry_lyrics(&mut self, watch: &Watch, enabled: bool, publish: &impl Fn(Update)) -> bool {
        if !enabled
            || !matches!(watch.player, Player::Qq { .. })
            || self.key.is_none()
            || !self.lyrics_due(self.progress.duration_ms(), Instant::now())
        {
            return false;
        }
        self.load_lyrics(watch, publish)
    }

    // 同一曲目可能重复推送元数据。只记录已成功解码的封面，不保留原始大图。
    fn accept_cover(&mut self, bytes: &[u8], publish: &impl Fn(Update)) -> bool {
        use std::hash::{DefaultHasher, Hasher};
        let mut hash = DefaultHasher::new();
        hash.write(bytes);
        let id = hash.finish();
        if self.cover_hash == Some(id) {
            return true;
        }
        let Some(art) = cover::decode(bytes) else {
            return false;
        };
        self.cover_hash = Some(id);
        publish(Update::Art(art));
        true
    }

    fn missing(&mut self, publish: &impl Fn(Update)) {
        if self.retry.is_some() {
            return;
        }
        if let Some(&ms) = [300, 700, 1500].get(self.attempts) {
            self.retry = Some(Instant::now() + Duration::from_millis(ms));
        } else {
            self.cover_hash = None;
            publish(Update::NoArt);
        }
    }
}

fn read_bytes(reference: IRandomAccessStreamReference) -> Result<Vec<u8>> {
    let stream = reference.OpenReadAsync()?.join()?;
    let result = (|| {
        let size = stream.Size()?;
        if !(1..=cover::MAX_BYTES).contains(&size) {
            return Ok(Vec::new());
        }
        let mut bytes = vec![0; size as usize];
        // 分块读取，避免为较大的封面再分配一整份等长的 WinRT 缓冲区。
        let capacity = (size as u32).min(128 * 1024);
        let buffer = Buffer::Create(capacity)?;
        let mut offset = 0;
        while offset < bytes.len() {
            let remaining = (bytes.len() - offset).min(capacity as usize);
            let data = stream
                .ReadAsync(&buffer, remaining as u32, InputStreamOptions::None)?
                .join()?;
            let count = data.Length()? as usize;
            if count == 0 || count > remaining {
                return Ok(Vec::new());
            }
            let reader = DataReader::FromBuffer(&data)?;
            let read = reader.ReadBytes(&mut bytes[offset..offset + count]);
            reader.Close()?;
            read?;
            offset += count;
        }
        Ok(bytes)
    })();
    stream.Close()?;
    result
}

#[test]
fn reads_thumbnail_across_multiple_chunks() -> Result<()> {
    use windows::{
        Storage::Streams::{DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference},
        core::Interface,
    };
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let result = (|| {
        let bytes: Vec<u8> = (0..300_003).map(|i| (i % 251) as u8).collect();
        let stream = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream)?;
        writer.WriteBytes(&bytes)?;
        writer.StoreAsync()?.join()?;
        writer.DetachStream()?;
        stream.Seek(0)?;
        let reference = RandomAccessStreamReference::CreateFromStream(&stream)?;
        assert_eq!(read_bytes(reference.cast()?)?, bytes);
        Ok(())
    })();
    unsafe {
        RoUninitialize();
    }
    result
}

#[test]
fn late_timeline_reopens_lyrics_only_for_a_conflicting_duration() {
    let mut track = TrackReader {
        lyrics_duration: Some(180_000),
        ..Default::default()
    };
    let now = Instant::now();
    assert!(!track.lyrics_due(None, now));
    assert!(!track.lyrics_due(Some(182_000), now));
    assert!(track.lyrics_due(Some(220_000), now));
    assert_eq!(track.lyrics_duration, None);
    track.lyrics_retry = Some(now + LYRICS_CACHE_RETRY);
    assert!(!track.lyrics_due(Some(220_000), now));
    assert!(track.lyrics_due(Some(220_000), now + LYRICS_CACHE_RETRY));
    track.lyrics_attempts = LYRICS_CACHE_ATTEMPTS;
    assert!(!track.lyrics_due(Some(220_000), now + LYRICS_CACHE_RETRY));
    track.reset_lyrics();
    track.lyrics_duration = Some(220_000);
    assert!(!track.lyrics_due(Some(220_000), now));
}

#[test]
fn repeated_cover_is_skipped_until_cleared() {
    let mut track = TrackReader::default();
    let art = include_bytes!("../assets/tray.png");
    let count = std::cell::Cell::new(0);
    let publish = |update| {
        if matches!(update, Update::Art(_)) {
            count.set(count.get() + 1)
        }
    };
    assert!(track.accept_cover(art, &publish));
    assert!(!track.accept_cover(&[], &publish));
    assert!(track.accept_cover(art, &publish));
    assert_eq!(count.get(), 1);
    track.attempts = 3;
    track.missing(&publish);
    assert!(track.accept_cover(art, &publish));
    assert_eq!(count.get(), 2);
}

#[test]
fn missing_cover_retries_are_bounded_and_interruptible() {
    use std::cell::Cell;
    let (tx, rx) = std::sync::mpsc::channel();
    let mut track = TrackReader::default();
    let expired = Cell::new(false);
    let publish = |update| expired.set(matches!(update, Update::NoArt));
    track.missing(&publish);
    tx.send(Event::Command(1, Action::Next)).unwrap();
    assert!(matches!(
        track.receive(&rx, 1),
        Some(Event::Command(1, Action::Next))
    ));
    for _ in 0..3 {
        assert!(!expired.get() && track.retry.is_some());
        track.retry = Some(Instant::now());
        assert!(matches!(track.receive(&rx, 1), Some(Event::Track(1))));
        track.missing(&publish);
    }
    assert!(expired.get() && track.retry.is_none());
}

#[test]
fn only_supported_players_are_eligible() {
    let index = Arc::new(qq_lyrics::LyricsIndex::default());
    assert!(matches!(
        Player::from_source("CloudMusic.exe", &index),
        Some(Player::Cloud { .. })
    ));
    for source in ["汽水音乐", "SodaMusic.exe", "sodamusic.EXE"] {
        assert!(matches!(
            Player::from_source(source, &index),
            Some(Player::Soda { .. })
        ));
    }
    for sources in [
        ["MSEdge", "Tencent.QQMusic"],
        ["Tencent.QQMusic", "Spotify.exe"],
    ] {
        assert!(matches!(
            sources
                .into_iter()
                .find_map(|source| Player::from_source(source, &index)),
            Some(Player::Qq { .. })
        ));
    }
    assert!(
        [
            "MSEdge",
            "fake.cloudmusic.exe",
            "QQMusicHelper.exe",
            "汽水音乐助手",
            "fake.SodaMusic.exe"
        ]
        .into_iter()
        .find_map(|source| Player::from_source(source, &index))
        .is_none()
    );
}

#[test]
#[ignore = "需要正在运行的受支持播放器，只模拟媒体会话中断，不改变实际播放状态"]
fn desktop_session_recovery() -> Result<()> {
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let result = (|| {
        let manager = Manager::RequestAsync()?.join()?;
        let index = Arc::new(qq_lyrics::LyricsIndex::default());
        let (tx, _rx) = std::sync::mpsc::channel();
        let connect = |id| {
            let (session, player) =
                supported_session(&manager, &index, &tx, &mut Vec::new(), None)?
                    .expect("需要播放器");
            Watch::new(session, player, id, tx.clone())
        };
        let mut active = Some(connect(1)?);
        let (updates, queue) = std::sync::mpsc::channel();
        let publish = |update| updates.send(update).unwrap();
        for attempt in 0..4 {
            assert!(replace_watch(&mut active, None, 2, attempt != 0, &publish).is_some());
        }
        assert!(replace_watch(&mut active, Some(connect(2)?), 2, true, &publish).is_none());
        assert!(
            matches!(queue.try_recv(),Ok(Update::Playback(p)) if !p.playing && !p.enabled.contains(&true))
        );
        assert!(matches!(queue.try_recv(), Ok(Update::Session(Some(2)))));
        assert!(queue.try_recv().is_err());
        Ok(())
    })();
    unsafe {
        RoUninitialize();
    }
    result
}

#[test]
#[ignore = "需要 Windows 桌面，只读检查多播放器并存时的选择"]
fn desktop_sources() -> Result<()> {
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let result = (|| {
        let manager = Manager::RequestAsync()?.join()?;
        let sessions = manager.GetSessions()?;
        let index = Arc::new(qq_lyrics::LyricsIndex::default());
        let (tx, _rx) = std::sync::mpsc::channel();
        let selected = supported_session(&manager, &index, &tx, &mut Vec::new(), None)?;
        if let Some((s, _)) = &selected {
            println!("selected {:?}", s.SourceAppUserModelId()?);
        }
        for i in 0..sessions.Size()? {
            let s = sessions.GetAt(i)?;
            if Player::from_source(&s.SourceAppUserModelId()?.to_string(), &index).is_some() {
                let chosen = &selected.as_ref().unwrap().0;
                assert!(!playback(&s)?.playing || playback(chosen)?.playing);
            }
            let source = s.SourceAppUserModelId()?;
            if source == "cloudmusic.exe" || source == "汽水音乐" {
                let p = s.TryGetMediaPropertiesAsync()?.join()?;
                println!(
                    "{source} timeline {:?}, controls {:?}, art {}",
                    s.GetTimelineProperties()?.EndTime()?.Duration,
                    playback(&s)?.enabled,
                    cover::decode(&read_bytes(p.Thumbnail()?)?).is_some()
                );
            }
        }
        Ok(())
    })();
    unsafe {
        RoUninitialize();
    }
    result
}

#[cfg(test)]
impl Playback {
    pub fn playing_for_test() -> Self {
        Self {
            playing: true,
            rate_milli: 1000,
            enabled: [true; 3],
            toggle: true,
        }
    }
}
