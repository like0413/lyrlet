use super::super::LyricsProvider;
use crate::lyrics::{Line, Sheet, Word, duration_matches, lrc};
use std::{
    cell::RefCell,
    fs,
    io::{self, Read, Seek, SeekFrom},
    time::SystemTime,
};

const CHUNK: usize = 256 * 1024;
const MAX_RECORD: usize = 3 * 1024 * 1024;
const MARKER: &[u8] = b"\xa3key\xa4type\xa5track";

#[derive(Default)]
pub(crate) struct Index(RefCell<Cache>);
#[derive(Default)]
struct Cache {
    stamp: Option<(SystemTime, u64)>,
    entries: Vec<Entry>,
}
struct Entry {
    title: Box<str>,
    offset: u64,
    len: u32,
}

#[derive(Default)]
struct Song<'a> {
    title: &'a str,
    artists: Vec<&'a str>,
    album: &'a str,
    duration: u64,
    content: &'a str,
    translation: Option<&'a str>,
}

fn stamp(file: &fs::File) -> Option<(SystemTime, u64)> {
    let meta = file.metadata().ok()?;
    (meta.len() <= 128 * 1024 * 1024).then_some((meta.modified().ok()?, meta.len()))
}

impl LyricsProvider for Index {
    fn clear(&self) {
        *self.0.borrow_mut() = Cache::default();
    }
    fn load(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: Option<u64>,
    ) -> Option<Sheet> {
        if title.trim().is_empty() {
            return None;
        }
        let path = std::path::PathBuf::from(std::env::var_os("APPDATA")?)
            .join(r"SodaMusic\LunaCacheV2\entries.db");
        let mut file = fs::File::open(path).ok()?;
        let version = stamp(&file)?;
        let mut cache = self.0.borrow_mut();
        if cache.stamp != Some(version) {
            let entries = scan(&mut file, version.1).ok()?;
            if stamp(&file)? != version {
                return None;
            }
            *cache = Cache {
                stamp: Some(version),
                entries,
            };
        }
        cache.lookup(&mut file, title, artist, album, duration_ms)
    }
}

impl Cache {
    fn lookup(
        &self,
        file: &mut (impl Read + Seek),
        title: &str,
        artist: &str,
        album: &str,
        duration: Option<u64>,
    ) -> Option<Sheet> {
        let key = title.trim().to_ascii_lowercase();
        let first = self
            .entries
            .partition_point(|e| e.title.as_ref() < key.as_str());
        let mut bytes = Vec::new();
        let mut best = None;
        for entry in self.entries[first..]
            .iter()
            .take_while(|e| e.title.as_ref() == key)
        {
            file.seek(SeekFrom::Start(entry.offset)).ok()?;
            bytes.resize(entry.len as usize, 0);
            file.read_exact(&mut bytes).ok()?;
            // 客户端可能正在改写缓存，使用偏移量后仍需复核曲目信息。
            let Some((song, _)) = record(&bytes).ok().flatten() else {
                continue;
            };
            if !song.title.trim().eq_ignore_ascii_case(&key)
                || duration.is_some_and(|d| !duration_matches(d, song.duration))
                || (!artist.is_empty()
                    && !song.artists.iter().any(|a| {
                        artist.eq_ignore_ascii_case(a)
                            || artist
                                .split(['、', '/', ';', ',', '&'])
                                .any(|v| v.trim().eq_ignore_ascii_case(a))
                    }))
            {
                continue;
            }
            let score = (
                song.album != album,
                duration.unwrap_or(song.duration).abs_diff(song.duration),
            );
            if best.as_ref().is_none_or(|(old, _)| score < *old)
                && let Some(sheet) = song.sheet()
            {
                best = Some((score, sheet));
                if score == (false, 0) {
                    break;
                }
            }
        }
        best.map(|(_, sheet)| sheet)
    }
}

