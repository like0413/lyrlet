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
