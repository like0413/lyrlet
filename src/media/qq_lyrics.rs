//! 读取 QQ 音乐本地歌词缓存中的加密 QRC，并转换为面板使用的逐字歌词。
//!
//! QQ 音乐把缓存根目录保存在当前用户的 `LogConfig` 注册表项和
//! `WebkitCachePath.ini` 中。程序启动时按当前配置扫描一次目录并建立内存索引，
//! 之后切歌只查询索引并读取命中的文件，不重复解析目录。

use crate::lyrics::{Line, Sheet, Word, duration_matches};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};
use windows_registry::CURRENT_USER;

const QQ_LOG_CONFIG: &str = r"Software\Tencent\QQMusic\LogConfig";
const CACHE_ROOT_VALUE: &str = "CACHEPATH";
const WEBKIT_CACHE_VALUE: &str = "WEBKITCACHE";
const WEBKIT_INI: &str = r"Tencent\QQMusic\WebkitCachePath.ini";
const MAX_ENCRYPTED_BYTES: usize = 2 * 1024 * 1024;
const MAX_DURATION_MS: u64 = 86_400_000;
const LYRICS_SUFFIX: &str = "_qm.qrc";

// QQ 音乐新版缓存目录中的子目录；旧版或未来改名时还会扫描名称含 lyric 的子目录。
const LYRIC_DIRECTORIES: &[&str] = &[
    "QQMusicLyricNew",
    "QQMusicLyric",
    "LyricNew",
    "Lyric",
    "Lyrics",
];

// 片头署名被压进开头几十毫秒内的密集音节，正歌音节明显更长。
const CREDIT_PREFIX_WINDOW_MS: u64 = 2_000;
const CREDIT_MAX_MEDIAN_SYLLABLE_MS: u64 = 100;

#[derive(Debug)]
enum QrcError {
    Empty,
    TooLarge,
    MissingHeader,
    InvalidHeader,
    DecryptionFailed,
    NoLyrics,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LyricsFile {
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
}

#[derive(Default)]
pub(super) struct LyricsIndex {
    state: Mutex<IndexState>,
    use_user_config: bool,
}

#[derive(Default)]
struct IndexState {
    roots: Vec<PathBuf>,
    directories: Vec<PathBuf>,
    fingerprint: Vec<(PathBuf, SystemTime)>,
    entries: Vec<IndexedLyrics>,
}

struct IndexedLyrics {
    path: PathBuf,
    modified: SystemTime,
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
}

impl LyricsIndex {
    /// 程序启动时按 QQ 音乐当前配置扫描缓存目录并建立索引。
    pub fn scan() -> Self {
        Self::build(cache_roots(), true)
    }

    #[cfg(test)]
    fn from_roots(roots: &[PathBuf]) -> Self {
        Self::build(roots.to_vec(), false)
    }

    fn build(roots: Vec<PathBuf>, use_user_config: bool) -> Self {
        Self {
            state: Mutex::new(IndexState::build(roots)),
            use_user_config,
        }
    }

    /// 按媒体会话给出的曲目信息查询索引并解析命中的缓存。
    ///
    /// `duration_ms` 来自当前播放时间轴，仅在同名缓存有多个版本时用于挑选最接近的
    /// 时长；匹配仍以文件名中的歌名、歌手和专辑为准。
    pub(super) fn load(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: Option<u64>,
    ) -> Option<Sheet> {
        if title.trim().is_empty() || artist.trim().is_empty() {
            return None;
        }
        if let Some(sheet) = self.try_load(title, artist, album, duration_ms) {
            return Some(sheet);
        }
        // 正常命中的切歌不触碰目录。只有未命中或读取失败时，才检查目录是否
        // 新增/替换过缓存文件；QQ 音乐会在播放过程中继续写入新的 .qrc。
        if self.refresh_if_changed() {
            self.try_load(title, artist, album, duration_ms)
        } else {
            None
        }
    }

    fn try_load(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: Option<u64>,
    ) -> Option<Sheet> {
        let (path, duration_ms) = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let found = state.find_best(title, artist, album, duration_ms)?;
            if duration_ms.is_some_and(|expected| !duration_matches(expected, found.duration_ms)) {
                return None;
            }
            (found.path.clone(), found.duration_ms)
        };
        let encrypted = read_limited(&path)?;
        let plaintext = decrypt_qrc(&encrypted).ok()?;
        parse_plaintext(&plaintext, duration_ms).ok()
    }

