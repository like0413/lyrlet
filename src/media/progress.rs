use super::{Playback, Update, session::Watch};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

struct Anchor {
    sample: Sample,
    updated: i64,
    at: Instant,
    position: i64,
    playback: Playback,
}

impl Anchor {
    fn advance(&self, now: Instant) -> i64 {
        let elapsed = if self.playback.playing {
            now.saturating_duration_since(self.at).as_secs_f64()
        } else {
            0.
        };
        self.position
            .saturating_add(
                (elapsed * SECOND as f64 * self.playback.rate_milli as f64 / 1000.) as i64,
            )
            .min(self.sample.duration)
    }
}

fn estimated(sample: Sample, updated: i64, wall: i64, playback: Playback) -> i64 {
    let age = wall.saturating_sub(updated);
    if !playback.playing || updated <= 0 || age < 0 {
        return sample.position;
    }
    let delta = (age as f64 * playback.rate_milli as f64 / 1000.) as i64;
    let position = sample.position.saturating_add(delta);
    if position > sample.duration.saturating_add(SECOND) {
        sample.position
    } else {
        position.min(sample.duration)
    }
}

// 优先使用播放器推送的 GSMTC 时间轴。
#[derive(Default)]
pub(super) struct Progress {
    anchor: Option<Anchor>,
    last: Option<Sample>,
    previous: Option<Sample>,
    changed_at: Option<std::time::Instant>,
    candidate: Option<i64>,
}

#[derive(Clone, Copy, PartialEq)]
struct Sample {
    position: i64,
    duration: i64,
}

const SECOND: i64 = 10_000_000; // WinRT TimeSpan 的单位为 100 ns。

impl Progress {
    pub fn track_changed(&mut self) {
        // 时间轴先于标题归零时可以直接采用；标题先到时暂时丢弃上一首的大进度。
        self.anchor = None;
        self.changed_at = Some(std::time::Instant::now());
        self.candidate = None;
        if let Some(last) = self.last.take() {
            self.previous = Some(last).filter(|s| s.position > 3 * SECOND);
        }
    }

    pub fn duration_ms(&self) -> Option<u64> {
        self.last
            .filter(|sample| sample.duration > 0)
            .map(|sample| (sample.duration / 10_000) as u64)
    }

    pub fn refresh(&mut self, watch: &Watch, publish: &impl Fn(Update)) {
        let Ok(t) = watch.session.GetTimelineProperties() else {
            return;
        };
        let (Ok(start), Ok(end), Ok(position)) = (t.StartTime(), t.EndTime(), t.Position()) else {
            return;
        };
        let playback = watch.estimated_playback();
        let now = Instant::now();
        let changed = self
            .observe(start.Duration, end.Duration, position.Duration)
            .is_some();
        if let (Some(state), Some(sample)) = (playback, self.last) {
            let updated = t.LastUpdatedTime().map_or(0, |v| v.UniversalTime);
            let position = match &self.anchor {
                Some(old) if old.sample == sample && old.updated == updated => old.advance(now),
                _ => {
                    // WinRT 使用从 1601 年起算的 100 ns 计数。仅新快照需要墙钟。
                    let wall = 116444736000000000
                        + SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_nanos() as i64
                            / 100;
                    estimated(sample, updated, wall, state)
                }
            };
            self.anchor = Some(Anchor {
                sample,
                updated,
                at: now,
                position,
                playback: state,
            });
            publish(Update::Progress(crate::media::Timeline {
                position_ms: position as f64 / 10_000.,
                duration_ms: (sample.duration / 10_000) as u64,
                sampled_at: now,
            }));
        } else if changed {
            self.anchor = None;
            let sample = self.last.unwrap_or(Sample {
                position: 0,
                duration: 0,
            });
            publish(Update::Progress(crate::media::Timeline {
                position_ms: sample.position as f64 / 10_000.,
                duration_ms: (sample.duration / 10_000) as u64,
                sampled_at: std::time::Instant::now(),
            }));
        }
    }

    fn observe(&mut self, start: i64, end: i64, position: i64) -> Option<f64> {
        let duration = end.saturating_sub(start);
        if duration <= 0 {
            return self.last.take().map(|_| 0.);
        }
        let position = position.saturating_sub(start).clamp(0, duration);
        let sample = Sample { position, duration };
        if self.last == Some(sample) {
            return None;
        }
        if let Some(old) = self.previous
            && self
                .changed_at
                .is_some_and(|start| start.elapsed() < std::time::Duration::from_millis(800))
            && duration == old.duration
            && position > 3 * SECOND
            && position.abs_diff(old.position) <= 5 * SECOND as u64
        {
            // 同时长续播连续向前推进时提前接受，不让旧值过滤无限持续。
            if self
                .candidate
                .replace(position)
                .is_none_or(|prev| position <= prev)
            {
                return None;
            }
        }
        self.previous = None;
        self.last = Some(sample);
        Some(position as f64 / duration as f64)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/media.progress.rs"]
mod tests;
