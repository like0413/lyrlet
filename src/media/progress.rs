use super::{Session, Update};

// 优先使用播放器推送的 GSMTC 时间轴。
#[derive(Default)]
pub(super) struct Progress {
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

    pub fn refresh(&mut self, session: &Session, publish: &impl Fn(Update)) {
        let Ok(t) = session.GetTimelineProperties() else {
            return;
        };
        let (Ok(start), Ok(end), Ok(position)) = (t.StartTime(), t.EndTime(), t.Position()) else {
            return;
        };
        if self
            .observe(start.Duration, end.Duration, position.Duration)
            .is_some()
        {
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