    fn refresh_if_changed(&self) -> bool {
        let roots = if self.use_user_config {
            cache_roots()
        } else {
            self.state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .roots
                .clone()
        };
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if roots == state.roots
            && directory_fingerprint(&roots, &state.directories) == state.fingerprint
        {
            return false;
        }
        *state = IndexState::build(roots);
        true
    }
}

impl IndexState {
    fn build(roots: Vec<PathBuf>) -> Self {
        let directories = lyric_directories(&roots);
        let mut entries = Vec::new();
        for directory in &directories {
            let Ok(read_dir) = fs::read_dir(directory) else {
                continue;
            };
            for entry in read_dir.flatten() {
                if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                    continue;
                }
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let files = parse_lyrics_file_name(&name);
                if files.is_empty() {
                    continue;
                }
                let modified = entry
                    .metadata()
                    .and_then(|metadata| metadata.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                for file in files {
                    entries.push(IndexedLyrics {
                        path: entry.path(),
                        modified,
                        title: text_key(&file.title),
                        artist: artist_key(&file.artist),
                        album: text_key(&file.album),
                        duration_ms: file.duration_ms,
                    });
                }
            }
        }
        let fingerprint = directory_fingerprint(&roots, &directories);
        Self {
            roots,
            directories,
            fingerprint,
            entries,
        }
    }

    fn find_best(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        expected_duration_ms: Option<u64>,
    ) -> Option<&IndexedLyrics> {
        let title = QueryText::new(title);
        if title.plain.is_empty() {
            return None;
        }
        let artist = artist_key(artist);
        if artist.is_empty() {
            return None;
        }
        let album = (!album.trim().is_empty()).then(|| QueryText::new(album));
        let mut best: Option<(u64, SystemTime, &IndexedLyrics)> = None;
        for file in &self.entries {
            if !title.matches(&file.title)
                || artist != file.artist
                || album
                    .as_ref()
                    .is_some_and(|album| !album.matches(&file.album))
            {
                continue;
            }
            let duration_difference =
                expected_duration_ms.map_or(0, |duration| duration.abs_diff(file.duration_ms));
            let better = best
                .as_ref()
                .is_none_or(|(best_difference, best_modified, _)| {
                    duration_difference < *best_difference
                        || (duration_difference == *best_difference
                            && file.modified > *best_modified)
                });
            if better {
                best = Some((duration_difference, file.modified, file));
            }
        }
        best.map(|(_, _, file)| file)
    }
}

fn directory_fingerprint(roots: &[PathBuf], directories: &[PathBuf]) -> Vec<(PathBuf, SystemTime)> {
    roots
        .iter()
        .chain(directories)
        .filter_map(|path| {
            let modified = fs::metadata(path).ok()?.modified().ok()?;
            Some((path.clone(), modified))
        })
        .collect()
}

/// QQ 音乐记录的缓存根目录，按可靠性排列并去重。
fn cache_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(key) = CURRENT_USER.open(QQ_LOG_CONFIG) {
        if let Ok(value) = key.get_string(CACHE_ROOT_VALUE) {
            push_unique_root(&mut roots, &value);
        }
        if let Ok(value) = key.get_string(WEBKIT_CACHE_VALUE) {
            push_unique_parent(&mut roots, &value);
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let path = PathBuf::from(appdata).join(WEBKIT_INI);
        if let Ok(text) = fs::read_to_string(path)
            && let Some(value) = ini_webkit_cache_path(&text)
        {
            push_unique_parent(&mut roots, value);
        }
    }
    roots
}

fn path_from_value(value: &str) -> Option<PathBuf> {
    let value = value.trim().trim_matches('"').trim_end_matches(['\\', '/']);
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

fn push_unique_root(roots: &mut Vec<PathBuf>, value: &str) {
    if let Some(path) = path_from_value(value)
        && !roots.contains(&path)
    {
        roots.push(path);
    }
}

fn push_unique_parent(roots: &mut Vec<PathBuf>, value: &str) {
    if let Some(path) = path_from_value(value)
        && let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
    {
        let parent = parent.to_path_buf();
        if !roots.contains(&parent) {
            roots.push(parent);
        }
    }
}

/// `WebkitCachePath.ini` 的 `[WebkitCache] Path=...` 位于缓存根目录下的
/// `WebkitCache` 子目录，取父目录即可得到当前缓存根目录。
fn ini_webkit_cache_path(text: &str) -> Option<&str> {
    let mut in_section = false;
    for raw in text.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            in_section = name.trim().eq_ignore_ascii_case("WebkitCache");
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("Path")
        {
            let value = value.trim().trim_matches('"');
            return (!value.is_empty()).then_some(value);
        }
    }
    None
}

