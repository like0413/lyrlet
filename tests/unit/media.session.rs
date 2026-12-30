use super::*;
use crate::{cover, media::artwork::read_bytes};
use windows::Win32::System::WinRT::*;
#[test]
fn switching_players_respects_playback_and_pause() {
    assert!(priority(true, false, false) > priority(false, true, true));
    assert!(priority(true, true, false) > priority(true, false, true));
    assert!(priority(false, false, true) > priority(false, true, false));
    assert!(priority(false, true, false) > priority(false, false, false));
}

#[test]
#[ignore = "需要正在运行的受支持播放器，只模拟媒体会话中断，不改变实际播放状态"]
fn desktop_session_recovery() -> Result<()> {
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let result = (|| {
        let manager = Manager::RequestAsync()?.join()?;
        let players = Players::new();
        let (tx, _rx) = std::sync::mpsc::channel();
        let connect = |id| {
            let (session, player) =
                supported_session(&manager, &players, &tx, &mut Vec::new(), None)?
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
        let players = Players::new();
        let (tx, _rx) = std::sync::mpsc::channel();
        let selected = supported_session(&manager, &players, &tx, &mut Vec::new(), None)?;
        if let Some((s, _)) = &selected {
            println!("selected {:?}", s.SourceAppUserModelId()?);
        }
        for i in 0..sessions.Size()? {
            let s = sessions.GetAt(i)?;
            if players
                .resolve(&s.SourceAppUserModelId()?.to_string())
                .is_some()
            {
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

#[test]
fn pending_notifications_are_coalesced() {
    let (tx, rx) = std::sync::mpsc::channel();
    let pending = Pending::default();
    for _ in 0..1000 {
        notify_once(&pending.timeline, &tx, Event::Timeline(1));
    }
    assert!(matches!(rx.try_recv(), Ok(Event::Timeline(1))));
    assert!(rx.try_recv().is_err());
}

#[test]
fn initial_query_and_subscription_failures_schedule_recheck() {
    let mut deadline = None;
    let failure = windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL);
    assert!(checked_selection::<Option<()>>(Err(failure), &mut deadline).is_none());
    let (_, rx) = std::sync::mpsc::channel();
    assert!(deadline.unwrap() > Instant::now());
    assert!(matches!(
        crate::media::wait_for_session(&rx, Instant::now()),
        Some(Event::Rebind)
    ));
    assert_eq!(
        checked_selection::<Option<()>>(Ok(None), &mut deadline),
        Some(None)
    );
    assert!(deadline.is_none());
}
