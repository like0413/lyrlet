use super::{Session, Update};

// QQ 音乐持续推送 GSMTC 时间轴，直接使用实际位置，不做本地计时推演。
#[derive(Default)]
pub(super) struct QqProgress {
    last: Option<Sample>,
    previous: Option<Sample>,
}

#[derive(Clone, Copy, PartialEq)]
struct Sample {
    position: i64,
    duration: i64,
}

const SECOND: i64 = 10_000_000; // WinRT TimeSpan 的单位为 100 ns。

impl QqProgress {
    pub fn track_changed(&mut self) {
        // 时间轴先于标题归零时可以直接采用；标题先到时暂时丢弃上一首的大进度。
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
            && duration == old.duration
            && position > 3 * SECOND
            && position.abs_diff(old.position) <= 5 * SECOND as u64
        {
            return None;
        }
        self.previous = None;
        self.last = Some(sample);
        Some(position as f64 / duration as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_duplicate_pushes() {
        let mut p = QqProgress::default();
        assert_eq!(p.observe(10, 210, 110), Some(0.5));
        assert_eq!(p.observe(10, 210, 110), None);
        assert_eq!(p.observe(10, 210, 60), Some(0.25));
        assert_eq!(p.observe(10, 210, 260), Some(1.));
        assert_eq!(p.observe(0, 0, 0), Some(0.));
        assert_eq!(p.observe(0, 0, 0), None);
    }

    #[test]
    fn title_first_discards_old_position_but_accepts_new_duration() {
        let mut p = QqProgress::default();
        p.observe(0, 200 * SECOND, 120 * SECOND);
        p.track_changed();
        assert_eq!(p.observe(0, 200 * SECOND, 121 * SECOND), None);
        assert_eq!(p.observe(0, 200 * SECOND, SECOND), Some(0.005));
        p.observe(0, 200 * SECOND, 110 * SECOND);
        p.track_changed();
        assert_eq!(p.observe(0, 220 * SECOND, 110 * SECOND), Some(0.5));
    }

    #[test]
    fn timeline_first_survives_title_and_same_duration_restart() {
        let mut p = QqProgress::default();
        p.observe(0, 200 * SECOND, 120 * SECOND);
        assert_eq!(p.observe(0, 200 * SECOND, 0), Some(0.));
        p.track_changed();
        assert_eq!(p.observe(0, 200 * SECOND, 0), Some(0.));
        assert_eq!(p.observe(0, 200 * SECOND, 80 * SECOND), Some(0.4));
        assert_eq!(p.observe(0, 200 * SECOND, 0), Some(0.));
    }
}