fn lyric_directories(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        for name in LYRIC_DIRECTORIES {
            let path = root.join(name);
            if path.is_dir() {
                push_unique_dir(&mut directories, path);
            }
        }
        // 不遍历缓存中的 Temp、WebkitCache 等大目录，只检查根目录下一层。
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let lower = name.to_string_lossy().to_lowercase();
                if lower.contains("lyric") && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    push_unique_dir(&mut directories, entry.path());
                }
            }
        }
    }
    // 也兼容用户直接把缓存根目录指向歌词目录。
    for root in roots {
        if root.is_dir() {
            push_unique_dir(&mut directories, root.clone());
        }
    }
    directories
}

fn push_unique_dir(directories: &mut Vec<PathBuf>, path: PathBuf) {
    if !directories.contains(&path) {
        directories.push(path);
    }
}

fn read_limited(path: &Path) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    if size == 0 || size > MAX_ENCRYPTED_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(MAX_ENCRYPTED_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (!bytes.is_empty() && bytes.len() <= MAX_ENCRYPTED_BYTES).then_some(bytes)
}

/// QQ 音乐缓存命名为 `歌手 - 歌名 - 时长秒数 - 专辑_qm.qrc`。
///
/// 歌名和专辑本身都可能包含 ` - `，因此所有可能的时长分隔位置都会尝试，
/// 再由曲目元数据判断哪一种是真正的文件名结构。
fn parse_lyrics_file_name(file_name: &str) -> Vec<LyricsFile> {
    let mut files = Vec::new();
    let bytes = file_name.as_bytes();
    if bytes.len() < LYRICS_SUFFIX.len()
        || !bytes[bytes.len() - LYRICS_SUFFIX.len()..]
            .eq_ignore_ascii_case(LYRICS_SUFFIX.as_bytes())
    {
        return files;
    }
    let stem = &file_name[..file_name.len() - LYRICS_SUFFIX.len()];
    let parts: Vec<&str> = stem.split(" - ").collect();
    if parts.len() < 4 {
        return files;
    }
    let artist = parts[0].trim();
    if artist.is_empty() {
        return files;
    }
    for index in 2..parts.len() - 1 {
        let Ok(seconds) = parts[index].trim().parse::<u64>() else {
            continue;
        };
        let Some(duration_ms) = seconds
            .checked_mul(1000)
            .filter(|ms| (1..=MAX_DURATION_MS).contains(ms))
        else {
            continue;
        };
        let title = parts[1..index].join(" - ");
        let album = parts[index + 1..].join(" - ");
        if title.trim().is_empty() || album.trim().is_empty() {
            continue;
        }
        files.push(LyricsFile {
            title,
            artist: artist.to_owned(),
            album,
            duration_ms,
        });
    }
    files
}

struct QueryText {
    plain: String,
    safe: String,
    safe_trimmed: String,
}

impl QueryText {
    fn new(value: &str) -> Self {
        let plain = text_key(value);
        let safe = text_key(&safe_component(&plain));
        let safe_trimmed = safe.trim_end_matches([' ', '.']).to_owned();
        Self {
            plain,
            safe,
            safe_trimmed,
        }
    }

    fn matches(&self, cached: &str) -> bool {
        !self.plain.is_empty()
            && (cached == self.plain || cached == self.safe || cached == self.safe_trimmed)
    }
}

fn text_key(value: &str) -> String {
    value
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// 会话里的歌名可能包含 Windows 文件名不允许的字符，QQ 音乐写入缓存时会替换成 `_`。
fn safe_component(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                )
            {
                '_'
            } else {
                character
            }
        })
        .collect()
}

