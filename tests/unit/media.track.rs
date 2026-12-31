use super::*;
use crate::media::{Action, Manager, session::Sessions};
use windows::{Win32::System::WinRT::*, core::Result};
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
    let art = include_bytes!("../../assets/tray.png");
    let count = std::cell::Cell::new(0);
    let publish = |update| {
        if matches!(update, Update::Art(_)) {
            count.set(count.get() + 1)
        }
    };
    track.pending = Some(2);
    track.complete(1, artwork::decode(art, None), &publish);
    assert_eq!(count.get(), 0);
    track.complete(2, artwork::decode(art, None), &publish);
    assert!(artwork::decode(&[], None).is_none());
    assert!(matches!(
        artwork::decode(art, track.cover_hash),
        Some(artwork::Image::Same)
    ));
    assert_eq!(count.get(), 1);
    track.attempts = 3;
    track.missing(&publish);
    track.pending = Some(3);
    track.complete(3, artwork::decode(art, track.cover_hash), &publish);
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
#[ignore = "只读访问正在播放且提供封面的媒体会话"]
fn desktop_artwork() -> Result<()> {
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let result = (|| {
        let manager = Manager::RequestAsync()?.join()?;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut sessions = Sessions::new();
        assert!(sessions.refresh(&manager, &tx, false, &|_| {}));
        let watch = sessions.active.as_ref().expect("需要播放器");
        let mut worker = artwork::Worker::new(tx);
        let mut track = TrackReader::default();
        let start = Instant::now();
        let publish = |update| {
            if matches!(update, Update::Lyrics(Some(_))) {
                println!("lyrics {:?}", start.elapsed());
            }
        };
        track.refresh(watch, true, &publish, &mut worker);
        println!("refresh {:?}", start.elapsed());
        assert!(track.pending.is_some(), "播放器没有提供封面");
        let deadline = start + Duration::from_secs(10);
        while !matches!(
            rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap(),
            Event::Artwork
        ) {}
        let (id, image) = worker.take().unwrap();
        track.complete(id, image, &publish);
        assert!(track.cover_hash.is_some());
        println!("artwork {:?}", start.elapsed());
        Ok(())
    })();
    unsafe {
        RoUninitialize();
    }
    result
}

#[test]
fn queued_notifications_do_not_starve_artwork_retry() {
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(Event::Timeline(1)).unwrap();
    let mut reader = TrackReader {
        retry: Some(Instant::now()),
        ..Default::default()
    };
    assert!(matches!(reader.receive(&rx, 1), Some(Event::Track(1))));
    assert!(matches!(rx.try_recv(), Ok(Event::Timeline(1))));
    assert!(rx.try_recv().is_err());
}

#[test]
fn lyrics_retry_wakes_without_player_events() {
    let (_tx, rx) = std::sync::mpsc::channel();
    let mut reader = TrackReader {
        lyrics_retry: Some(Instant::now()),
        retry: Some(Instant::now() + Duration::from_secs(1)),
        ..Default::default()
    };
    assert!(matches!(reader.receive(&rx, 5), Some(Event::Timeline(5))));
    assert!(reader.lyrics_retry.is_none());
    assert_eq!(reader.deadline(), reader.retry);
    assert_eq!(reader.attempts, 0);
}
