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
fn switching_players_respects_playback_and_pause() {
    assert!(priority(true, false, false) > priority(false, true, true));
    assert!(priority(true, true, false) > priority(true, false, true));
    assert!(priority(false, false, true) > priority(false, true, false));
    assert!(priority(false, true, false) > priority(false, false, false));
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

#[test]
fn reads_thumbnail_across_multiple_chunks() -> Result<()> {
    use windows::{
        Storage::Streams::{DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference},
        core::Interface,
    };
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let result = (|| {
        let bytes: Vec<u8> = (0..300_003).map(|i| (i % 251) as u8).collect();
        let stream = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream)?;
        writer.WriteBytes(&bytes)?;
        writer.StoreAsync()?.join()?;
        writer.DetachStream()?;
        stream.Seek(0)?;
        let reference = RandomAccessStreamReference::CreateFromStream(&stream)?;
        assert_eq!(read_bytes(reference.cast()?)?, bytes);
        Ok(())
    })();
    unsafe {
        RoUninitialize();
    }
    result
}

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
    assert!(track.accept_cover(art, &publish));
    assert!(!track.accept_cover(&[], &publish));
    assert!(track.accept_cover(art, &publish));
    assert_eq!(count.get(), 1);
    track.attempts = 3;
    track.missing(&publish);
    assert!(track.accept_cover(art, &publish));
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
fn only_supported_players_are_eligible() {
    let index = Arc::new(qq_lyrics::LyricsIndex::default());
    assert!(matches!(
        Player::from_source("CloudMusic.exe", &index),
        Some(Player::Cloud { .. })
    ));
    for source in ["汽水音乐", "SodaMusic.exe", "sodamusic.EXE"] {
        assert!(matches!(
            Player::from_source(source, &index),
            Some(Player::Soda { .. })
        ));
    }
    for sources in [
        ["MSEdge", "Tencent.QQMusic"],
        ["Tencent.QQMusic", "Spotify.exe"],
    ] {
        assert!(matches!(
            sources
                .into_iter()
                .find_map(|source| Player::from_source(source, &index)),
            Some(Player::Qq { .. })
        ));
    }
    assert!(
        [
            "MSEdge",
            "fake.cloudmusic.exe",
            "QQMusicHelper.exe",
            "汽水音乐助手",
            "fake.SodaMusic.exe"
        ]
        .into_iter()
        .find_map(|source| Player::from_source(source, &index))
        .is_none()
    );
}

#[test]
#[ignore = "需要正在运行的受支持播放器，只模拟媒体会话中断，不改变实际播放状态"]
fn desktop_session_recovery() -> Result<()> {
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let result = (|| {
        let manager = Manager::RequestAsync()?.join()?;
        let index = Arc::new(qq_lyrics::LyricsIndex::default());
        let (tx, _rx) = std::sync::mpsc::channel();
        let connect = |id| {
            let (session, player) =
                supported_session(&manager, &index, &tx, &mut Vec::new(), None)?
                    .expect("需要播放器");
            Watch::new(session, player, id, tx.clone())
        };
        let mut active = Some(connect(1)?);
        let (updates, queue) = std::sync::mpsc::channel();
        let publish = |update| updates.send(update).unwrap();
        for attempt in 0..4 {
            assert!(replace_watch(&mut active, None, 2, attempt != 0, &publish).is_some());
        }
        assert!(replace_watch(&mut active, Some(connect(2)?), 2, true, &publish).is_none());
        assert!(
            matches!(queue.try_recv(),Ok(Update::Playback(p)) if !p.playing && !p.enabled.contains(&true))
        );
        assert!(matches!(queue.try_recv(), Ok(Update::Session(Some(2)))));
        assert!(queue.try_recv().is_err());
        Ok(())
    })();
    unsafe {
        RoUninitialize();
    }
    result
}

#[test]
#[ignore = "需要 Windows 桌面，只读检查多播放器并存时的选择"]
fn desktop_sources() -> Result<()> {
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let result = (|| {
        let manager = Manager::RequestAsync()?.join()?;
        let sessions = manager.GetSessions()?;
        let index = Arc::new(qq_lyrics::LyricsIndex::default());
        let (tx, _rx) = std::sync::mpsc::channel();
        let selected = supported_session(&manager, &index, &tx, &mut Vec::new(), None)?;
        if let Some((s, _)) = &selected {
            println!("selected {:?}", s.SourceAppUserModelId()?);
        }
        for i in 0..sessions.Size()? {
            let s = sessions.GetAt(i)?;
            if Player::from_source(&s.SourceAppUserModelId()?.to_string(), &index).is_some() {
                let chosen = &selected.as_ref().unwrap().0;
                assert!(!playback(&s)?.playing || playback(chosen)?.playing);
            }
            let source = s.SourceAppUserModelId()?;
            if source == "cloudmusic.exe" || source == "汽水音乐" {
                let p = s.TryGetMediaPropertiesAsync()?.join()?;
                println!(
                    "{source} timeline {:?}, controls {:?}, art {}",
                    s.GetTimelineProperties()?.EndTime()?.Duration,
                    playback(&s)?.enabled,
                    cover::decode(&read_bytes(p.Thumbnail()?)?).is_some()
                );
            }
        }
        Ok(())
    })();
    unsafe {
        RoUninitialize();
    }
    result
}

impl Playback {
    pub fn playing_for_test() -> Self {
        Self {
            playing: true,
            rate_milli: 1000,
            enabled: [true; 3],
            toggle: true,
        }
    }
}