fn artist_key(value: &str) -> String {
    let safe = safe_component(value);
    let separated: String = safe
        .chars()
        .map(|character| {
            if character.is_whitespace()
                || matches!(
                    character,
                    '/' | '／'
                        | '\\'
                        | '_'
                        | '、'
                        | ','
                        | '，'
                        | '&'
                        | '＆'
                        | ';'
                        | '；'
                        | '|'
                        | '｜'
                )
            {
                ' '
            } else {
                character
            }
        })
        .collect();
    text_key(&separated)
}

fn decrypt_qrc(encrypted: &[u8]) -> Result<String, QrcError> {
    if encrypted.is_empty() {
        return Err(QrcError::Empty);
    }
    if encrypted.len() > MAX_ENCRYPTED_BYTES {
        return Err(QrcError::TooLarge);
    }
    let decoded = decode_qmc_mask(encrypted);
    let newline = decoded
        .iter()
        .position(|byte| *byte == b'\n')
        .ok_or(QrcError::MissingHeader)?;
    let header = std::str::from_utf8(&decoded[..newline]).map_err(|_| QrcError::InvalidHeader)?;
    let value = header
        .trim()
        .strip_prefix("[offset:")
        .and_then(|value| value.strip_suffix(']'))
        .ok_or(QrcError::InvalidHeader)?;
    value.parse::<i32>().map_err(|_| QrcError::InvalidHeader)?;
    let encrypted_hex = hex_encode(&decoded[newline + 1..]);
    drop(decoded);
    lyrics_crypto::decrypter::qrc::decrypter::decrypt_lyrics(&encrypted_hex)
        .ok_or(QrcError::DecryptionFailed)
}

fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        encoded.push(DIGITS[(byte >> 4) as usize] as char);
        encoded.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    encoded
}

/// QQ 音乐 QMC1 静态掩码；每个 8 KiB 边界跳过对应掩码字节。
fn decode_qmc_mask(bytes: &[u8]) -> Vec<u8> {
    const SEED: [[u8; 7]; 8] = [
        [0x4a, 0xd6, 0xca, 0x90, 0x67, 0xf7, 0x52],
        [0x5e, 0x95, 0x23, 0x9f, 0x13, 0x11, 0x7e],
        [0x47, 0x74, 0x3d, 0x90, 0xaa, 0x3f, 0x51],
        [0xc6, 0x09, 0xd5, 0x9f, 0xfa, 0x66, 0xf9],
        [0xf3, 0xd6, 0xa1, 0x90, 0xa0, 0xf7, 0xf0],
        [0x1d, 0x95, 0xde, 0x9f, 0x84, 0x11, 0xf4],
        [0x0e, 0x74, 0xbb, 0x90, 0xbc, 0x3f, 0x92],
        [0x00, 0x09, 0x5b, 0x9f, 0x62, 0x66, 0xa1],
    ];
    let mut x = -1_i32;
    let mut y = 8_i32;
    let mut direction = 1_i32;
    let mut mask_index = -1_i32;
    bytes
        .iter()
        .map(|byte| {
            let mask = loop {
                mask_index += 1;
                let current = if x < 0 {
                    direction = 1;
                    y = (8 - y) % 8;
                    0xc3
                } else if x > 6 {
                    direction = -1;
                    y = 7 - y;
                    0xd8
                } else {
                    SEED[y as usize][x as usize]
                };
                x += direction;
                if mask_index != 0x8000 && !(mask_index > 0x8000 && (mask_index + 1) % 0x8000 == 0)
                {
                    break current;
                }
            };
            byte ^ mask
        })
        .collect()
}

#[derive(Debug)]
struct RawSyllable {
    text: String,
    start: u64,
    end: u64,
}

#[derive(Debug)]
struct RawLine {
    start: u64,
    end: u64,
    text: String,
    syllables: Vec<RawSyllable>,
}

