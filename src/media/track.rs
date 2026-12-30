//! 单曲状态。处理媒体属性、歌词重试、时间轴及封面任务的有效期。
use super::{Event, Update, artwork, progress::Progress, session::Watch};
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

const LYRICS_CACHE_ATTEMPTS: u8 = 20;
const LYRICS_CACHE_RETRY: Duration = Duration::from_secs(1);

#[derive(PartialEq)]
struct TrackKey {
    title: String,
    artist: String,
    album: String,
}

#[derive(Default)]
pub(super) struct TrackReader {
    progress: Progress,
    key: Option<TrackKey>,
    cover_hash: Option<u64>,
    pending: Option<u64>,
    pub(super) retry: Option<Instant>,
    attempts: usize,
    lyrics_duration: Option<u64>,
    lyrics_retry: Option<Instant>,
    lyrics_attempts: u8,
}

impl TrackReader {
    pub(super) fn refresh_timeline(
        &mut self,
        watch: &Watch,
        lyrics: bool,
        publish: &impl Fn(Update),
    ) {
        if watch.has_timeline() {
            self.progress.refresh(&watch.session, publish);
            self.retry_lyrics(watch, lyrics, publish);
        }
    }

    // 只有缺图时才带超时等待，补读期间仍能立即处理控制命令和切歌通知。
    pub(super) fn receive(&mut self, rx: &Receiver<Event>, id: u64) -> Option<Event> {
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

    pub(super) fn refresh(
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
                if watch.has_timeline() {
                    self.progress.refresh(session, publish);
                }
                if lyrics {
                    self.load_lyrics(watch, publish);
                }
            } else if watch.has_timeline() {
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

    pub(super) fn reset_lyrics(&mut self) {
        self.lyrics_duration = None;
        self.lyrics_retry = None;
        self.lyrics_attempts = 0;
    }

    pub(super) fn load_lyrics(&mut self, watch: &Watch, publish: &impl Fn(Update)) -> bool {
        let Some(lyrics) = watch.lyrics() else {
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
            || watch.lyrics().is_none()
            || self.key.is_none()
            || !self.lyrics_due(self.progress.duration_ms(), Instant::now())
        {
            return false;
        }
        self.load_lyrics(watch, publish)
    }

    pub(super) fn complete(
        &mut self,
        job: u64,
        image: Option<artwork::Image>,
        publish: &impl Fn(Update),
    ) {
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

#[cfg(test)]
#[path = "../../tests/unit/media.track.rs"]
mod tests;
