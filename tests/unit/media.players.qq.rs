use super::super::LyricsProvider;
use super::*;

impl LyricsIndex {
    fn from_roots(roots: &[PathBuf]) -> Self {
        Self::build(roots.to_vec(), false)
    }
}

const SYNTHETIC_QRC: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/synthetic_qm.qrc"
));

#[test]
fn qmc_mask_decodes_the_offset_header() {
    let encrypted = [
        0x98, 0x25, 0xb0, 0xac, 0xe3, 0x02, 0x83, 0x68, 0xe8, 0xfc, 0x6c,
    ];
    assert_eq!(decode_qmc_mask(&encrypted), b"[offset:0]\n");
}

#[test]
fn decrypt_rejects_invalid_or_empty_payloads() {
    assert!(matches!(decrypt_qrc(&[]), Err(QrcError::Empty)));
    assert!(matches!(
        decrypt_qrc(b"not a qrc"),
        Err(QrcError::MissingHeader | QrcError::InvalidHeader)
    ));
}

#[test]
fn loads_synthetic_encrypted_cache_end_to_end() {
    let root = tempfile::tempdir().unwrap();
    let lyrics = root.path().join("QQMusicLyricNew");
    fs::create_dir(&lyrics).unwrap();
    fs::write(
        lyrics.join("Tester - Test Song - 30 - Fixture_qm.qrc"),
        SYNTHETIC_QRC,
    )
    .unwrap();
    let index = LyricsIndex::from_roots(&[root.path().to_path_buf()]);
    let sheet = index
        .load("Test Song", "Tester", "Fixture", Some(30_000))
        .unwrap();
    assert_eq!(sheet.duration_ms, 30_000);
    assert_eq!(
        sheet
            .lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>(),
        ["你好", "世界"]
    );
    assert_eq!(sheet.lines[0].start, 3000);
    assert_eq!(sheet.lines[0].end, 3600);
    assert_eq!(sheet.lines[0].words.len(), 2);
    assert_eq!(sheet.lines[1].words.len(), 2);
}

#[test]
fn parses_lyrics_after_the_leading_credit_block() {
    let plaintext = "[0,20]词(0,1)曲(1,1)\n[30,20]编(30,1)曲(31,1)\n[210,1000]真(210,500)正(710,500)\n[1300,20]快(1300,10)歌(1310,10)\n";
    let sheet = parse_plaintext(plaintext, 5000).unwrap();
    assert_eq!(sheet.duration_ms, 5000);
    assert_eq!(sheet.lines.len(), 2);
    assert_eq!(sheet.lines[0].text, "真正");
    assert_eq!(sheet.lines[0].start, 210);
    assert_eq!(sheet.lines[0].end, 1210);
    assert!(sheet.lines[0].translation.is_none());
    assert_eq!(
        sheet.lines[0]
            .words
            .iter()
            .map(|word| (word.start, word.end, word.end_byte))
            .collect::<Vec<_>>(),
        [(210, 710, 3), (710, 1210, 6)]
    );
    assert_eq!(sheet.lines[1].text, "快歌");
}

#[test]
fn zero_duration_spaces_and_punctuation_do_not_lose_word_highlight() {
    let plaintext = "[0,10]词(0,5)曲(5,5)\n[3000,1300]孩(3000,200)子(3200,200)们(3400,200) (3600,0)朗(3600,400)读(4000,300)。(4300,0)\n";
    let sheet = parse_plaintext(plaintext, 10000).unwrap();
    assert_eq!(sheet.lines.len(), 1);
    let line = &sheet.lines[0];
    assert_eq!(line.text, "孩子们 朗读。");
    assert_eq!(line.words.len(), 5);
    assert_eq!(
        line.words
            .iter()
            .map(|word| (word.start, word.end, word.end_byte))
            .collect::<Vec<_>>(),
        [
            (3000, 3200, 3),
            (3200, 3400, 6),
            (3400, 3600, 9),
            (3600, 4000, 13),
            (4000, 4300, 19),
        ]
    );
}