// 块尾只保留未完成的记录或跨块标记。超长记录按需扩容，损坏的记录不阻塞后续扫描。
fn scan(file: &mut impl Read, size: u64) -> io::Result<Vec<Entry>> {
    let finder = memchr::memmem::Finder::new(MARKER);
    let mut entries = Vec::new();
    let mut buf = vec![0; CHUNK];
    let mut base = 0u64;
    let mut kept = 0;
    while base + (kept as u64) < size {
        let len = buf.len().min((size - base) as usize);
        file.read_exact(&mut buf[kept..len])?;
        let mut consumed = len.saturating_sub(MARKER.len() + 5);
        for pos in finder.find_iter(&buf[..len]) {
            let header = if pos >= 3 && buf[pos - 3] == 0xdc {
                6
            } else {
                4
            };
            let Some(start) = pos.checked_sub(header) else {
                continue;
            };
            if !buf[start..len].starts_with(b"\xd4r") {
                continue;
            }
            let end = len.min(start + MAX_RECORD);
            match record(&buf[start..end]) {
                Ok(Some((song, n))) => entries.push(Entry {
                    title: song.title.trim().to_ascii_lowercase().into(),
                    offset: base + start as u64,
                    len: n as u32,
                }),
                Err(Incomplete) if end - start < MAX_RECORD && base + (len as u64) < size => {
                    consumed = start;
                    break;
                }
                _ => {}
            }
        }
        if base + len as u64 == size {
            break;
        }
        buf.copy_within(consumed..len, 0);
        kept = len - consumed;
        base += consumed as u64;
        if kept == buf.len() {
            buf.resize((kept * 2).min(MAX_RECORD), 0);
        }
    }
    entries.sort_by(|a, b| a.title.cmp(&b.title));
    Ok(entries)
}

// msgpackr 的字段表可在同一条目内复用。仅保留字段表的切片，跳过无关字段的值。
#[derive(Clone, Copy)]
enum Field {
    Playable,
    Track,
    Album,
    Artists,
    Title,
    Artist,
    AlbumName,
    Duration,
    Lyrics,
    Content,
    Translations,
    Chinese,
    Skip,
}
impl Field {
    fn child(self, key: &[u8]) -> Self {
        use Field::*;
        match (self, key) {
            (Playable, b"track") => Track,
            (Track, b"name") => Title,
            (Track, b"album") => Album,
            (Track, b"artists") => Artists,
            (Track, b"duration") => Duration,
            (Artists, b"name") => Artist,
            (Album, b"name") => AlbumName,
            (Lyrics, b"content") => Content,
            (Lyrics, b"translations") => Translations,
            (Translations, b"cn") => Chinese,
            _ => Skip,
        }
    }
}
struct Incomplete;
struct Reader<'a> {
    data: &'a [u8],
    fields: [Option<(&'a [u8], usize)>; 64],
    budget: usize,
    incomplete: bool,
    song: Song<'a>,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if n > self.data.len() {
            self.incomplete = true;
            return None;
        }
        let (head, rest) = self.data.split_at(n);
        self.data = rest;
        Some(head)
    }
    fn number(&mut self, n: usize) -> Option<u64> {
        Some(self.take(n)?.iter().fold(0, |v, &b| v * 256 + b as u64))
    }
    fn count(&mut self, tag: u8) -> Option<usize> {
        match tag {
            0x90..=0x9f => Some((tag & 15) as usize),
            0xdc | 0xdd => Some(self.number(if tag == 0xdc { 2 } else { 4 })? as usize),
            _ => None,
        }
    }
    fn string(&mut self, tag: u8) -> Option<&'a [u8]> {
        let n = match tag {
            0xa0..=0xbf => (tag & 31) as usize,
            0xd9..=0xdb => self.number(1 << (tag - 0xd9))? as usize,
            _ => return None,
        };
        self.take(n)
    }
    fn key(&mut self) -> Option<&'a [u8]> {
        let tag = self.number(1)? as u8;
        self.string(tag)
    }
    fn value(&mut self, field: Field, depth: usize) -> Option<()> {
        if depth > 32 {
            return None;
        }
        self.budget = self.budget.checked_sub(1)?;
        let tag = self.number(1)? as u8;
        let id = match tag {
            0xd4 if self.number(1)? == 0x72 => {
                let id = self.number(1)?.checked_sub(64)? as usize;
                let tag = self.number(1)? as u8;
                let n = self.count(tag)?;
                self.budget = self.budget.checked_sub(n)?;
                let keys = self.data;
                for _ in 0..n {
                    self.key()?;
                }
                *self.fields.get_mut(id)? = Some((keys, n));
                id
            }
            0x40..=0x7f if self.fields[(tag - 64) as usize].is_some() => (tag - 64) as usize,
            0..=127 | 0xcc..=0xcf => {
                let num = if tag < 128 {
                    tag as u64
                } else {
                    self.number(1 << (tag - 0xcc))?
                };
                if matches!(field, Field::Duration) {
                    self.song.duration = num
                }
                return Some(());
            }
            0xa0..=0xbf | 0xd9..=0xdb => {
                let raw = self.string(tag)?;
                if matches!(field, Field::Skip) {
                    return Some(());
                }
                let text = std::str::from_utf8(raw).ok()?;
                match field {
                    Field::Title => self.song.title = text,
                    Field::Artist => self.song.artists.push(text),
                    Field::AlbumName => self.song.album = text,
                    Field::Content => self.song.content = text,
                    Field::Chinese => self.song.translation = Some(text),
                    _ => {}
                }
                return Some(());
            }
            0x90..=0x9f | 0xdc | 0xdd => {
                for _ in 0..self.count(tag)? {
                    self.value(field, depth + 1)?;
                }
                return Some(());
            }
            _ => {
                self.take(match tag {
                    0xc0 | 0xc2 | 0xc3 | 0xe0..=0xff => 0,
                    0xd0 => 1,
                    0xd1 => 2,
                    0xca | 0xd2 => 4,
                    0xcb | 0xd3 => 8,
                    _ => return None,
                })?;
                return Some(());
            }
        };
        let (mut keys, n) = self.fields[id]?;
        for _ in 0..n {
            let child = if matches!(field, Field::Skip) {
                Field::Skip
            } else {
                std::mem::swap(&mut self.data, &mut keys);
                let key = self.key()?;
                std::mem::swap(&mut self.data, &mut keys);
                field.child(key)
            };
            self.value(child, depth + 1)?;
        }
        Some(())
    }
}