fn parse_plaintext(plaintext: &str, duration_ms: u64) -> Result<Sheet, QrcError> {
    let sanitized = plaintext.trim_end_matches(['\r', '\n']);
    if sanitized.trim().is_empty() {
        return Err(QrcError::NoLyrics);
    }

    let lines = parse_qrc_lines(sanitized);
    if lines.is_empty() {
        // 少数 `.qrc` 缓存解密后是普通 LRC，没有逐字时间；仍按行显示。
        return parse_lrc(sanitized, duration_ms);
    }

    let credit_line_count = lines
        .iter()
        .take_while(|line| looks_like_credit(line))
        .count();
    let mut sheet_lines = Vec::new();
    for raw in lines.into_iter().skip(credit_line_count) {
        let RawLine {
            start,
            end,
            text,
            syllables,
        } = raw;
        if start >= end
            || end > duration_ms.saturating_add(2000)
            || text.trim().is_empty()
            || text.len() > 1024
        {
            continue;
        }
        let words = words(&syllables, start, end).unwrap_or_default();
        sheet_lines.push(Line {
            start,
            end,
            text,
            translation: None,
            words,
        });
    }
    if sheet_lines.is_empty() {
        return Err(QrcError::NoLyrics);
    }
    sheet_lines.sort_by_key(|line| line.start);
    Ok(Sheet {
        duration_ms,
        lines: sheet_lines,
    })
}

fn bracket_attribute(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    let inner = line.strip_prefix('[')?.strip_suffix(']')?;
    let (key, value) = inner.split_once(':')?;
    Some((key.trim(), value.trim()))
}

fn qrc_timing(input: &str) -> Option<(i32, i32, usize)> {
    let bytes = input.as_bytes();
    let mut index = 0;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if index == 0 || index >= bytes.len() || bytes[index] != b',' {
        return None;
    }
    let start = input[..index].parse::<i32>().ok()?;
    index += 1;
    let duration_start = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if index == duration_start || index >= bytes.len() || bytes[index] != b')' {
        return None;
    }
    let duration = input[duration_start..index].parse::<i32>().ok()?;
    Some((start, duration, index + 1))
}

fn parse_qrc_lines(plaintext: &str) -> Vec<RawLine> {
    let mut source = plaintext.trim().lines().peekable();
    let mut offset = 0_i32;
    // 与逐字格式保持一致：只提取输入开头连续的 `[key:value]` 属性行。
    while let Some(line) = source.peek() {
        let Some((key, value)) = bracket_attribute(line) else {
            break;
        };
        if key.eq_ignore_ascii_case("offset")
            && let Ok(value) = value.parse::<i32>()
        {
            offset = value;
        }
        source.next();
    }

    let mut lines = Vec::new();
    for line in source {
        // XML 包装中的属性行也会经过这里，没有 `]` 时按整行处理。
        let body = line.find(']').map_or(line, |end| &line[end + 1..]);
        let mut syllables = Vec::new();
        let mut cursor = 0;
        let mut search = 0;
        while let Some(relative) = body[search..].find('(') {
            let open = search + relative;
            let Some((start, duration, consumed)) = qrc_timing(&body[open + 1..]) else {
                search = open + 1;
                continue;
            };
            let raw_start = i64::from(start);
            let start = raw_start - i64::from(offset);
            let end = raw_start
                .checked_add(i64::from(duration))
                .unwrap_or(i64::MAX)
                - i64::from(offset);
            if start < 0 || end < start {
                syllables.clear();
                break;
            }
            syllables.push(RawSyllable {
                text: body[cursor..open].to_owned(),
                start: start as u64,
                end: end as u64,
            });
            cursor = open + 1 + consumed;
            search = cursor;
        }
        if syllables.is_empty() {
            continue;
        }
        let text: String = syllables
            .iter()
            .map(|syllable| syllable.text.as_str())
            .collect();
        let start = syllables[0].start;
        let end = syllables
            .iter()
            .map(|syllable| syllable.end)
            .max()
            .unwrap_or(start);
        lines.push(RawLine {
            start,
            end,
            text,
            syllables,
        });
    }
    lines
}

