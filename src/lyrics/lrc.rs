//! 解析已由各播放器读取的 LRC 文本，只处理时间标签、分组和行结束时间。
use super::{Line, Sheet};

#[derive(Debug)]
pub(crate) enum Error {
    TooLarge,
    NoLyrics,
}

pub(crate) fn parse(plaintext: &str, duration_ms: u64) -> Result<Sheet, Error> {
    const MAX_ENTRIES: usize = 32768;
    const MAX_TEXT: usize = 4 * 1024 * 1024;
    let mut entries: Vec<(u64, &str)> = Vec::new();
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
    let mut starts = Vec::new();
    for raw in plaintext.lines() {
        let mut rest = raw.trim();
        starts.clear();
        while let Some(after) = rest.strip_prefix('[') {
            let Some(end) = after.find(']') else {
                break;
            };
            let Some(start) = lrc_timestamp(&after[..end]) else {
                break;
            };
            if starts.len() >= MAX_ENTRIES {
                return Err(Error::TooLarge);
            }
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
        for &start in &starts {
            let Some(start) = start
                .checked_sub(offset)
                .and_then(|v| u64::try_from(v).ok())
            else {
                continue;
            };
            if start >= duration_ms {
                continue;
            }
            if entries.len() >= MAX_ENTRIES {
                return Err(Error::TooLarge);
            }
            entries.push((start, text));
        }
    }
    if entries.is_empty() {
        return Err(Error::NoLyrics);
    }
    entries.sort_by_key(|(start, _)| *start);
    // 同一时间可以有译文。只去掉完全重复的文本，并给整组共用下一时间点。
    let mut lines = Vec::new();
    let mut total = 0;
    let mut seen = std::collections::HashSet::new();
    let mut groups = entries.chunk_by(|a, b| a.0 == b.0).peekable();
    while let Some(group) = groups.next() {
        let end = groups.peek().map_or(duration_ms, |next| next[0].0);
        seen.clear();
        for &(start, text) in group {
            if group.len() > 1 && !seen.insert(text) {
                continue;
            }
            total += text.len();
            if total > MAX_TEXT {
                return Err(Error::TooLarge);
            }
            lines.push(Line {
                start,
                end,
                text: text.to_owned(),
                translation: None,
                words: Vec::new(),
            });
        }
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

#[cfg(test)]
#[path = "../../tests/unit/lyrics.lrc.rs"]
mod tests;
