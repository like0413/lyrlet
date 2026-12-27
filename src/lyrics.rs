//! 播放器无关的歌词与时钟。所有时间均从曲目开头起算，单位为毫秒。
use crate::media::Timeline;
use std::time::Instant;

pub struct Sheet {
    pub duration_ms: u64,
    pub lines: Vec<Line>,
}

pub struct Line {
    pub start: u64,
    pub end: u64,
    pub text: String,
    pub translation: Option<String>,
    pub words: Vec<Word>,
}

pub struct Word {
    pub start: u64,
    pub end: u64,
    // 片段在原文中的 UTF-8 结束位置，避免再存一份字符串。
    pub end_byte: usize,
}

impl Sheet {
    // 在进入渲染层前一次性验证索引、时间和长度。异常逐字数据降级为整行。
    pub fn validated(mut self) -> Option<Self> {
        if self.duration_ms == 0 {
            return None;
        }
        self.lines.retain_mut(|line| {
            if line.start >= line.end
                || line.start >= self.duration_ms
                || line.text.len() > 4096
                || line.text.trim().is_empty()
            {
                return false;
            }
            if line
                .translation
                .as_ref()
                .is_some_and(|s| s.len() > 4096 || s.trim().is_empty())
            {
                line.translation = None;
            }
            // 上限同时约束逐段前缀排版的开销。
            if line.words.len() > 512 {
                line.words = Vec::new();
            }
            let mut byte = 0;
            let mut previous_start = line.start;
            let mut last = line.start;
            for word in &line.words {
                if word.end_byte <= byte
                    || !line.text.is_char_boundary(word.end_byte)
                    || word.start < previous_start
                    || word.start >= word.end
                    || word.end < last
                    || word.end > line.end
                {
                    line.words.clear();
                    break;
                }
                byte = word.end_byte;
                previous_start = word.start;
                last = word.end;
            }
            true
        });
        self.lines.sort_by_key(|line| line.start);
        (!self.lines.is_empty()).then_some(self)
    }

    // 快句最多提前半个行距。避免连续短句在第一句开唱前就被预滚跳过。
    pub fn lead(&self, index: usize) -> u64 {
        if index == 0 {
            return 0;
        }
        ((self.lines[index].start - self.lines[index - 1].start) / 2).min(330)
    }

    pub fn index(&self, ms: u64) -> usize {
        let next = self.lines.partition_point(|line| line.start <= ms);
        if next < self.lines.len() && self.lines[next].start - ms <= self.lead(next) {
            next
        } else {
            next.saturating_sub(1)
        }
    }
}

#[derive(Default)]
pub struct Clock {
    anchor: Option<Timeline>,
    rate: f64,
}

pub fn duration_matches(actual: u64, expected: u64) -> bool {
    actual > 0 && expected > 0 && actual.abs_diff(expected) <= 2000
}

impl Clock {
    pub fn rate(&self) -> f64 {
        self.rate
    }
    pub fn position(&self, now: Instant) -> Option<u64> {
        let sample = self.anchor?;
        let elapsed = now
            .saturating_duration_since(sample.sampled_at)
            .as_secs_f64();
        // QQ 音乐通常每 300ms 左右推送一次。失联时停止推演。
        if elapsed > 2. {
            return None;
        }
        Some(((sample.position_ms + elapsed * 1000. * self.rate) as u64).min(sample.duration_ms))
    }

    pub fn sync(&mut self, mut sample: Timeline, rate: f64, expected: u64) -> bool {
        if self
            .anchor
            .is_some_and(|last| last.sampled_at > sample.sampled_at)
        {
            return false;
        }
        if !duration_matches(sample.duration_ms, expected)
            || !sample.position_ms.is_finite()
            || !(0.1..=8.).contains(&rate)
        {
            return self.anchor.take().is_some();
        }
        sample.position_ms = sample.position_ms.clamp(0., sample.duration_ms as f64);
        let previous = self.position(sample.sampled_at);
        let jump = previous.is_none_or(|ms| ms.abs_diff(sample.position_ms as u64) > 150);
        if let Some(ms) = previous
            && !jump
        {
            sample.position_ms = ms as f64 * 0.7 + sample.position_ms * 0.3;
        }
        self.anchor = Some(sample);
        self.rate = rate;
        jump
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn short_phrases_are_not_skipped_during_preroll() {
        let sheet = Sheet {
            duration_ms: 1000,
            lines: [100, 200, 300]
                .map(|start| Line {
                    start,
                    end: start + 90,
                    text: "A".into(),
                    translation: None,
                    words: vec![],
                })
                .into(),
        };
        assert_eq!(sheet.index(0), 0);
        assert_eq!(sheet.index(100), 0);
        assert_eq!(sheet.index(149), 0);
        assert_eq!(sheet.index(150), 1);
        assert_eq!(sheet.index(200), 1);
        assert_eq!(sheet.index(250), 2);
    }

    #[test]
    fn stale_and_nonfinite_samples_do_not_move_clock_back() {
        let mut c = Clock::default();
        let t = Timeline::test(0.5);
        assert!(c.sync(t, 1., 100000));
        let old = Timeline {
            sampled_at: t.sampled_at - Duration::from_millis(1),
            position_ms: 0.,
            ..t
        };
        assert!(!c.sync(old, 1., 100000));
        assert_eq!(c.position(t.sampled_at), Some(50000));
        assert!(c.sync(
            Timeline {
                position_ms: f64::NAN,
                ..t
            },
            1.,
            100000
        ));
        assert_eq!(c.position(t.sampled_at), None);
    }

    #[test]
    fn clock_rejects_old_track_and_handles_seek_and_stall() {
        let mut c = Clock::default();
        let now = Instant::now();
        let mut t = Timeline {
            position_ms: 400.,
            duration_ms: 123000,
            sampled_at: now,
        };
        assert!(!c.sync(t, 1., 169000));
        assert_eq!(c.position(now), None);
        t.duration_ms = 169473;
        assert!(c.sync(t, 1.5, 169000));
        assert_eq!(c.position(now + Duration::from_millis(300)), Some(850));
        t.sampled_at += Duration::from_millis(300);
        t.position_ms = 860.;
        assert!(!c.sync(t, 1.5, 169000));
        assert_eq!(c.position(t.sampled_at), Some(853));
        t.position_ms = 130000.;
        assert!(c.sync(t, 1., 169000));
        assert_eq!(c.position(t.sampled_at), Some(130000));
        assert_eq!(c.position(now + Duration::from_secs(3)), None);
    }
}
