use super::*;
#[test]
#[ignore = "需要汽水音乐 4.0 本地缓存"]
fn local_cache() {
    let bytes = fs::read(
        std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap())
            .join(r"SodaMusic\LunaCacheV2\entries.db"),
    )
    .unwrap();
    let songs = scan(&mut &bytes[..], bytes.len() as u64).unwrap();
    let sheets: Vec<_> = songs
        .iter()
        .filter_map(|e| {
            record(&bytes[e.offset as usize..])
                .ok()
                .flatten()?
                .0
                .sheet()
        })
        .filter_map(Sheet::validated)
        .collect();
    eprintln!(
        "songs {} sheets {} timed {} translated {}",
        songs.len(),
        sheets.len(),
        sheets
            .iter()
            .filter(|s| s.lines.iter().any(|l| !l.words.is_empty()))
            .count(),
        sheets
            .iter()
            .filter(|s| s.lines.iter().any(|l| l.translation.is_some()))
            .count()
    );
    assert!(!sheets.is_empty());
}

#[test]
#[ignore = "需要汽水音乐正在播放已缓存歌曲"]
fn live_soda_lyrics() -> windows::core::Result<()> {
    use windows::Win32::System::WinRT::*;
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let manager = crate::media::Manager::RequestAsync()?.join()?;
    let session = manager
        .GetSessions()?
        .into_iter()
        .find(|s| s.SourceAppUserModelId().is_ok_and(|v| v == "汽水音乐"))
        .expect("未找到汽水音乐");
    let props = session.TryGetMediaPropertiesAsync()?.join()?;
    let duration = session.GetTimelineProperties()?.EndTime()?.Duration as u64 / 10000;
    let sheet = Index::default()
        .load(
            &props.Title()?.to_string(),
            &props.Artist()?.to_string(),
            &props.AlbumTitle()?.to_string(),
            Some(duration),
        )
        .and_then(Sheet::validated)
        .expect("未匹配到歌词");
    eprintln!("duration {duration}, lines {}", sheet.lines.len());
    unsafe {
        RoUninitialize();
    }
    Ok(())
}

#[test]
fn timed_words_translation_and_overflow() {
    let song = Song {
        title: "",
        album: "",
        artists: vec![],
        duration: 4000,
        content: "[1005,800]<0,300,0>甲<400,400,0>乙",
        translation: Some("[00:01.00]译文"),
    };
    let sheet = song.sheet().unwrap().validated().unwrap();
    let line = &sheet.lines[0];
    assert_eq!(line.text, "甲乙");
    assert_eq!(line.translation.as_deref(), Some("译文"));
    assert_eq!(line.words[0].end_byte, 3);
    assert_eq!((line.words[1].start, line.words[1].end), (1405, 1805));
    assert!(karaoke("[18446744073709551615,1]<0,1,0>x").is_none());
}

const SAMPLE:&[u8]=b"\xd4rI\xdc\x00\x03\xa3key\xa4type\xa5track\xa0\xa0\xd4rJ\x93\xa4name\xa8duration\xa7artists\xa1X\xcd\x27\x10\x91\xd4rK\x91\xa4name\xa1Y\xd4rL\x91\xa7content\xab[00:01.00]Z";

#[test]
fn oversized_record_and_stale_offsets() {
    let mut data = SAMPLE[..SAMPLE.len() - 12].to_vec();
    data.push(0xdb);
    data.extend_from_slice(&(CHUNK as u32).to_be_bytes());
    data.resize(data.len() + CHUNK, b'z');
    let offset = data.len();
    data.extend_from_slice(SAMPLE);
    let entries = scan(&mut &data[..], data.len() as u64).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].offset, offset as u64);
    let index = Index(RefCell::new(Cache {
        entries,
        stamp: None,
    }));
    let mut cursor = io::Cursor::new(data);
    assert_eq!(
        index
            .0
            .borrow()
            .lookup(&mut cursor, "X", "Y", "", None)
            .unwrap()
            .lines[0]
            .text,
        "Z"
    );
    let title = memchr::memchr(b'X', SAMPLE).unwrap();
    cursor.get_mut()[offset + title] = b'Q';
    assert!(
        index
            .0
            .borrow()
            .lookup(&mut cursor, "X", "Y", "", None)
            .is_none()
    );
    index.clear();
    assert_eq!(index.0.borrow().entries.capacity(), 0);
}

#[test]
fn truncated_record_does_not_hide_next_song() {
    let bytes = SAMPLE;
    for n in 0..bytes.len() {
        assert!(scan(&mut &bytes[..n], n as u64).unwrap().is_empty());
    }
    for cut in [1, 4, 10, bytes.len() - 2] {
        let mut data = vec![0; CHUNK - cut];
        data[..bytes.len() - 5].copy_from_slice(&bytes[..bytes.len() - 5]);
        data.extend_from_slice(bytes);
        let entries = scan(&mut &data[..], data.len() as u64).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].offset, (CHUNK - cut) as u64);
        let cache = Cache {
            entries,
            stamp: None,
        };
        let mut cursor = io::Cursor::new(data);
        assert!(cache.lookup(&mut cursor, "X", "wrong", "", None).is_none());
        assert!(
            cache
                .lookup(&mut cursor, "X", "Y", "", Some(50000))
                .is_none()
        );
        assert_eq!(
            cache.lookup(&mut cursor, "x", "Y", "", None).unwrap().lines[0].text,
            "Z"
        );
    }
}

#[test]
#[ignore = "使用本地缓存进行 Release 性能测量"]
fn soda_index_cost() {
    use std::{hint::black_box, time::Instant};
    let path = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap())
        .join(r"SodaMusic\LunaCacheV2\entries.db");
    let data = fs::read(path).unwrap();
    let entries = scan(&mut &data[..], data.len() as u64).unwrap();
    let song = entries
        .iter()
        .min_by_key(|e| e.offset)
        .and_then(|e| record(&data[e.offset as usize..]).ok().flatten())
        .unwrap()
        .0;
    let retained = entries.capacity() * size_of::<Entry>()
        + entries.iter().map(|s| s.title.len()).sum::<usize>();
    eprintln!(
        "bytes {} songs {} retained {}",
        data.len(),
        entries.len(),
        retained
    );
    let idx = Index::default();
    let load = || {
        idx.load(song.title, song.artists[0], song.album, Some(song.duration))
            .unwrap()
    };
    black_box(load());
    for (label, n) in [("scan", 40), ("reload", 40), ("hit", 1000), ("miss", 1000)] {
        let mut t = vec![];
        for _ in 0..n {
            if label == "reload" {
                idx.0.borrow_mut().stamp = None
            }
            let start = Instant::now();
            match label {
                "scan" => {
                    black_box(scan(&mut &data[..], data.len() as u64).unwrap());
                }
                "miss" => {
                    black_box(idx.load("___unknown___", "", "", None));
                }
                _ => {
                    black_box(load());
                }
            }
            t.push(start.elapsed().as_nanos());
        }
        t.sort();
        eprintln!("{label} p50 {} ns p95 {} ns", t[n / 2], t[n * 95 / 100]);
    }
}