fn parse_lrc(plaintext: &str, duration_ms: u64) -> Result<Sheet, QrcError> {
    let mut entries: Vec<(u64, String)> = Vec::new();
    let mut offset = 0_i64;
    for line in plaintext.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("[offset:")
            && let Some(end) = rest.find(']')
            && let Ok(value) = rest[..end].trim().parse::<i64>()
        {
            offset = value;
        }
    }
    for raw in plaintext.lines() {
        let mut rest = raw.trim();
        let mut starts = Vec::new();
        while let Some(after) = rest.strip_prefix('[') {
            let Some(end) = after.find(']') else {
                break;
            };
            let Some(start) = lrc_timestamp(&after[..end]) else {
                break;
            };
            starts.push(start);
            rest = &after[end + 1..];
        }
        if starts.is_empty() {
            continue;
        }
        let text = rest.trim();
        if text.is_empty() || text.len() > 1024 {
            continue;
        }
        for start in starts {
            let Ok(start) = u64::try_from(start - offset) else {
                continue;
            };
            if start >= duration_ms {
                continue;
            }
            entries.push((start, text.to_owned()));
        }
    }
    if entries.is_empty() {
        return Err(QrcError::NoLyrics);
    }
    entries.sort_by_key(|(start, _)| *start);
    let mut lines = Vec::with_capacity(entries.len());
    for index in 0..entries.len() {
        let (start, ref text) = entries[index];
        let end = entries[index + 1..]
            .iter()
            .find_map(|(next, _)| (*next > start).then_some(*next))
            .unwrap_or(duration_ms);
        if end <= start {
            continue;
        }
        lines.push(Line {
            start,
            end,
            text: text.clone(),
            translation: None,
            words: Vec::new(),
        });
    }
    if lines.is_empty() {
        return Err(QrcError::NoLyrics);
    }
    Ok(Sheet { duration_ms, lines })
}

fn lrc_timestamp(tag: &str) -> Option<i64> {
    let mut parts = tag.split([':', '.']);
    let minutes = parts.next()?.trim().parse::<u64>().ok()?;
    let seconds = parts.next()?.trim().parse::<u64>().ok()?;
    let fraction = parts.next();
    if parts.next().is_some() {
        return None;
    }
    let millis = if let Some(fraction) = fraction {
        let fraction = fraction.trim();
        if fraction.is_empty()
            || fraction.len() > 3
            || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        fraction.parse::<u64>().ok()? * 10_u64.pow(3 - fraction.len() as u32)
    } else {
        0
    };
    let total = minutes
        .checked_mul(60)?
        .checked_add(seconds)?
        .checked_mul(1000)?
        .checked_add(millis)?;
    i64::try_from(total).ok()
}

fn looks_like_credit(line: &RawLine) -> bool {
    if line.start >= CREDIT_PREFIX_WINDOW_MS || line.syllables.is_empty() {
        return false;
    }
    let mut durations: Vec<u64> = line
        .syllables
        .iter()
        .map(|syllable| syllable.end.saturating_sub(syllable.start))
        .collect();
    durations.sort_unstable();
    let middle = durations.len() / 2;
    let median = if durations.len().is_multiple_of(2) {
        durations[middle - 1].saturating_add(durations[middle]) / 2
    } else {
        durations[middle]
    };
    median <= CREDIT_MAX_MEDIAN_SYLLABLE_MS
}

// 缺失或不可靠的逐字数据只降级当前行，避免错误切分 Unicode 字符或除以零。
fn words(syllables: &[RawSyllable], start: u64, end: u64) -> Option<Vec<Word>> {
    let mut words = Vec::with_capacity(syllables.len());
    let mut position = 0;
    let mut last = start;
    for syllable in syllables {
        position += syllable.text.len();
        // 空格和部分标点使用零时长音节，不需要单独高亮，但不能因此让整行
        // 降级。随后一个字的 end_byte 会包含这些间隔，句尾的间隔归到最后一个字。
        if syllable.text.is_empty() || syllable.end <= syllable.start {
            continue;
        }
        if last.saturating_sub(syllable.start) > 1 || syllable.end > end {
            return None;
        }
        let word_start = syllable.start.max(last);
        if syllable.end <= word_start {
            return None;
        }
        words.push(Word {
            start: word_start,
            end: syllable.end,
            end_byte: position,
        });
        last = syllable.end;
    }
    let last_word = words.last_mut()?;
    last_word.end_byte = position;
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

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
            include_bytes!("fixtures/synthetic_qm.qrc"),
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
            include_bytes!("fixtures/synthetic_qm.qrc"),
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
            include_bytes!("fixtures/synthetic_qm.qrc"),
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
            include_bytes!("fixtures/synthetic_qm.qrc"),
        )
        .unwrap();
        let sheet = index
            .load("Test Song", "Tester", "Fixture", Some(30_000))
            .unwrap();
        assert_eq!(sheet.duration_ms, 30_000);
    }

    #[test]
    fn falls_back_to_line_level_lrc_with_inferred_end_times() {
        let plaintext = "[ti:Test]\n[00:00:00]纯音乐，请您欣赏\n[00:05.31]第一句\n[00:10.00]\n[00:12.50]第二句\n";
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
}
