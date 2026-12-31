use super::*;

impl Timeline {
    pub fn test(fraction: f64) -> Self {
        Self {
            position_ms: fraction * 100000.,
            duration_ms: 100000,
            sampled_at: Instant::now(),
        }
    }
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

impl Playback {
    pub fn playing_for_test() -> Self {
        Self {
            extrapolate: false,
            playing: true,
            rate_milli: 1000,
            enabled: [true; 3],
            toggle: true,
        }
    }
}

#[test]
fn events_are_scoped_to_the_originating_session() {
    for event in [
        Event::Track(2),
        Event::Timeline(2),
        Event::Playback(2),
        Event::Command(2, Action::Next),
        Event::ToggleWindow(2),
        Event::Volume(2, VolumeInput::Wheel(120)),
        Event::Slider(2, Slider::default()),
    ] {
        assert_eq!(event.session_id(), Some(2));
    }
    for event in [
        Event::Stop,
        Event::Rebind,
        Event::Reselect,
        Event::Lyrics(true),
        Event::Artwork,
    ] {
        assert_eq!(event.session_id(), None);
    }
}