fn record(bytes: &[u8]) -> Result<Option<(Song<'_>, usize)>, Incomplete> {
    let mut r = Reader {
        data: bytes,
        fields: [None; 64],
        budget: 16384,
        incomplete: false,
        song: Song::default(),
    };
    if r.value(Field::Playable, 0)
        .and_then(|_| r.value(Field::Lyrics, 0))
        .is_none()
    {
        return if r.incomplete {
            Err(Incomplete)
        } else {
            Ok(None)
        };
    }
    let s = r.song;
    if s.title.is_empty()
        || s.duration == 0
        || s.content.is_empty()
        || s.content.as_bytes().contains(&0)
        || s.content.len() > 1024 * 1024
    {
        return Ok(None);
    }
    Ok(Some((s, bytes.len() - r.data.len())))
}

impl Song<'_> {
    fn sheet(&self) -> Option<Sheet> {
        let lines: Vec<_> = self.content.lines().filter_map(karaoke).collect();
        let mut sheet = if lines.is_empty() {
            lrc::parse(self.content, self.duration).ok()?
        } else {
            Sheet {
                duration_ms: self.duration,
                lines,
            }
        };
        if let Some(t) = self
            .translation
            .and_then(|v| lrc::parse(v, self.duration).ok())
        {
            for line in &mut sheet.lines {
                let pos = t
                    .lines
                    .partition_point(|l| l.start < line.start.saturating_sub(20));
                if let Some(tr) = t
                    .lines
                    .get(pos)
                    .filter(|l| l.start.abs_diff(line.start) <= 20)
                {
                    line.translation = Some(tr.text.clone());
                }
            }
        }
        Some(sheet)
    }
}
fn karaoke(raw: &str) -> Option<Line> {
    if raw.len() > 32768 {
        return None;
    }
    let (header, body) = raw.trim().strip_prefix('[')?.split_once(']')?;
    let (start, len) = header.split_once(',')?;
    let start: u64 = start.parse().ok()?;
    let end = start.checked_add(len.parse().ok()?)?;
    let mut words = Vec::new();
    let mut text = String::new();
    for part in body.strip_prefix('<')?.split('<') {
        let (tag, fragment) = part.split_once('>')?;
        let mut values = tag.split(',');
        let at = start.checked_add(values.next()?.parse().ok()?)?;
        let until = at.checked_add(values.next()?.parse().ok()?)?;
        text.push_str(fragment);
        if !fragment.is_empty() {
            words.push(Word {
                start: at,
                end: until,
                end_byte: text.len(),
            });
        }
    }
    Some(Line {
        start,
        end,
        text,
        words,
        translation: None,
    })
}

#[cfg(test)]
#[path = "../../../../tests/unit/media.players.soda.lyrics.rs"]
mod tests;
