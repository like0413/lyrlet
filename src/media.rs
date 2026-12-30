mod artwork;
mod progress;
mod qq_lyrics;
mod volume;
mod window;
use crate::cover::{self, Cover};
use progress::Progress;
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, Sender},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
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
    Slider(u64, Arc<AtomicU8>),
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
        if let Some(player) = Player::from_source(&source.to_string(), lyrics) {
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

struct Watch {
    pending: Arc<Pending>,
    process: window::PlayerProcess,
    missing_since: Option<Instant>,
    session: Session,
    track: Option<i64>,
    playback: Option<i64>,
    timeline: Option<i64>,
    player: Player,
    volume: volume::Mixer,
    last_playback: Option<Playback>,
}

impl Watch {
    fn keep_panel(&mut self) -> bool {
        if self.process.running() {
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
            pending: Arc::default(),
            missing_since: None,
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
        let pending = watch.pending.clone();
        watch.track = Some(
            watch
                .session
                .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                    notify_once(&pending.track, &tx, Event::Track(id));
                    Ok(())
                }))?,
        );
        // 汽水音乐 4.0 只在部分状态变化时更新位置，播放中读到的是旧快照。
        if !matches!(watch.player, Player::Soda { .. }) {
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
    // 首次需要 QQ 歌词时才读取缓存目录。
    let lyrics_index = Arc::new(qq_lyrics::LyricsIndex::lazy());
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

// 空会话按事件等待，查询或订阅出错则安排一次重查，避免启动时错过播放器。
fn checked_selection<T>(result: Result<T>, retry: &mut Option<Instant>) -> Option<T> {
    *retry = result
        .is_err()
        .then(|| Instant::now() + Duration::from_secs(1));
    result.ok()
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
    let mut artwork = artwork::Worker::new(tx.clone());
    let mut first = Some(Event::Rebind);
    let mut recheck = None;
    let mut disconnected = false;
    while let Some(mut event) = first.take().or_else(|| {
        if let Some(deadline) = recheck
            && (disconnected || track.retry.is_none_or(|t| t >= deadline))
        {
            wait_for_session(&rx, deadline)
        } else {
            track.receive(&rx, id)
        }
    }) {
        if matches!(event, Event::Stop) {
            break;
        }
        if matches!(event, Event::Artwork) {
            if let Some((job, image)) = artwork.take()
                && !disconnected
            {
                track.complete(job, image, &publish);
            }
            continue;
        }
        if matches!(event, Event::Rebind | Event::Reselect) {
            let waiting = disconnected;
            let Some(selected) = checked_selection(
                supported_session(
                    &manager,
                    &lyrics_index,
                    &tx,
                    &mut standby,
                    active.as_ref().map(|w| &w.session),
                ),
                &mut recheck,
            ) else {
                continue;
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
            let Some(next) = checked_selection(
                selected
                    .map(|(session, player)| Watch::new(session, player, id + 1, tx.clone()))
                    .transpose(),
                &mut recheck,
            ) else {
                continue;
            };
            recheck = replace_watch(&mut active, next, id + 1, waiting, &publish);
            disconnected = recheck.is_some();
            if disconnected {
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
        match event {
            Event::Track(n) if n == id => watch.pending.track.store(false, Ordering::Release),
            Event::Timeline(n) if n == id => watch.pending.timeline.store(false, Ordering::Release),
            Event::Playback(n) if n == id => watch.pending.playback.store(false, Ordering::Release),
            Event::Slider(n, ref value) if n == id => {
                event = Event::Volume(n, VolumeInput::Set(value.swap(u8::MAX, Ordering::AcqRel)))
            }
            _ => {}
        }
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
            _ if disconnected => continue,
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
    pending: Option<u64>,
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
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            self.retry = None;
            self.attempts += 1;
            return Some(Event::Track(id));
        }
        match rx.recv_timeout(remaining) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => {
                self.retry = None;
                self.attempts += 1;
                Some(Event::Track(id))
            }
            Err(RecvTimeoutError::Disconnected) => None,
        }
    }

    fn refresh(
        &mut self,
        watch: &Watch,
        lyrics: bool,
        publish: &impl Fn(Update),
        artwork: &mut artwork::Worker,
    ) {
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
            } else if watch.timeline.is_some() {
                self.progress.refresh(session, publish);
            }
            if let Ok(reference) = props.Thumbnail()
                && let Some(job) = artwork.submit(&reference, self.cover_hash)
            {
                self.pending = Some(job);
                self.retry = None;
                return;
            }
        }
        if self.pending.is_none() {
            self.missing(publish);
        }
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

    fn complete(&mut self, job: u64, image: Option<artwork::Image>, publish: &impl Fn(Update)) {
        if self.pending != Some(job) {
            return;
        }
        self.pending = None;
        match image {
            None => {
                self.missing(publish);
                return;
            }
            Some(artwork::Image::New(hash, art)) => {
                self.cover_hash = Some(hash);
                publish(Update::Art(art));
            }
            Some(artwork::Image::Same) => {}
        }
        self.retry = None;
        self.attempts = 0;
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

#[cfg(test)]
#[path = "../tests/unit/media.rs"]
mod tests;