#[test]
fn drops_lyrics_that_have_no_valid_timeline() {
    let plaintext = "[0,10]词(0,5)曲(5,5)\n[3000,1000]可(3000,500)以(3500,500)\n[9000,1000]太(9000,500)晚(9500,500)\n";
    let sheet = parse_plaintext(plaintext, 5000).unwrap();
    assert_eq!(sheet.lines.len(), 1);
    assert_eq!(sheet.lines[0].text, "可以");
}

#[test]
fn parses_nested_dashes_in_title_and_album() {
    let files = parse_lyrics_file_name("Artist - Title - Part - 200 - Album - Deluxe_qm.qrc");
    assert_eq!(
        files,
        [LyricsFile {
            title: "Title - Part".into(),
            artist: "Artist".into(),
            album: "Album - Deluxe".into(),
            duration_ms: 200_000,
        }]
    );
    let files = parse_lyrics_file_name("Artist - 1984 - Reprise - 201 - Album_qm.qrc");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].title, "1984 - Reprise");
}

#[test]
fn only_main_lyrics_files_are_matched() {
    assert!(parse_lyrics_file_name("Artist - Title - 200 - Album_qmts.qrc").is_empty());
    assert!(parse_lyrics_file_name("Artist - Title - 200 - Album_qmRoma.qrc").is_empty());
    assert!(parse_lyrics_file_name("Artist - Title - 200 - Album_qm.qrc").len() == 1);
}

#[test]
fn matches_replaced_characters_artist_separators_and_case() {
    let file = LyricsFile {
        title: "are we_".into(),
        artist: "A_B".into(),
        album: "X_".into(),
        duration_ms: 100_000,
    };
    let index = LyricsIndex {
        state: Mutex::new(IndexState {
            entries: vec![IndexedLyrics {
                path: PathBuf::new(),
                modified: SystemTime::UNIX_EPOCH,
                title: text_key(&file.title),
                artist: artist_key(&file.artist),
                album: text_key(&file.album),
                duration_ms: file.duration_ms,
            }],
            ..IndexState::default()
        }),
        use_user_config: false,
    };
    let state = index.state.lock().unwrap();
    assert!(state.find_best("ARE WE?", "A/B", "x?", None).is_some());
    assert!(state.find_best("are we?", "A、B", "x?", None).is_some());
    assert!(state.find_best("are we?", "A/B", "Other", None).is_none());
    assert!(state.find_best("are we?", "A/B", "", None).is_some());
}

#[test]
fn parses_webkit_cache_ini() {
    let ini = "[Other]\nPath=ignored\n[WebkitCache]\nPath=F:\\QQMusicCache\\WebkitCache\n";
    assert_eq!(
        ini_webkit_cache_path(ini),
        Some(r"F:\QQMusicCache\WebkitCache")
    );
    assert_eq!(ini_webkit_cache_path("[Other]\nPath=none\n"), None);
}

#[test]
fn finds_matching_cache_file_and_prefers_closest_duration() {
    let root = tempfile::tempdir().unwrap();
    let lyrics = root.path().join("QQMusicLyricNew");
    fs::create_dir(&lyrics).unwrap();
    for name in [
        "A_B - Song - 100 - Album_qm.qrc",
        "A_B - Song - 130 - Album_qm.qrc",
        "A_B - Song - 130 - Album_qmts.qrc",
        "A_B - Other - 130 - Album_qm.qrc",
    ] {
        fs::write(lyrics.join(name), b"x").unwrap();
    }
    let index = LyricsIndex::from_roots(&[root.path().to_path_buf()]);
    {
        let state = index.state.lock().unwrap();
        let found = state
            .find_best("Song", "A / B", "Album", Some(101_000))
            .unwrap();
        assert_eq!(found.duration_ms, 100_000);
        assert!(found.path.ends_with("A_B - Song - 100 - Album_qm.qrc"));
    }
    {
        let state = index.state.lock().unwrap();
        let found = state
            .find_best("Song", "A / B", "Album", Some(128_000))
            .unwrap();
        assert_eq!(found.duration_ms, 130_000);
        assert!(
            state
                .find_best("Song", "A / B", "Wrong Album", None)
                .is_none()
        );
    }
}

