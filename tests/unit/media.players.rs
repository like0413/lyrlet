use super::*;

#[test]
fn only_supported_players_are_eligible() {
    let players = Players::new();
    let cloud = players.resolve("CloudMusic.exe").unwrap();
    assert!(cloud.timeline && cloud.lyrics.is_none() && cloud.restore_from_tray.is_none());
    for source in ["汽水音乐", "SodaMusic.exe", "sodamusic.EXE"] {
        let soda = players.resolve(source).unwrap();
        assert_eq!(soda.exe, "SodaMusic.exe");
        assert!(!soda.timeline && soda.lyrics.is_none() && soda.restore_from_tray.is_some());
    }
    for sources in [
        ["MSEdge", "Tencent.QQMusic"],
        ["Tencent.QQMusic", "Spotify.exe"],
    ] {
        let qq = sources
            .into_iter()
            .find_map(|s| players.resolve(s))
            .unwrap();
        assert!(qq.timeline && qq.lyrics.is_some() && qq.restore_from_tray.is_none());
    }
    for other in [
        "MSEdge",
        "fake.cloudmusic.exe",
        "QQMusicHelper.exe",
        "汽水音乐助手",
        "fake.SodaMusic.exe",
    ] {
        assert!(players.resolve(other).is_none());
    }
}

#[test]
fn qq_music_sources_only() {
    let players = Players::new();
    let qq = players.resolve("QQMusic").unwrap();
    let matches_qq = |s: &str| qq.matches_source(s);
    assert!(matches_qq("Tencent.QQMusic"));
    assert!(matches_qq("QQMusic.exe"));
    assert!(matches_qq("tencent.qqmusic"));
    for other in [
        "MSEdge",
        "chrome.exe",
        "cloudmusic.exe",
        "QQMusicHelper.exe",
        "Other.QQMusic",
        "",
    ] {
        assert!(!matches_qq(other));
    }
}
