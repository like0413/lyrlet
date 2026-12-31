use super::*;

#[test]
fn no_duplicate_pushes() {
    let mut p = Progress::default();
    assert_eq!(p.observe(10, 210, 110), Some(0.5));
    assert_eq!(p.observe(10, 210, 110), None);
    assert_eq!(p.observe(10, 210, 60), Some(0.25));
    assert_eq!(p.observe(10, 210, 260), Some(1.));
    assert_eq!(p.observe(0, 0, 0), Some(0.));
    assert_eq!(p.observe(0, 0, 0), None);
}

#[test]
fn title_first_discards_old_position_but_accepts_new_duration() {
    let mut p = Progress::default();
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
    let mut p = Progress::default();
    p.observe(0, 200 * SECOND, 120 * SECOND);
    assert_eq!(p.observe(0, 200 * SECOND, 0), Some(0.));
    p.track_changed();
    assert_eq!(p.observe(0, 200 * SECOND, 0), Some(0.));
    assert_eq!(p.observe(0, 200 * SECOND, 80 * SECOND), Some(0.4));
    assert_eq!(p.observe(0, 200 * SECOND, 0), Some(0.));
}

#[test]
fn resume_same_duration_after_skip() {
    let mut p = Progress::default();
    p.observe(0, 200 * SECOND, 120 * SECOND);
    p.track_changed();
    assert_eq!(p.observe(0, 200 * SECOND, 120 * SECOND), None);
    assert_eq!(p.observe(0, 200 * SECOND, 121 * SECOND), Some(0.605));
    p.track_changed();
    p.changed_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
    assert!(p.observe(0, 200 * SECOND, 121 * SECOND).is_some());
}

#[test]
fn sparse_snapshot_uses_rate_and_excludes_paused_time() {
    let sample = Sample {
        position: SECOND,
        duration: 120 * SECOND,
    };
    let mut playback = Playback {
        playing: true,
        rate_milli: 1500,
        ..Default::default()
    };
    assert_eq!(
        estimated(sample, SECOND, 11 * SECOND, playback),
        16 * SECOND
    );
    assert_eq!(estimated(sample, 0, 11 * SECOND, playback), SECOND);
    assert_eq!(
        estimated(sample, 12 * SECOND, 11 * SECOND, playback),
        SECOND
    );
    assert_eq!(estimated(sample, SECOND, 200 * SECOND, playback), SECOND);
    playback.playing = false;
    assert_eq!(estimated(sample, SECOND, 11 * SECOND, playback), SECOND);
    let at = Instant::now();
    let mut anchor = Anchor {
        sample,
        updated: SECOND,
        at,
        position: 16 * SECOND,
        playback,
    };
    let resume = at + std::time::Duration::from_secs(10);
    assert_eq!(anchor.advance(resume), 16 * SECOND);
    anchor.at = resume;
    anchor.playback.playing = true;
    assert_eq!(
        anchor.advance(resume + std::time::Duration::from_secs(2)),
        19 * SECOND
    );
}