#[test]
fn refreshes_index_for_cache_files_added_after_startup_scan() {
    let root = tempfile::tempdir().unwrap();
    let lyrics = root.path().join("QQMusicLyricNew");
    fs::create_dir(&lyrics).unwrap();
    let index = LyricsIndex::from_roots(&[root.path().to_path_buf()]);
    assert!(index.state.lock().unwrap().entries.is_empty());

    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(
        lyrics.join("Tester - Late Song - 30 - Fixture_qm.qrc"),
        SYNTHETIC_QRC,
    )
    .unwrap();
    let sheet = index
        .load("Late Song", "Tester", "Fixture", Some(30_000))
        .unwrap();
    assert_eq!(sheet.duration_ms, 30_000);
    assert_eq!(sheet.lines.len(), 2);
}

#[test]
fn refreshes_index_when_the_same_song_gets_a_new_duration_variant() {
    let root = tempfile::tempdir().unwrap();
    let lyrics = root.path().join("QQMusicLyricNew");
    fs::create_dir(&lyrics).unwrap();
    fs::write(
        lyrics.join("Tester - Test Song - 45 - Fixture_qm.qrc"),
        SYNTHETIC_QRC,
    )
    .unwrap();
    let index = LyricsIndex::from_roots(&[root.path().to_path_buf()]);
    assert!(
        index
            .load("Test Song", "Tester", "Fixture", Some(30_000))
            .is_none()
    );

    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(
        lyrics.join("Tester - Test Song - 30 - Fixture_qm.qrc"),
        SYNTHETIC_QRC,
    )
    .unwrap();
    let sheet = index
        .load("Test Song", "Tester", "Fixture", Some(30_000))
        .unwrap();
    assert_eq!(sheet.duration_ms, 30_000);
}

#[test]
fn falls_back_to_line_level_lrc_with_inferred_end_times() {
    let plaintext =
        "[ti:Test]\n[00:00:00]纯音乐，请您欣赏\n[00:05.31]第一句\n[00:10.00]\n[00:12.50]第二句\n";
    let sheet = parse_plaintext(plaintext, 20_000).unwrap();
    assert_eq!(sheet.lines.len(), 3);
    assert_eq!(sheet.lines[0].start, 0);
    assert_eq!(sheet.lines[0].end, 5310);
    assert_eq!(sheet.lines[1].start, 5310);
    assert_eq!(sheet.lines[1].end, 12_500);
    assert_eq!(sheet.lines[2].end, 20_000);
    assert!(sheet.lines.iter().all(|line| line.words.is_empty()));
    assert!(matches!(
        parse_plaintext("未经许可,不得翻唱或使用", 20_000),
        Err(QrcError::NoLyrics)
    ));
}

#[test]
#[ignore = "读取本机 QQ 音乐缓存，验证真实 QRC 的解密与解析"]
fn local_qq_cache_samples() {
    let index = LyricsIndex::scan();
    for (title, artist, count, words) in [
        ("当一颗油盐不进的四季豆", "歪歪超/有只芥子", 32, 368),
        ("风走月留", "庄东茹", 31, 236),
    ] {
        let sheet = index.load(title, artist, title, None).unwrap();
        assert_eq!(sheet.lines.len(), count);
        assert_eq!(
            sheet
                .lines
                .iter()
                .map(|line| line.words.len())
                .sum::<usize>(),
            words
        );
    }
}

#[test]
fn lrc_bounds_and_simultaneous_lines() {
    assert!(parse_lrc("[offset:-9223372036854775808]\n[00:01]x", 30000).is_err());
    let s = parse_lrc(
        &("[00:01]".repeat(4000) + "x\n[00:01]译文\n[00:03]y"),
        30000,
    )
    .unwrap();
    assert_eq!(s.lines.len(), 3);
    assert_eq!(s.lines[1].text, "译文");
    assert_eq!(s.lines[0].end, 3000);
    assert_eq!(s.lines[1].end, 3000);
    assert!(parse_lrc(&("[00:01]".repeat(32769) + "x"), 30000).is_err());
}
