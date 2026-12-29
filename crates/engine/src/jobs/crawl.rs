//! Resumable header-crawl ingestion from NNTP `OVER`/`XOVER` into `SqliteCatalog`.

use super::date_search::{self, DateSearch, Edge};
use super::header_text::decode_header_text;
use crate::catalog::{
    CrawlCandidate, Found, IngestCounts, MAX_INGEST_BATCH, NUMBERING_CONFLICT, SqliteCatalog,
};
use crate::nntp::{
    Client, Error as NntpError, OverviewRow, OverviewUnresolvedStats, Pool, ReservedSlot,
};
use bindiggity_contracts::{
    ContentType, ContractError, EpochId, FailureClass, GroupId, ProviderEndpointId,
    ScopedArticleNumber,
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

pub const DEFAULT_INITIAL_CRAWL_WINDOW: u64 = 50_000;
/// Largest crawl that starts without the user confirming its size: a few
/// gigabytes of catalog, and hours of work with a slow provider.
pub const UNCONFIRMED_CRAWL_LIMIT: u64 = 10_000_000;
/// Assumed for the time estimate until a crawl from the provider was measured.
/// On the slow side of what live crawls reached.
const DEFAULT_HEADERS_PER_SECOND: u64 = 1_000;
/// Smaller crawls say little about a provider's speed.
const MEASURED_HEADERS: u64 = 20_000;
/// Rough catalog growth, for estimates shown before a crawl starts. Measured with
/// `bench_unlimited`, between 392 and 426 up to 100 million synthetic headers.
const CATALOG_BYTES_PER_HEADER: u64 = 400;
const LEASE_TTL_SECS: i64 = 600;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrawlDirection {
    #[default]
    Forward,
    Backward,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CrawlOptions {
    /// Read only the newest N articles. Without it, and without `catch_up`, a
    /// forward crawl covers the whole group.
    pub initial_window: Option<u64>,
    /// Start just after the newest article on record, leaving older gaps to
    /// backward and explicit crawls. `initial_window` then applies only to a
    /// group with nothing on record.
    pub catch_up: bool,
    /// Read at most this many articles while catching up, oldest first. The next
    /// crawl continues from there. A backlog over [`UNCONFIRMED_CRAWL_LIMIT`]
    /// would never reach new posts that way, so it falls back to `initial_window`.
    pub max_articles: Option<u64>,
    /// After the new articles, spend what is left of `max_articles` on older ones that are
    /// not on record, newest first. A group is covered by repeating this.
    pub then_older: bool,
    /// Where `then_older` stops: articles posted before this would not be kept.
    pub oldest_utc: Option<i64>,
    /// Refuse to start when the plan holds more articles than this.
    pub refuse_above: Option<u64>,
    pub direction: CrawlDirection,
    pub range_start: Option<u64>,
    pub range_end: Option<u64>,
    /// Read articles posted from here on, in Unix seconds. With `until_utc` this
    /// becomes an article range once the provider has been asked for dates.
    pub since_utc: Option<i64>,
    /// Read articles posted before this, in Unix seconds.
    pub until_utc: Option<i64>,
    /// Stop once the catalog holds this many bytes.
    pub stop_at_catalog_bytes: Option<u64>,
    pub backfill_count: Option<u64>,
    pub max_fetch_workers: Option<usize>,
    /// Let requests grow beyond the given chunk size while the provider answers
    /// them quickly. Many providers take about as long for one header as for
    /// thousands, so small requests waste most of a connection's time.
    pub grow_requests: bool,
    /// Read articles on record again, to find what is missing. `range_start`, `range_end`,
    /// `initial_window` and the dates choose which; the default is all of them. Numbers whose
    /// posts were removed from the catalog stay out.
    pub recrawl: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CrawlProgress {
    pub done: u64,
    pub total: u64,
    pub scanned_articles: usize,
    pub inserted: usize,
    pub high_water: Option<u64>,
    pub found: Found,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct CrawlSummary {
    pub scanned_articles: usize,
    pub inserted: usize,
    pub ignored: usize,
    pub unresolved: usize,
    pub unresolved_stats: OverviewUnresolvedStats,
    pub high_water: Option<u64>,
    pub found: Found,
    /// How far a crawl with `then_older` has read the group.
    pub read_back: Option<ReadBack>,
}

/// Where reading older articles stands.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reached {
    #[default]
    More,
    /// Everything the provider offers is on record.
    Start,
    /// Older posts are past the time that posts are kept.
    KeepLimit,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReadBack {
    pub reached: Reached,
    /// Article numbers on record, out of `articles` that the provider offers.
    pub covered: u64,
    pub articles: u64,
    /// Typical date of the oldest articles read by the last crawl that read older ones.
    pub oldest_post_utc: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSubject {
    pub filename: Option<String>,
    pub part_number: u32,
    pub total_parts: u32,
    pub base_subject: String,
    pub content_type: ContentType,
    /// Numbered `(0/n)`: the text that introduces a posting, not a part of it.
    pub part_zero: bool,
    /// The part number stands between the quoted filename and `yEnc`, where earlier
    /// versions did not look for it.
    pub part_before_yenc: bool,
    /// Carries a part counter such as `(1/12)`.
    pub counted: bool,
}

/// Overview size, headers included, under which a post may be just text.
const TEXT_POST_BYTES: u64 = 8 * 1024;
/// The same for an NZB file, which is often this small. Replies that only quote one stay under it.
const NZB_TEXT_POST_BYTES: u64 = 4 * 1024;
/// Overview size under which there is no room for a JPEG picture or a video next
/// to the article's own headers. PNG and GIF files can be this small.
const NO_ROOM_BYTES: u64 = 1536;

/// Whether this is most likely a reply or an introduction that only mentions a
/// file. Replies copy the subject, filename and counter of the post they answer.
/// Real files are posted under `Re:` subjects too, so size decides, and the last
/// part of a multipart file may be small. Posting software adds a counter, so a
/// tiny post without one that names a picture is text as well.
fn is_text_post(subject: &str, parsed: &ParsedSubject, bytes: Option<u64>) -> bool {
    let reply = subject
        .trim_start()
        .split_once(':')
        .is_some_and(|(tag, _)| {
            ["re", "aw", "sv", "antw"]
                .iter()
                .any(|known| tag.trim_end().eq_ignore_ascii_case(known))
        });
    let ext = parsed.filename.as_deref().and_then(|f| f.rsplit_once('.'));
    let needs_room = parsed.content_type == ContentType::Videos
        || ext.is_some_and(|(_, e)| {
            ["jpg", "jpeg", "jpe", "jfif"]
                .iter()
                .any(|j| e.eq_ignore_ascii_case(j))
        });
    if !parsed.counted && needs_room && bytes.is_some_and(|n| n < NO_ROOM_BYTES) {
        return true;
    }
    let last_of_many = parsed.total_parts > 1 && parsed.part_number == parsed.total_parts;
    let text_bytes = if parsed.content_type == ContentType::Nzb {
        NZB_TEXT_POST_BYTES
    } else {
        TEXT_POST_BYTES
    };
    bytes.is_some_and(|n| n < text_bytes) && (parsed.part_zero || reply && !last_of_many)
}

/// `name` and `7z` of `name.7z.001`, for the archives that are cut into numbered pieces this way.
pub(crate) fn split_archive(filename: &str) -> Option<(&str, &'static str)> {
    let (archive, number) = filename.rsplit_once('.')?;
    let (stem, format) = archive.rsplit_once('.')?;
    let format = ["7z", "zip"]
        .into_iter()
        .find(|known| format.eq_ignore_ascii_case(known))?;
    (number.len() >= 3 && number.bytes().all(|b| b.is_ascii_digit())).then_some((stem, format))
}

pub(crate) fn classify_extension(filename: Option<&str>) -> ContentType {
    let Some(ext) = filename
        .and_then(|f| std::path::Path::new(f).extension()?.to_str())
        .map(str::to_ascii_lowercase)
    else {
        return ContentType::Unidentified;
    };
    match ext.as_str() {
        "jpg" | "jpeg" | "jpe" | "jfif" | "png" | "webp" | "gif" | "bmp" | "tif" | "tiff" => {
            ContentType::Photos
        }
        // The formats that the media worker can read.
        "mkv" | "mp4" | "avi" | "mov" | "webm" | "wmv" | "m4v" | "ts" | "m2ts" | "mts" | "flv"
        | "f4v" | "mpg" | "mpeg" | "vob" | "asf" | "ogv" | "3gp" | "divx" | "rm" | "rmvb" => {
            ContentType::Videos
        }
        "rar" | "zip" | "7z" | "tar" | "gz" | "par2" => ContentType::Archives,
        "nzb" => ContentType::Nzb,
        // Old-style RAR and split ZIP volumes: .r00, .s00, .z01.
        _ if ext.len() == 3
            && ext.starts_with(['r', 's', 'z'])
            && ext.bytes().skip(1).all(|b| b.is_ascii_digit()) =>
        {
            ContentType::Archives
        }
        _ if filename.and_then(split_archive).is_some() => ContentType::Archives,
        _ => ContentType::Unidentified,
    }
}

fn is_known_binary_ext(token: &str) -> bool {
    !matches!(classify_extension(Some(token)), ContentType::Unidentified)
        || token.rsplit_once('.').is_some_and(|(_, ext)| {
            ext.eq_ignore_ascii_case("bin") || ext.eq_ignore_ascii_case("dat")
        })
}

/// The `.nzb` file that a subject names in another way than in straight quotes or as a word of its
/// own, such as `(name.nzb)` or `name.nzb_yEnc`. `name.nzb.gz` is a file of another type.
fn nzb_in_text(subject: &str) -> Option<String> {
    const PAIRS: [(&str, &str); 10] = [
        ("\"", "\""),
        ("\u{201c}", "\u{201d}"),
        ("\u{201e}", "\u{201c}"),
        ("\u{ab}", "\u{bb}"),
        ("&quot;", "&quot;"),
        ("`", "`"),
        ("(", ")"),
        ("[", "]"),
        ("<", ">"),
        ("{", "}"),
    ];
    let lower = subject.to_ascii_lowercase();
    lower.match_indices(".nzb").find_map(|(at, ext)| {
        let (before, rest) = (&subject[..at], &subject[at + ext.len()..]);
        let mut next = rest.chars();
        let ends = match next.next() {
            Some('.') => !next.next().is_some_and(char::is_alphanumeric),
            other => !other.is_some_and(char::is_alphanumeric),
        };
        let enclosed = PAIRS.iter().find_map(|(open, close)| {
            rest.trim_start().strip_prefix(close)?;
            Some(before.rfind(open)? + open.len())
        });
        let start = enclosed.unwrap_or_else(|| {
            let word = before.rfind(char::is_whitespace).map_or(0, |i| i + 1);
            word + before[word..].find(char::is_alphanumeric).unwrap_or(0)
        });
        let name = subject[start..at + ext.len()].trim();
        let named = name[..name.len() - ext.len()].contains(char::is_alphanumeric);
        (ends && named).then(|| name.to_owned())
    })
}

/// Whether the whole name of the posted file is `.nzb`, as in `".nzb" yEnc (1/1)`. That says
/// nothing about which file it is, so the file has no name and is known by its subject.
fn is_nameless_nzb(subject: &str, counted: bool) -> bool {
    let subject = subject.to_ascii_lowercase();
    let mut words = subject.split_whitespace();
    counted && (subject.contains("\".nzb\"") || words.next() == Some(".nzb"))
}

/// The last quoted text before `yEnc`, which by convention is the filename, whatever its type.
fn quoted_before_yenc(subject: &str) -> Option<(String, usize)> {
    let before = &subject[..find_yenc(subject)?.start];
    let close = before.rfind('"')?;
    let name = before[before[..close].rfind('"')? + 1..close].trim();
    let (stem, ext) = name.rsplit_once('.')?;
    let plausible = !stem.is_empty()
        && (1..=10).contains(&ext.len())
        && ext.bytes().all(|b| b.is_ascii_alphanumeric());
    // `"Some.Title" photo.jpg yEnc` quotes the title instead.
    let named_later = before[close + 1..]
        .split_whitespace()
        .any(is_known_binary_ext);
    (plausible && !named_later).then(|| (name.to_owned(), close + 1))
}

fn parse_counter(token: &str, open: char, close: char) -> Option<(u32, u32)> {
    let inner = token.strip_prefix(open)?.strip_suffix(close)?;
    let (p, n) = inner.split_once('/')?;
    let part: u32 = p.parse().ok()?;
    let total: u32 = n.parse().ok()?;
    (part >= 1 && total >= part).then_some((part, total))
}

/// Byte range and value of the yEnc part marker, if the subject carries one.
///
/// The convention is `[comment] "filename" yEnc (part/total) [size]`, so the part
/// marker is the last `(n/m)` that follows the filename and the `yEnc` keyword.
/// `[n/m]`, and any `(n/m)` before the filename, count files in a posting. If nothing
/// follows the keyword, `find_early_part_marker` looks before it.
/// Without any `(n/m)` marker two bracket forms count as parts: directly after
/// `yEnc`, and, in older posts without the keyword, closing the subject right
/// after the filename (`photo.jpg [1/2]`).
fn find_part_marker(subject: &str, after: usize) -> Option<(std::ops::Range<usize>, (u32, u32))> {
    let counter_at = |start: usize, open: char, close: char| {
        let end = start + subject[start..].find(close)? + 1;
        Some((
            start..end,
            parse_counter(&subject[start..end], open, close)?,
        ))
    };
    if let Some(found) = subject[after..]
        .rmatch_indices('(')
        .find_map(|(i, _)| counter_at(after + i, '(', ')'))
    {
        return Some(found);
    }
    let Some(yenc) = find_yenc(subject).map(|y| y.end) else {
        let start = subject.rfind('[')?;
        let name = subject[..start].trim_end().trim_end_matches(['"', '\'']);
        let name = name.rsplit(char::is_whitespace).next().unwrap_or(name);
        return counter_at(start, '[', ']').filter(|(range, _)| {
            subject[range.end..].trim().is_empty() && is_known_binary_ext(name)
        });
    };
    let rest = &subject[yenc..];
    let start = yenc + (rest.len() - rest.trim_start().len());
    counter_at(start, '[', ']')
}

/// The `(part/total)` directly after the quoted filename, which ends at `name_end`, when
/// `yEnc` only follows later: `"film.mp4" (3/3475) yEnc`.
fn find_early_part_marker(
    subject: &str,
    name_end: usize,
) -> Option<(std::ops::Range<usize>, (u32, u32))> {
    let between = subject.get(name_end..find_yenc(subject)?.start)?;
    let start = name_end + (between.len() - between.trim_start().len());
    let end = start + between.trim_start().find(')')? + 1;
    Some((start..end, parse_counter(&subject[start..end], '(', ')')?))
}

/// Where the last quoted text before `yEnc` ends, if the size of the whole file follows the
/// keyword: `"a1a2a3" (3/3475) yEnc 739169567 Bytes`. Without an extension the quoted text may
/// be the title of several files, but the size in the subject then keeps those apart.
fn end_of_sized_name(subject: &str) -> Option<usize> {
    let yenc = find_yenc(subject)?;
    let mut after = subject[yenc.end..].split_whitespace();
    let sized = after.next()?.parse::<u64>().is_ok_and(|n| n > 0)
        && after.next()?.eq_ignore_ascii_case("bytes");
    let close = subject[..yenc.start].rfind('"')?;
    let open = subject[..close].rfind('"')?;
    (sized && !subject[open + 1..close].trim().is_empty()).then_some(close + 1)
}

/// The last standalone `yEnc` keyword.
fn find_yenc(subject: &str) -> Option<std::ops::Range<usize>> {
    let bytes = subject.as_bytes();
    (0..bytes.len().saturating_sub(3)).rev().find_map(|i| {
        let boundary = |b: Option<&u8>| b.is_none_or(|b| !b.is_ascii_alphanumeric() && *b < 0x80);
        (bytes[i..i + 4].eq_ignore_ascii_case(b"yenc")
            && boundary(i.checked_sub(1).map(|p| &bytes[p]))
            && boundary(bytes.get(i + 4)))
        .then_some(i..i + 4)
    })
}

pub fn parse_binary_subject(subject: &str) -> ParsedSubject {
    let mut filename: Option<String> = None;
    let mut name_end = 0;
    if let Some(first_q) = subject.find('"')
        && let Some(rel_end) = subject[first_q + 1..].find('"')
    {
        let quoted = subject[first_q + 1..first_q + 1 + rel_end].trim();
        if is_known_binary_ext(quoted) {
            filename = Some(quoted.to_string());
            name_end = first_q + rel_end + 2;
        }
    }
    // An .nzb file may be posted under the subject of the file that it leads to. Then its own name
    // comes last.
    let is_nzb = |name: &str| classify_extension(Some(name)) == ContentType::Nzb;
    if let Some((name, end)) = quoted_before_yenc(subject)
        && (filename.is_none() || is_nzb(&name))
    {
        filename = Some(name);
        name_end = end;
    }

    // With a yEnc keyword, an earlier (n/m) is a file index even without quotes.
    let after = find_yenc(subject).map_or(name_end, |y| y.end.max(name_end));
    let marker = find_part_marker(subject, after);
    let part_zero = marker.is_none()
        && subject[after..].rsplit('(').any(|rest| {
            rest.split_once(')')
                .and_then(|(counter, _)| counter.split_once('/'))
                .is_some_and(|(part, total)| {
                    part.parse() == Ok(0u32) && total.parse::<u32>().is_ok()
                })
        });
    // Some posters put the parts between the quoted filename and the keyword.
    let early = if marker.is_some() {
        None
    } else if name_end > 0 {
        find_early_part_marker(subject, name_end)
    } else {
        end_of_sized_name(subject).and_then(|end| find_early_part_marker(subject, end))
    };
    let part_before_yenc = early.is_some();
    let marker = marker.or(early);
    let (part_number, total_parts) = marker.as_ref().map_or((1, 1), |(_, counts)| *counts);
    let without_marker = match &marker {
        Some((range, _)) => format!("{} {}", &subject[..range.start], &subject[range.end..]),
        None => subject.to_owned(),
    };

    let mut kept_tokens = Vec::new();
    for raw_tok in without_marker.split_whitespace() {
        let trimmed = raw_tok.trim_matches(|c| c == '"' || c == '\'' || c == ',');
        if trimmed.eq_ignore_ascii_case("yenc") {
            continue;
        }
        if filename.is_none() && is_known_binary_ext(trimmed) {
            filename = Some(trimmed.to_string());
        }
        kept_tokens.push(raw_tok);
    }

    let filename = filename.or_else(|| nzb_in_text(subject));

    let base_subject = kept_tokens.join(" ");
    let content_type = if filename.is_none() && is_nameless_nzb(subject, marker.is_some()) {
        ContentType::Nzb
    } else {
        classify_extension(filename.as_deref())
    };
    ParsedSubject {
        part_zero,
        part_before_yenc,
        counted: marker.is_some(),
        filename,
        part_number,
        total_parts,
        base_subject: if base_subject.is_empty() {
            subject.trim().to_string()
        } else {
            base_subject
        },
        content_type,
    }
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> Option<u32> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(if is_leap_year(year) { 29 } else { 28 }),
        _ => None,
    }
}

/// Howard Hinnant's civil-from-days inverse (`1970-01-01` -> `0`).
fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    let year = i128::from(year);
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i128::from(month);
    let d = i128::from(day);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe - 719_468).try_into().ok()
}

/// Parses an RFC 5322 / Usenet `Date:` header (e.g. `Sun, 13 Dec 2026 12:00:00 +0000`) into Unix UTC seconds.
pub fn parse_rfc5322_date_utc(input: &str) -> Option<i64> {
    let without_comment = if let Some(idx) = input.find('(') {
        input[..idx].trim()
    } else {
        input.trim()
    };
    let rest = if let Some((_, after_comma)) = without_comment.split_once(',') {
        after_comma.trim()
    } else {
        without_comment
    };
    let parts: Vec<&str> = rest.split_whitespace().collect();
    if parts.len() < 4 {
        return None;
    }

    let day: u32 = parts[0].parse().ok()?;
    let month: u32 = match parts[1].to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    let mut year: i64 = parts[2].parse().ok()?;
    if parts[2].len() == 2 {
        year += if year < 50 { 2000 } else { 1900 };
    }
    let max_day = days_in_month(year, month)?;
    if day < 1 || day > max_day {
        return None;
    }

    let hms: Vec<&str> = parts[3].split(':').collect();
    if hms.len() != 2 && hms.len() != 3 {
        return None;
    }
    let hour: i64 = hms[0].parse().ok()?;
    let minute: i64 = hms[1].parse().ok()?;
    let second: i64 = if hms.len() == 3 {
        hms[2].parse().ok()?
    } else {
        0
    };
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=60).contains(&second) {
        return None;
    }

    let tz_offset_secs: i64 = match parts.get(4).copied() {
        None => 0,
        Some(tz)
            if tz.eq_ignore_ascii_case("UTC")
                || tz.eq_ignore_ascii_case("GMT")
                || tz.eq_ignore_ascii_case("UT")
                || tz.eq_ignore_ascii_case("Z") =>
        {
            0
        }
        Some(tz) if tz.eq_ignore_ascii_case("EST") => -5 * 3600,
        Some(tz) if tz.eq_ignore_ascii_case("EDT") => -4 * 3600,
        Some(tz) if tz.eq_ignore_ascii_case("CST") => -6 * 3600,
        Some(tz) if tz.eq_ignore_ascii_case("CDT") => -5 * 3600,
        Some(tz) if tz.eq_ignore_ascii_case("MST") => -7 * 3600,
        Some(tz) if tz.eq_ignore_ascii_case("MDT") => -6 * 3600,
        Some(tz) if tz.eq_ignore_ascii_case("PST") => -8 * 3600,
        Some(tz) if tz.eq_ignore_ascii_case("PDT") => -7 * 3600,
        Some(tz) => {
            let (sign, digits) = if let Some(d) = tz.strip_prefix('+') {
                (1i64, d)
            } else {
                (-1i64, tz.strip_prefix('-')?)
            };
            if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let off_h: i64 = digits[..2].parse().ok()?;
            let off_m: i64 = digits[2..].parse().ok()?;
            if off_h > 23 || off_m > 59 {
                return None;
            }
            sign * (off_h * 3600 + off_m * 60)
        }
    };

    let days = days_from_civil(year, month, day)?;
    let local_secs = days
        .checked_mul(86_400)?
        .checked_add(hour * 3600 + minute * 60 + second)?;
    local_secs.checked_sub(tz_offset_secs)
}

pub(super) fn nntp_err(e: NntpError) -> ContractError {
    ContractError::Persistence(format!("NNTP crawl error ({:?}): {e}", e.failure_class()))
}

const MAX_UNRESOLVED_RETRIES_PER_RUN: usize = 8;
/// Largest request that a crawl grows to by itself. Bigger ones no longer gain
/// much and delay the hand-over of a connection.
const MAX_REQUEST: u64 = 10_000;
/// A request answered faster than this spent most of its time waiting.
const QUICK_REQUEST: Duration = Duration::from_secs(3);
/// Fewer dated posts than this say too little about how old a part of the group is.
const DATED_POSTS: usize = 20;
const SLOW_REQUEST: Duration = Duration::from_secs(15);
const HELD_RANGE_POLL: Duration = Duration::from_millis(500);

/// Reads a subject as it stands in the overview or in the catalog.
pub(crate) fn classify_subject(raw: impl AsRef<[u8]>, bytes: Option<u64>) -> ParsedSubject {
    let subject = decode_header_text(raw.as_ref());
    let mut parsed = parse_binary_subject(&subject);
    if is_text_post(&subject, &parsed, bytes) {
        parsed.content_type = ContentType::Unidentified;
    }
    parsed
}

fn parse_candidate(row: OverviewRow, now_utc: i64) -> Result<CrawlCandidate, ContractError> {
    let parsed = classify_subject(&row.subject, row.bytes);
    let date_str = String::from_utf8_lossy(&row.date);
    let post_date_utc = parse_rfc5322_date_utc(&date_str);

    let article_num = i64::try_from(row.number.article_number)
        .map_err(|_| ContractError::Persistence("article number overflow".into()))?;
    // An absurd advertised size is as useless as a missing one.
    let decl = row.bytes.and_then(|n| i64::try_from(n).ok());

    Ok(CrawlCandidate {
        message_id: Some(row.message_id),
        raw_subject: String::from_utf8_lossy(&row.subject).into_owned(),
        base_subject: parsed.base_subject,
        sender: Some(decode_header_text(&row.from)),
        post_date_utc,
        declared_bytes: decl,
        article_number: article_num,
        observed_at_utc: now_utc,
        filename: parsed.filename,
        content_type: parsed.content_type,
        part_number: i64::from(parsed.part_number),
        total_parts: parsed.total_parts,
        // Overview only reports raw article sizes; true byte ranges come from yEnc `=ypart`.
        range_start: 0,
        range_end: decl.unwrap_or(0),
    })
}

pub async fn run_header_crawl(
    catalog: &SqliteCatalog,
    pool: &Pool,
    group_name: &str,
    group_id: GroupId,
    epoch_id: EpochId,
    chunk_size: u64,
) -> Result<CrawlSummary, ContractError> {
    run_header_crawl_cancellable(
        catalog, pool, group_name, group_id, epoch_id, chunk_size, None,
    )
    .await
}

pub async fn run_header_crawl_cancellable(
    catalog: &SqliteCatalog,
    pool: &Pool,
    group_name: &str,
    group_id: GroupId,
    epoch_id: EpochId,
    chunk_size: u64,
    cancel: Option<&AtomicBool>,
) -> Result<CrawlSummary, ContractError> {
    run_header_crawl_with_progress(
        catalog,
        pool,
        group_name,
        group_id,
        epoch_id,
        chunk_size,
        cancel,
        CrawlOptions::default(),
        |_| {},
    )
    .await
}

type Range = (u64, u64);
type Subrange = (u64, u64, &'static str);

/// Split an OVER into maximal runs. An out-of-range value cannot identify a bad article.
pub fn isolate_unresolved_subranges(lo: u64, hi: u64, numbers: &[u64]) -> Vec<Subrange> {
    if numbers.is_empty() {
        return vec![(lo, hi, "processed")];
    }
    if numbers.iter().any(|n| !(lo..=hi).contains(n)) {
        return vec![(lo, hi, "unresolved")];
    }
    let mut numbers = numbers.to_vec();
    numbers.sort_unstable();
    numbers.dedup();
    let mut result = Vec::new();
    let mut start = lo;
    let mut iter = numbers.into_iter().peekable();
    while let Some(first) = iter.next() {
        if start < first {
            result.push((start, first - 1, "processed"));
        }
        let mut last = first;
        while let Some(&next) = iter.peek() {
            if last.checked_add(1) != Some(next) {
                break;
            }
            last = iter.next().unwrap();
        }
        result.push((first, last, "unresolved"));
        if last == hi {
            return result;
        }
        start = last + 1;
    }
    result.push((start, hi, "processed"));
    result
}

/// A provider's servers do not all have the newest articles yet, so a reply about
/// numbers this close to the top may lack some that arrive soon. Live, up to one
/// request in six came back empty 200,000 below the top and none 5 million below.
const NEAR_TOP: u64 = 5_000_000;
/// Ask for the missing numbers again after this long. By then the servers agree,
/// so whatever is still missing does not exist.
const RECHECK_AFTER_SECS: i64 = 30 * 60;
const MAX_RECHECKS_PER_RUN: usize = 64;
const MAX_RECHECKED_ARTICLES: u64 = 1_000_000;
/// Missing runs closer than this are asked for together.
const HOLE_DISTANCE: u64 = 500;
/// Empty replies near the top that a crawl checks at once on a new connection.
const SECOND_LOOKS: usize = 8;

/// Mark the parts of `lo..=hi` without a row as `partial`. `known` are the numbers
/// that the reply accounted for, in any order.
fn mark_missing((lo, hi): Range, subranges: Vec<Subrange>, mut known: Vec<u64>) -> Vec<Subrange> {
    known.sort_unstable();
    let mut holes: Vec<Range> = Vec::new();
    let mut next = lo;
    for number in known.into_iter().chain([hi + 1]) {
        if number > next {
            match holes.last_mut() {
                Some(last) if next - last.1 <= HOLE_DISTANCE => last.1 = number - 1,
                _ => holes.push((next, number - 1)),
            }
        }
        next = next.max(number + 1);
    }
    let mut marked = Vec::new();
    for (start, end, state) in subranges {
        let mut at = start;
        if state == "processed" {
            for &(a, b) in holes.iter().filter(|h| h.1 >= start && h.0 <= end) {
                let (a, b) = (a.max(start), b.min(end));
                if at < a {
                    marked.push((at, a - 1, state));
                }
                marked.push((a, b, "partial"));
                at = b + 1;
            }
        }
        if at <= end {
            marked.push((at, end, state));
        }
    }
    marked
}

impl Clone for CrawlSummary {
    fn clone(&self) -> Self {
        Self {
            unresolved_stats: OverviewUnresolvedStats {
                total: self.unresolved_stats.total,
                by_reason: self.unresolved_stats.by_reason.clone(),
                samples: self.unresolved_stats.samples.clone(),
            },
            ..*self
        }
    }
}

fn merge_stats(into: &mut OverviewUnresolvedStats, from: OverviewUnresolvedStats) {
    into.total += from.total;
    for (reason, count) in from.by_reason {
        *into.by_reason.entry(reason).or_default() += count;
    }
    into.samples
        .extend(from.samples.into_iter().take(16 - into.samples.len()));
}

fn stopped() -> ContractError {
    ContractError::Persistence("cancelled by user".into())
}

fn worker_error(e: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(format!("crawl worker: {e}"))
}

struct Fetched {
    range: Range,
    subranges: Vec<Subrange>,
    rows: Vec<CrawlCandidate>,
    stats: OverviewUnresolvedStats,
}

impl Fetched {
    /// Takes off the lower part, with about `most` rows. The rest stays.
    fn split_off_first(&mut self, most: usize) -> Self {
        self.rows.sort_by_key(|row| row.article_number);
        let number = |row: &CrawlCandidate| u64::try_from(row.article_number).unwrap_or_default();
        // The number of the first row that stays. One number is never in both parts.
        let cut = number(&self.rows[most]).max(self.range.0 + 1);
        let at = self.rows.partition_point(|row| number(row) < cut);
        let rest = self.rows.split_off(at);
        let mut first = Self {
            range: (self.range.0, cut - 1),
            subranges: Vec::new(),
            rows: std::mem::replace(&mut self.rows, rest),
            stats: Default::default(),
        };
        self.range.0 = cut;
        for (lo, hi, state) in std::mem::take(&mut self.subranges) {
            if lo < cut {
                first.subranges.push((lo, hi.min(cut - 1), state));
            }
            if hi >= cut {
                self.subranges.push((lo.max(cut), hi, state));
            }
        }
        first
    }
}

/// The chunks that the next write takes, with about `most` rows together.
fn next_write(chunks: &mut VecDeque<Fetched>, most: usize) -> Option<Vec<Fetched>> {
    let mut size = 0;
    let mut write = Vec::new();
    while let Some(chunk) = chunks.front_mut() {
        if size + chunk.rows.len() <= most {
            size += chunk.rows.len();
            write.extend(chunks.pop_front());
        } else {
            if write.is_empty() {
                write.push(chunk.split_off_first(most.max(1)));
            }
            break;
        }
    }
    (!write.is_empty()).then_some(write)
}

enum FetchError {
    Nntp(NntpError),
    Fatal(ContractError),
}

async fn fetch_chunk(
    client: &mut Client,
    scope: ScopedArticleNumber,
    range: Range,
    now: i64,
    stop: Arc<AtomicBool>,
) -> Result<Fetched, FetchError> {
    let (lo, hi) = range;
    const PARSE_ROWS: usize = 256;
    // overview_stream's callback is synchronous. The protocol bounds each OVER by
    // 32 MiB and (requested span + 1024) lines, so even a stalled parser fits this queue.
    let slots = ((hi - lo + 1) as usize + 1024).div_ceil(PARSE_ROWS);
    let (tx, mut rx) = mpsc::channel::<Vec<OverviewRow>>(slots);
    let parse = tokio::task::spawn_blocking(move || {
        let mut candidates = Vec::new();
        while let Some(rows) = rx.blocking_recv() {
            for row in rows {
                candidates.push(parse_candidate(row, now)?);
            }
        }
        Ok::<_, ContractError>(candidates)
    });
    let stream = client
        .overview_stream(
            ScopedArticleNumber {
                article_number: lo,
                ..scope
            },
            ScopedArticleNumber {
                article_number: hi,
                ..scope
            },
            PARSE_ROWS,
            |chunk| {
                if stop.load(Ordering::Acquire) {
                    return Err(NntpError::Interrupted);
                }
                tx.try_send(chunk.records)
                    .map_err(|_| NntpError::Interrupted)
            },
        )
        .await;
    drop(tx);
    let rows = parse
        .await
        .map_err(worker_error)
        .and_then(|rows| rows)
        .map_err(FetchError::Fatal)?;
    let stream = stream.map_err(FetchError::Nntp)?;
    // The parser validates the number before the other columns. These two
    // reasons are precisely the malformed rows without an in-range number,
    // even when duplicate article numbers or the sample cap hide individual rows.
    use crate::nntp::OverviewUnresolvedReason::{InvalidArticleNumber, OutOfRangeArticleNumber};
    let reasons = &stream.unresolved_stats.by_reason;
    let subranges = if reasons.contains_key(&InvalidArticleNumber)
        || reasons.contains_key(&OutOfRangeArticleNumber)
    {
        vec![(lo, hi, "unresolved")]
    } else {
        isolate_unresolved_subranges(lo, hi, &stream.unresolved_numbers)
    };
    Ok(Fetched {
        range,
        subranges,
        rows,
        stats: stream.unresolved_stats,
    })
}

/// Everything a fetch task needs to open its own connection.
#[derive(Clone)]
struct Source {
    pool: Pool,
    group: String,
    group_id: GroupId,
    epoch: EpochId,
    now: i64,
    stop: Arc<AtomicBool>,
    /// Numbers from here on may be missing only for the moment.
    settled_below: u64,
    /// Ranges asked for a second time. What is still missing does not exist.
    rechecks: Arc<Vec<Range>>,
    second_looks: Arc<AtomicUsize>,
}

enum Connection {
    Open(Box<Client>),
    Reserved(ReservedSlot),
    /// Queue for one like everyone else.
    Wait,
}

impl Source {
    fn new(
        pool: &Pool,
        group: &str,
        group_id: GroupId,
        epoch: EpochId,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            pool: pool.clone(),
            group: group.to_owned(),
            group_id,
            epoch,
            now: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64,
            stop,
            settled_below: u64::MAX,
            rechecks: Arc::default(),
            second_looks: Arc::new(AtomicUsize::new(SECOND_LOOKS)),
        }
    }

    async fn connect(&self, reserved: Option<ReservedSlot>) -> Result<Client, NntpError> {
        let mut client = match reserved {
            Some(reserved) => self.pool.connect(reserved).await?,
            None => self.pool.acquire().await?,
        };
        client.group(&self.group, self.group_id, self.epoch).await?;
        Ok(client)
    }

    /// Fetch `range`, reconnecting after a dropped connection and halving the
    /// request when a response exceeds a protocol limit. One bad article or one
    /// lost connection must not end a crawl of millions.
    async fn fetch(
        &self,
        connection: Connection,
        scope: ScopedArticleNumber,
        range: Range,
    ) -> Result<(Option<Client>, Fetched), ContractError> {
        const RETRIES: u32 = 4;
        let (mut client, mut reserved) = match connection {
            Connection::Open(client) => (Some(*client), None),
            Connection::Reserved(reserved) => (None, Some(reserved)),
            Connection::Wait => (None, None),
        };
        let mut fetched = Fetched {
            range,
            subranges: Vec::new(),
            rows: Vec::new(),
            stats: Default::default(),
        };
        let near_top = range.1 >= self.settled_below;
        let mut todo = vec![range];
        let mut failures = 0;
        while let Some((lo, hi)) = todo.pop() {
            let part = async {
                let mut live = match client.take() {
                    Some(live) => live,
                    None => self
                        .connect(reserved.take())
                        .await
                        .map_err(FetchError::Nntp)?,
                };
                let part =
                    fetch_chunk(&mut live, scope, (lo, hi), self.now, self.stop.clone()).await?;
                Ok((live, part))
            }
            .await;
            match part {
                Ok((live, part)) => {
                    client = Some(live);
                    failures = 0;
                    fetched.subranges.extend(part.subranges);
                    fetched.rows.extend(part.rows);
                    merge_stats(&mut fetched.stats, part.stats);
                }
                Err(FetchError::Nntp(NntpError::Limit)) if lo < hi => {
                    let mid = lo + (hi - lo) / 2;
                    todo.extend([(mid + 1, hi), (lo, mid)]);
                }
                Err(FetchError::Nntp(NntpError::Limit)) => {
                    tracing::warn!(article = lo, "overview row exceeds the protocol limits");
                    fetched.subranges.push((lo, hi, "unresolved"));
                }
                Err(FetchError::Nntp(err))
                    if failures < RETRIES
                        && !self.stop.load(Ordering::Acquire)
                        && (err.failure_class() == FailureClass::TransientRemote
                            || matches!(err, NntpError::Protocol)) =>
                {
                    tracing::debug!(%err, lo, hi, "retrying an overview request");
                    tokio::time::sleep(Duration::from_millis(250 << failures)).await;
                    failures += 1;
                    todo.push((lo, hi));
                }
                Err(FetchError::Nntp(err)) => return Err(nntp_err(err)),
                Err(FetchError::Fatal(err)) => return Err(err),
            }
        }
        if near_top && fetched.rows.is_empty() && fetched.stats.total == 0 {
            let looked;
            (client, looked) = self.look_again(client, scope, range).await?;
            fetched = looked.unwrap_or(fetched);
        }
        let recheck = self
            .rechecks
            .iter()
            .any(|r| r.0 <= range.0 && range.1 <= r.1);
        if near_top && !recheck {
            let known = fetched.rows.iter().map(|row| row.article_number as u64);
            // Rows whose number is known but whose content is not are `unresolved`.
            let odd = fetched.subranges.iter().filter(|r| r.2 == "unresolved");
            let known = known.chain(odd.flat_map(|r| r.0..=r.1)).collect();
            fetched.subranges = mark_missing(range, fetched.subranges, known);
        }
        Ok((client, fetched))
    }

    /// Ask once more for a range near the top that came back empty. The session is
    /// tied to a server that may be behind, so do it on a new one. Any failure
    /// leaves the range to a later crawl.
    async fn look_again(
        &self,
        client: Option<Client>,
        scope: ScopedArticleNumber,
        range: Range,
    ) -> Result<(Option<Client>, Option<Fetched>), ContractError> {
        let left = |n: usize| n.checked_sub(1);
        if self
            .second_looks
            .try_update(Ordering::AcqRel, Ordering::Acquire, left)
            .is_err()
        {
            return Ok((client, None));
        }
        // Wait for the goodbye, so that the account has room for the new session.
        if let Some(client) = client {
            let _ = client.quit().await;
        }
        let Ok(mut client) = self.connect(None).await else {
            return Ok((None, None));
        };
        match fetch_chunk(&mut client, scope, range, self.now, self.stop.clone()).await {
            Ok(fetched) => Ok((Some(client), Some(fetched))),
            Err(FetchError::Nntp(_)) => Ok((None, None)),
            Err(FetchError::Fatal(err)) => Err(err),
        }
    }
}

// The writer owns leases from claim through commit. Closing the command channel
// also releases them when the caller drops the crawl future or a fetch fails.
struct Writer<'a> {
    db: &'a SqliteCatalog,
    epoch: EpochId,
    owner: String,
    stop_at_bytes: Option<u64>,
    endpoint: Option<ProviderEndpointId>,
    /// Start of the first fetch, end of the last commit and articles between.
    measured: Option<(Instant, Instant, u64)>,
    leased: std::collections::BTreeSet<Range>,
    commits: usize,
}

impl<'a> Writer<'a> {
    fn new(db: &'a SqliteCatalog, epoch: EpochId) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let owner = format!(
            "{}-{stamp}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        Self {
            db,
            epoch,
            owner,
            stop_at_bytes: None,
            endpoint: None,
            measured: None,
            leased: Default::default(),
            commits: 0,
        }
    }

    fn claim(&mut self, ranges: Vec<Range>) -> Result<Vec<Range>, ContractError> {
        let mut claimed = Vec::new();
        for (lo, hi) in ranges {
            if self
                .db
                .claim_crawl_lease(self.epoch, lo, hi, &self.owner, LEASE_TTL_SECS)?
            {
                self.leased.insert((lo, hi));
                let now = Instant::now();
                self.measured.get_or_insert((now, now, 0));
                claimed.push((lo, hi));
            }
        }
        Ok(claimed)
    }

    /// The span of `lo..=hi` that is neither recorded nor leased by this crawl.
    fn unaccounted(&self, lo: u64, hi: u64) -> Result<Option<Range>, ContractError> {
        if lo > hi {
            return Ok(None);
        }
        let mut known = self.db.covered_ranges(self.epoch, lo, hi)?;
        known.extend(self.leased.iter().filter(|r| r.1 >= lo && r.0 <= hi));
        known.sort_unstable();
        let mut gap: Option<Range> = None;
        let mut cursor = lo;
        for (start, end) in known.into_iter().chain([(hi + 1, hi + 1)]) {
            if cursor < start {
                gap = Some((gap.map_or(cursor, |g| g.0), start - 1));
            }
            cursor = cursor.max(end + 1);
        }
        Ok(gap)
    }

    fn release(&mut self, range: Range) -> Result<(), ContractError> {
        self.db
            .release_crawl_lease(self.epoch, range.0, range.1, &self.owner)?;
        self.leased.remove(&range);
        Ok(())
    }

    /// Extend every lease this crawl holds, including queued and in-flight
    /// chunks, and verify that the ranges about to commit are still owned.
    fn renew_for_commit(&self, ranges: &[Range]) -> Result<(), ContractError> {
        let mut db = self.db.lock()?;
        let tx = db.conn.transaction().map_err(worker_error)?;
        tx.execute(
            "UPDATE crawl_range_leases SET expires_at_utc=unixepoch()+?1
             WHERE epoch_id=?2 AND owner_token=?3",
            rusqlite::params![LEASE_TTL_SECS, self.epoch.get(), self.owner],
        )
        .map_err(worker_error)?;
        {
            let mut owned = tx
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM crawl_range_leases
                     WHERE epoch_id=?1 AND range_start=?2 AND range_end=?3 AND owner_token=?4)",
                )
                .map_err(worker_error)?;
            for &(lo, hi) in ranges {
                let held: bool = owned
                    .query_row(
                        rusqlite::params![self.epoch.get(), lo as i64, hi as i64, self.owner],
                        |r| r.get(0),
                    )
                    .map_err(worker_error)?;
                if !held {
                    return Err(worker_error(format!("lost crawl lease for {lo}..={hi}")));
                }
            }
        }
        tx.commit().map_err(worker_error)
    }

    fn check_catalog_size(&self) -> Result<(), ContractError> {
        let Some(limit) = self.stop_at_bytes else {
            return Ok(());
        };
        if self.db.catalog_bytes()? < limit {
            return Ok(());
        }
        Err(ContractError::InvalidQuery(format!(
            "stopped at the catalog size limit of {:.1} GB; headers read so far are kept. Raise the limit or free space, then start the crawl again",
            limit as f64 / 1e9
        )))
    }

    fn commit(&mut self, batch: Vec<Fetched>) -> Result<(u64, CrawlSummary), ContractError> {
        self.check_catalog_size()?;
        let ranges: Vec<Range> = batch.iter().map(|chunk| chunk.range).collect();
        // A fetch or its wait behind earlier chunks can outlive the initial lease.
        self.renew_for_commit(&ranges)?;
        let mut summary = CrawlSummary::default();
        let mut done = 0;
        let mut chunks = VecDeque::new();
        for mut chunk in batch {
            let (lo, hi) = chunk.range;
            done += hi - lo + 1;
            summary.high_water = Some(summary.high_water.unwrap_or(0).max(hi));
            merge_stats(
                &mut summary.unresolved_stats,
                std::mem::take(&mut chunk.stats),
            );
            summary.scanned_articles += chunk.rows.len();
            chunks.push_back(chunk);
        }
        let ingest = |subranges: &[Subrange], rows: &[CrawlCandidate]| {
            // Checks the configured disk reserve, including estimated DB and WAL
            // growth, immediately before the transaction.
            self.db.ingest_crawl_found(self.epoch, subranges, rows)
        };
        let mut add = |(counts, found): (IngestCounts, Found)| {
            summary.inserted += counts.inserted;
            summary.ignored += counts.ignored;
            summary.found += found;
        };
        // On a slow drive this takes several writes, so that others can write in between.
        while let Some(part) = next_write(&mut chunks, self.db.crawl_pace.next()) {
            let subranges: Vec<_> = part.iter().flat_map(|c| &c.subranges).copied().collect();
            // Each chunk with its share of the rows.
            let mut rows = Vec::new();
            let mut shares = Vec::new();
            for chunk in part {
                let start = rows.len();
                rows.extend(chunk.rows);
                shares.push((chunk.range, chunk.subranges, start..rows.len()));
            }
            match ingest(&subranges, &rows) {
                Ok(all) => add(all),
                Err(err) if !is_numbering_conflict(&err) => return Err(err),
                // The provider now serves other articles under numbers already on
                // record. Withhold only the chunks that contradict the catalog, and
                // leave them unresolved so that a later run checks them again.
                Err(_) => {
                    // The next crawl compares the numbers with the provider again.
                    self.db.set_numbering_checked(self.epoch, false)?;
                    for ((lo, hi), subranges, share) in shares {
                        add(match ingest(&subranges, &rows[share]) {
                            Err(err) if is_numbering_conflict(&err) => {
                                tracing::warn!(
                                    lo,
                                    hi,
                                    "article numbers changed at the provider; range withheld"
                                );
                                ingest(&[(lo, hi, "unresolved")], &[])?
                            }
                            part => part?,
                        });
                    }
                }
            }
        }
        summary.unresolved = summary.unresolved_stats.total as usize;
        for range in ranges {
            self.release(range)?;
        }
        if let Some((_, last, articles)) = &mut self.measured {
            *last = Instant::now();
            *articles += done;
        }
        self.commits += 1;
        if self.commits.is_multiple_of(32) {
            self.db.coalesce_adjacent_crawl_ranges(self.epoch)?;
        }
        // While a table is small. Its statistics cannot be made later, see `optimize_catalog`.
        if self.commits.is_power_of_two() {
            self.db.optimize_catalog()?;
        }
        Ok((done, summary))
    }
}

impl Drop for Writer<'_> {
    fn drop(&mut self) {
        if let (Some(endpoint), Some((start, last, articles))) = (self.endpoint, self.measured)
            && articles >= MEASURED_HEADERS
        {
            let speed = articles as f64 / (last - start).as_secs_f64().max(0.001);
            if let Err(err) = self.db.record_crawl_speed(endpoint, speed as u64) {
                tracing::warn!(%err, "unable to record the crawl speed");
            }
        }
        for (lo, hi) in std::mem::take(&mut self.leased) {
            if let Err(err) = self.db.release_crawl_lease(self.epoch, lo, hi, &self.owner) {
                tracing::error!(%err, lo, hi, "unable to release crawl lease");
            }
        }
    }
}

fn is_numbering_conflict(err: &ContractError) -> bool {
    matches!(err, ContractError::Persistence(m) if m.contains(NUMBERING_CONFLICT))
}

type Command = Box<dyn FnOnce(&mut Writer<'_>) + Send>;
struct CatalogWriter(mpsc::Sender<Command>);

impl CatalogWriter {
    async fn call<T: Send + 'static>(
        &self,
        op: impl FnOnce(&mut Writer<'_>) -> Result<T, ContractError> + Send + 'static,
    ) -> Result<T, ContractError> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.0
            .send(Box::new(move |writer| {
                let _ = tx.send(op(writer));
            }))
            .await
            .map_err(|_| worker_error("catalog writer closed"))?;
        rx.await.map_err(worker_error)?
    }
}

fn median_date(rows: &[CrawlCandidate]) -> Option<(usize, i64)> {
    let mut dates: Vec<i64> = rows.iter().filter_map(|row| row.post_date_utc).collect();
    let middle = dates.len() / 2;
    (!dates.is_empty()).then(|| (dates.len(), *dates.select_nth_unstable(middle).1))
}

struct CrawlPlan {
    retries: VecDeque<Range>,
    /// The part of `retries` that fills in numbers missing earlier.
    rechecks: Vec<Range>,
    low: u64,
    high: u64,
    backward: Option<u64>,
    batch: u64,
    /// Chunks planned at a time. Bounds planning memory and live leases.
    page: usize,
    total: u64,
    /// What this crawl answers for. A backward crawl lowers the start as it goes.
    extent: Range,
    /// Older articles to read once the rest of the plan is done, and where they are.
    older: Option<(u64, Range)>,
    reading_older: bool,
    /// Read what is on record again.
    recrawl: bool,
}

enum Page {
    Ready(VecDeque<Range>),
    /// Another crawl holds the rest of the plan.
    Held,
    /// Everything in the plan is recorded or leased by this crawl.
    End,
}

impl CrawlPlan {
    fn new(
        w: &Writer<'_>,
        low: u64,
        high: u64,
        batch: u64,
        opt: CrawlOptions,
    ) -> Result<Self, ContractError> {
        let explicit = opt.range_start.is_some() || opt.range_end.is_some();
        let mut start = opt.range_start.unwrap_or(low).max(low);
        let end = opt.range_end.unwrap_or(high).min(high);
        let mut plan = Self {
            retries: VecDeque::new(),
            rechecks: Vec::new(),
            low: start,
            high: end,
            backward: None,
            batch,
            // Requests that may grow start with a short plan.
            page: if opt.grow_requests { 8 } else { 64 },
            total: 0,
            extent: (start, end),
            older: None,
            reading_older: false,
            recrawl: opt.recrawl,
        };
        if start > end {
            return Ok(plan);
        }
        if opt.recrawl {
            if !explicit && let Some(newest) = opt.initial_window.filter(|&n| n > 0) {
                plan.low = end.saturating_sub(newest - 1).max(start);
            }
            plan.extent = (plan.low, end);
            let removed = w.db.removed_ranges(w.epoch, plan.low, end)?;
            plan.total = end - plan.low + 1 - removed.iter().map(|r| r.1 - r.0 + 1).sum::<u64>();
            return Ok(plan);
        }
        let mut covered = w.db.covered_ranges(w.epoch, start, end)?;
        let group = (start, end);
        let missing = end - start + 1 - covered.iter().map(|r| r.1 - r.0 + 1).sum::<u64>();
        if !explicit && opt.direction == CrawlDirection::Backward {
            let count = opt.backfill_count.unwrap_or(DEFAULT_INITIAL_CRAWL_WINDOW);
            plan.backward = Some(count);
            // Backfill works down from the newest range on record, gaps first.
            let recorded = w.db.covered_ranges(w.epoch, 1, end)?;
            plan.extent.1 = recorded.last().map_or(end, |r| r.1);
            let occupied: u64 = covered.iter().map(|r| r.1 - r.0 + 1).sum();
            plan.total = count.min((plan.extent.1 + 1).saturating_sub(start + occupied));
            return Ok(plan);
        }
        for (lo, hi) in
            w.db.list_unresolved_ranges(w.epoch, MAX_UNRESOLVED_RETRIES_PER_RUN)?
        {
            if hi < low {
                w.db.mark_unresolved_range_pruned(w.epoch, lo, hi)?;
            } else if lo <= end && hi >= start {
                let range = (lo.max(start), hi.min(end));
                plan.total += range.1 - range.0 + 1;
                plan.retries.push_back(range);
            }
        }
        w.db.prune_partial_ranges(w.epoch, low)?;
        // Leave most of a limited crawl to new articles.
        let most = opt.max_articles.map_or(u64::MAX, |max| max / 2);
        let mut room = most.min(MAX_RECHECKED_ARTICLES);
        for (lo, hi) in w.db.list_partial_ranges(
            w.epoch,
            (start, end),
            RECHECK_AFTER_SECS,
            MAX_RECHECKS_PER_RUN,
        )? {
            if room == 0 {
                break;
            }
            let hi = hi.min(lo.saturating_add(room - 1));
            room -= hi - lo + 1;
            plan.total += hi - lo + 1;
            plan.retries.push_back((lo, hi));
            plan.rechecks.push((lo, hi));
        }
        if !explicit {
            let floor = opt
                .initial_window
                .filter(|&n| n > 0)
                .map_or(start, |n| end.saturating_sub(n - 1).max(start));
            let newest = covered.last().filter(|_| opt.catch_up).map(|r| r.1);
            start = match newest {
                Some(newest) if opt.max_articles.is_none() => newest + 1,
                Some(newest) if end - newest <= UNCONFIRMED_CRAWL_LIMIT => newest + 1,
                _ => floor,
            };
            if let Some(max) = opt.max_articles {
                let new = max.saturating_sub(plan.total);
                plan.high = end.min(start.saturating_add(new) - 1);
            }
        }
        let end = plan.high;
        plan.low = start;
        plan.extent = (start, end);
        let mut new = 0;
        if start <= end {
            covered.retain(|r| r.0 <= end);
            if let Some(last) = covered.last_mut() {
                last.1 = last.1.min(end);
            }
            let occupied: u64 = covered
                .iter()
                .filter(|r| r.1 >= start)
                .map(|r| r.1 - r.0.max(start) + 1)
                .sum();
            new = end - start + 1 - occupied;
            plan.total += new;
        }
        if opt.then_older && !explicit {
            let left = opt
                .max_articles
                .map_or(u64::MAX, |max| max.saturating_sub(plan.total));
            let older = left.min(missing - new);
            if older > 0 {
                plan.total += older;
                plan.older = Some((older, group));
            }
        }
        Ok(plan)
    }

    // Bound both planning memory and live leases even for a billions-of-articles group.
    async fn page(&mut self, writer: &CatalogWriter) -> Result<VecDeque<Range>, ContractError> {
        let size = self.page;
        let mut page = VecDeque::new();
        while let Some((lo, end)) = self.retries.pop_front() {
            let hi = lo.saturating_add(self.batch - 1).min(end);
            page.push_back((lo, hi));
            if hi < end {
                self.retries.push_front((hi + 1, end));
            }
            if page.len() == size {
                break;
            }
        }
        if !page.is_empty() {
            return self.claim(writer, page.into()).await;
        }
        if self.low > self.high {
            return Ok(page);
        }
        let (lo, hi, batch, backward) = (self.low, self.high, self.batch, self.backward);
        let recrawl = self.recrawl;
        let chunks = writer
            .call(move |w| match backward {
                Some(count) => w.db.plan_backward_ranges(
                    w.epoch,
                    lo,
                    hi,
                    count.min(batch * size as u64),
                    batch,
                ),
                None if recrawl => w.db.plan_recrawl_ranges(w.epoch, lo, hi, batch, size),
                None => {
                    w.db.plan_missing_forward_ranges(w.epoch, lo, hi, batch, size)
                }
            })
            .await?;
        if let Some(&(start, end)) = chunks.last() {
            if let Some(count) = &mut self.backward {
                *count -= chunks.iter().map(|(a, b)| b - a + 1).sum::<u64>();
                self.high = start - 1;
            } else {
                self.low = end + 1;
            }
        }
        self.claim(writer, chunks).await
    }

    /// Lease a planned page. When another crawl took every chunk in it first,
    /// plan the next one, so that an empty page always means the end.
    async fn claim(
        &mut self,
        writer: &CatalogWriter,
        chunks: Vec<Range>,
    ) -> Result<VecDeque<Range>, ContractError> {
        if chunks.is_empty() {
            return Ok(VecDeque::new());
        }
        let claimed = writer.call(move |w| w.claim(chunks)).await?;
        if claimed.is_empty() {
            return Box::pin(self.page(writer)).await;
        }
        Ok(claimed.into())
    }

    /// The next page, or why there is none. Planning passes over ranges that
    /// another crawl has leased, and that crawl may fail or die before it records
    /// them, so the plan ends only once its whole extent is accounted for.
    async fn advance(&mut self, writer: &CatalogWriter) -> Result<Page, ContractError> {
        let page = self.page(writer).await?;
        if !page.is_empty() {
            return Ok(Page::Ready(page));
        }
        if self.recrawl {
            // What another crawl held in the meantime, it reads itself.
            return Ok(Page::End);
        }
        if let Some(left) = self.backward.take() {
            // With some of the count left, planning reached the low end.
            self.extent.0 = if left > 0 { self.low } else { self.high + 1 };
        }
        let (lo, hi) = self.extent;
        let Some(gap) = writer.call(move |w| w.unaccounted(lo, hi)).await? else {
            let Some((count, group)) = self.older.take() else {
                return Ok(Page::End);
            };
            self.reading_older = true;
            self.backward = Some(count);
            (self.low, self.high) = group;
            self.extent = group;
            return Box::pin(self.advance(writer)).await;
        };
        (self.low, self.high) = gap;
        let page = self.page(writer).await?;
        Ok(if page.is_empty() {
            Page::Held
        } else {
            Page::Ready(page)
        })
    }
}

/// Posters set the date header and servers receive articles out of order, so a
/// date window reaches this far past both ends.
const DATE_MARGIN_SECS: i64 = 3600;
/// Connections used to look for a date.
const DATE_SEARCH_CONNECTIONS: usize = 4;

async fn dated_articles(
    client: &mut Client,
    scope: ScopedArticleNumber,
    lo: u64,
    hi: u64,
) -> Result<Vec<(u64, i64)>, NntpError> {
    let at = |article_number| ScopedArticleNumber {
        article_number,
        ..scope
    };
    let overview = client.overview(at(lo), at(hi)).await?;
    Ok(overview
        .records
        .iter()
        .filter_map(|row| {
            let date = parse_rfc5322_date_utc(&String::from_utf8_lossy(&row.date))?;
            Some((row.number.article_number, date))
        })
        .collect())
}

/// The first dated article from `from` on, with the typical date of the next few:
/// one wrong date must not misdirect the search.
async fn sample_date(
    client: &mut Client,
    scope: ScopedArticleNumber,
    mut from: u64,
    high: u64,
) -> Result<Option<(u64, i64)>, NntpError> {
    const SAMPLE: usize = 9;
    // Expired and cancelled articles leave holes; look further before giving up.
    for span in [100, 5_000, 10_000] {
        if from > high {
            break;
        }
        let to = (from + span - 1).min(high);
        let mut found = dated_articles(client, scope, from, to).await?;
        found.truncate(SAMPLE);
        if let Some(&(number, _)) = found.first() {
            let mut dates: Vec<i64> = found.iter().map(|a| a.1).collect();
            dates.sort_unstable();
            return Ok(Some((number, dates[dates.len() / 2])));
        }
        from = to + 1;
    }
    Ok(None)
}

#[derive(Default)]
struct DateAnswers {
    samples: Vec<(u64, Option<(u64, i64)>)>,
    scans: Vec<(usize, Vec<(u64, i64)>)>,
}

impl Source {
    /// Work through one round's requests on one connection.
    async fn ask_dates(
        &self,
        connection: Connection,
        scope: ScopedArticleNumber,
        high: u64,
        requests: &std::sync::Mutex<VecDeque<date_search::Request>>,
    ) -> (Option<Client>, DateAnswers, Option<NntpError>) {
        let mut answers = DateAnswers::default();
        let connected = match connection {
            Connection::Open(client) => Ok(*client),
            Connection::Reserved(reserved) => self.connect(Some(reserved)).await,
            Connection::Wait => self.connect(None).await,
        };
        let mut client = match connected {
            Ok(client) => client,
            Err(err) => return (None, answers, Some(err)),
        };
        loop {
            let request = requests.lock().expect("date requests lock").pop_front();
            let result = match request {
                None => return (Some(client), answers, None),
                Some(date_search::Request::Sample(n)) => sample_date(&mut client, scope, n, high)
                    .await
                    .map(|found| answers.samples.push((n, found))),
                Some(date_search::Request::Scan { target, lo, hi }) => {
                    dated_articles(&mut client, scope, lo, hi)
                        .await
                        .map(|dated| answers.scans.push((target, dated)))
                }
            };
            if let Err(err) = result {
                return (None, answers, Some(err));
            }
        }
    }

    /// Turn a date window into the article range it covers at this provider.
    /// With a `budget`, give up the turn once it is spent and report the progress;
    /// the pool remembers the answers, so the next call carries on.
    async fn resolve_dates(
        &self,
        client: Client,
        scope: ScopedArticleNumber,
        (low, high): Range,
        mut options: CrawlOptions,
        budget: Option<Duration>,
    ) -> Result<(Option<Client>, Result<CrawlOptions, f64>), ContractError> {
        let mut targets = Vec::new();
        if let Some(since) = options.since_utc {
            targets.push((since.saturating_sub(DATE_MARGIN_SECS), Edge::From));
        }
        if let Some(until) = options.until_utc {
            targets.push((until.saturating_add(DATE_MARGIN_SECS), Edge::Before));
        }
        let mut clients = vec![client];
        if targets.is_empty() {
            return Ok((clients.pop(), Ok(options)));
        }
        let started = Instant::now();
        let (began, mut search) = match self.pool.take_date_search(&self.group) {
            Some((began, old)) => (began, old.resume((low, high), self.now, &targets)),
            None => (
                started,
                DateSearch::new((low, high), self.now, Default::default(), &targets),
            ),
        };
        let mut failures = 0;
        while search.results().is_none() {
            // Leave the last connection to previews and downloads.
            let mut connections: Vec<Connection> = clients
                .drain(..)
                .map(|client| Connection::Open(Box::new(client)))
                .collect();
            while connections.len() < DATE_SEARCH_CONNECTIONS
                && let Some(reserved) = self.pool.reserve_beyond_last()
            {
                connections.push(Connection::Reserved(reserved));
            }
            if connections.is_empty() {
                connections.push(Connection::Wait);
            }
            let round = search.round(connections.len());
            connections.truncate(round.len().max(1));
            let requests = Arc::new(std::sync::Mutex::new(VecDeque::from(round)));
            let mut tasks = JoinSet::new();
            for connection in connections {
                let (source, requests) = (self.clone(), requests.clone());
                tasks.spawn(
                    async move { source.ask_dates(connection, scope, high, &requests).await },
                );
            }
            let mut answers = DateAnswers::default();
            let mut failure = None;
            while let Some(task) = tasks.join_next().await {
                let (client, part, err) = task.map_err(worker_error)?;
                clients.extend(client);
                answers.samples.extend(part.samples);
                answers.scans.extend(part.scans);
                failure = failure.or(err);
            }
            if answers.samples.is_empty() && answers.scans.is_empty() {
                failures += 1;
                if let Some(err) = failure
                    && failures > 2
                {
                    return Err(nntp_err(err));
                }
                continue;
            }
            search.answer(&answers.samples, &answers.scans);
            if search.results().is_none()
                && budget.is_some_and(|budget| started.elapsed() >= budget)
            {
                let progress = search.progress();
                self.pool.keep_date_search(&self.group, began, search);
                return Ok((clients.pop(), Err(progress)));
            }
        }
        let mut found = search.results().unwrap_or_default().into_iter();
        self.pool.keep_date_search(&self.group, began, search);
        if options.since_utc.take().is_some() {
            let first = found.next().unwrap_or(low);
            options.range_start = Some(first.max(options.range_start.unwrap_or(0)));
        }
        if options.until_utc.take().is_some() {
            let last = found.next().unwrap_or(high + 1) - 1;
            options.range_end = Some(last.min(options.range_end.unwrap_or(u64::MAX)));
        }
        Ok((clients.pop(), Ok(options)))
    }
}

/// Size of a crawl before it starts. The time and disk figures are rough.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct CrawlEstimate {
    /// Lowest and highest article number in the plan, absent when it is empty.
    pub first_article: Option<u64>,
    pub last_article: Option<u64>,
    pub headers: u64,
    pub seconds: u64,
    /// Whether `seconds` comes from crawls of this provider or from a cautious guess.
    pub speed_measured: bool,
    pub catalog_bytes: u64,
    pub confirmation_required: bool,
}

impl CrawlEstimate {
    fn new(headers: u64, speed: Option<u64>) -> Self {
        Self {
            first_article: None,
            last_article: None,
            headers,
            seconds: headers.div_ceil(speed.unwrap_or(DEFAULT_HEADERS_PER_SECOND)),
            speed_measured: speed.is_some(),
            catalog_bytes: headers.saturating_mul(CATALOG_BYTES_PER_HEADER),
            confirmation_required: headers > UNCONFIRMED_CRAWL_LIMIT,
        }
    }

    fn refusal(&self) -> String {
        format!(
            "this crawl covers {} headers, about {} hours of work; confirm it in Newsgroups, or choose a smaller range",
            self.headers,
            self.seconds.div_ceil(3600)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CrawlSizing {
    Done(CrawlEstimate),
    /// Still looking for the dates, with the share done so far. Ask again.
    Searching(f64),
}

/// Ask the provider for the group's bounds and plan the crawl without running it.
/// Looking for dates stops after about `budget`, to report progress.
pub async fn estimate_header_crawl(
    catalog: &Arc<SqliteCatalog>,
    pool: &Pool,
    group_name: &str,
    group_id: GroupId,
    epoch_id: EpochId,
    options: CrawlOptions,
    budget: Duration,
) -> Result<CrawlSizing, ContractError> {
    let mut client = pool.acquire().await.map_err(nntp_err)?;
    let info = client
        .group(group_name, group_id, epoch_id)
        .await
        .map_err(nntp_err)?;
    let (low, high) = (info.low.article_number, info.high.article_number);
    if info.count == 0 || high == 0 || low > high {
        return Ok(CrawlSizing::Done(CrawlEstimate::new(0, None)));
    }
    let source = Source::new(pool, group_name, group_id, epoch_id, Arc::default());
    let (client, options) = source
        .resolve_dates(client, info.low, (low, high), options, Some(budget))
        .await?;
    drop(client);
    let options = match options {
        Ok(options) => options,
        Err(progress) => return Ok(CrawlSizing::Searching(progress)),
    };
    let (db, endpoint) = (catalog.clone(), pool.endpoint_id());
    let plan = tokio::task::spawn_blocking(move || {
        let plan = CrawlPlan::new(&Writer::new(&db, epoch_id), low, high, 1, options)?;
        let mut unread = plan.total;
        if plan.recrawl && plan.extent.0 <= plan.extent.1 {
            let (lo, hi) = plan.extent;
            let known = db.covered_ranges(epoch_id, lo, hi)?;
            unread = hi - lo + 1 - known.iter().map(|r| r.1 - r.0 + 1).sum::<u64>();
        }
        Ok::<_, ContractError>((plan, unread, db.crawl_speed(endpoint)?))
    });
    let (plan, unread, speed) = plan.await.map_err(worker_error)??;
    let mut estimate = CrawlEstimate::new(plan.total, speed);
    if plan.recrawl {
        // Posts on record take no more space.
        estimate.catalog_bytes = unread.saturating_mul(CATALOG_BYTES_PER_HEADER);
    }
    if plan.total > 0
        && plan.backward.is_none()
        && plan.older.is_none()
        && plan.extent.0 <= plan.extent.1
    {
        estimate.first_article = Some(plan.extent.0);
        estimate.last_article = Some(plan.extent.1);
    }
    Ok(CrawlSizing::Done(estimate))
}

pub enum CrawlCatalog<'a> {
    Shared(Arc<SqliteCatalog>),
    Borrowed(&'a SqliteCatalog),
}

impl<'a> From<&'a SqliteCatalog> for CrawlCatalog<'a> {
    fn from(db: &'a SqliteCatalog) -> Self {
        Self::Borrowed(db)
    }
}

impl From<&Arc<SqliteCatalog>> for CrawlCatalog<'_> {
    fn from(db: &Arc<SqliteCatalog>) -> Self {
        Self::Shared(db.clone())
    }
}

type Step<'a, T> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<T, ContractError>> + Send + 'a>>;

/// Drive an optional step to completion and clear it. Pends while there is none.
async fn step<T>(slot: &mut Option<Step<'_, T>>) -> Result<T, ContractError> {
    let Some(work) = slot else {
        return std::future::pending().await;
    };
    let result = work.await;
    *slot = None;
    result
}

struct CrawlSession<'a> {
    pool: &'a Pool,
    group: &'a str,
    group_id: GroupId,
    epoch: EpochId,
    options: CrawlOptions,
    batch: u64,
    stop: Arc<AtomicBool>,
    cancel: Option<&'a AtomicBool>,
}

impl CrawlSession<'_> {
    fn check_cancel(&self) -> Result<(), ContractError> {
        if self.cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            Err(stopped())
        } else {
            Ok(())
        }
    }

    async fn run(
        &self,
        writer: CatalogWriter,
        mut progress: impl FnMut(CrawlProgress),
    ) -> Result<CrawlSummary, ContractError> {
        self.check_cancel()?;
        let mut source = Source::new(
            self.pool,
            self.group,
            self.group_id,
            self.epoch,
            self.stop.clone(),
        );
        let mut first = self.pool.acquire().await.map_err(nntp_err)?;
        let info = first
            .group(self.group, self.group_id, self.epoch)
            .await
            .map_err(nntp_err)?;
        let scope = info.low;
        let (low, high) = (info.low.article_number, info.high.article_number);
        let mut summary = CrawlSummary::default();
        if info.count == 0 || high == 0 || low > high {
            progress(CrawlProgress::default());
            summary.read_back = self.options.then_older.then(|| ReadBack {
                reached: Reached::Start,
                ..Default::default()
            });
            return Ok(summary);
        }
        let (first, options) = source
            .resolve_dates(first, scope, (low, high), self.options, None)
            .await?;
        let options = options.map_err(|_| worker_error("date search ended early"))?;
        let (batch, endpoint) = (self.batch, self.pool.endpoint_id());
        let (plan, speed) = writer
            .call(move |w| {
                w.stop_at_bytes = options.stop_at_catalog_bytes;
                w.endpoint = Some(endpoint);
                w.check_catalog_size()?;
                w.db.record_group_bounds(w.epoch, (low, high))?;
                let plan = CrawlPlan::new(w, low, high, batch, options)?;
                Ok((plan, w.db.crawl_speed(endpoint)?))
            })
            .await?;
        source.settled_below = high.saturating_sub(NEAR_TOP);
        source.rechecks = Arc::new(plan.rechecks.clone());
        let total = plan.total;
        if options.refuse_above.is_some_and(|most| total > most) {
            return Err(ContractError::InvalidQuery(
                CrawlEstimate::new(total, speed).refusal(),
            ));
        }
        progress(CrawlProgress {
            total,
            ..Default::default()
        });
        let mut done = 0;
        let mut report = |len, delta: CrawlSummary| {
            done += len;
            summary.scanned_articles += delta.scanned_articles;
            summary.inserted += delta.inserted;
            summary.ignored += delta.ignored;
            summary.unresolved += delta.unresolved;
            summary.high_water = summary.high_water.max(delta.high_water);
            summary.found += delta.found;
            merge_stats(&mut summary.unresolved_stats, delta.unresolved_stats);
            progress(CrawlProgress {
                done,
                total,
                scanned_articles: summary.scanned_articles,
                inserted: summary.inserted,
                high_water: summary.high_water,
                found: summary.found,
            });
        };

        // Planning, fetching and committing overlap: connections keep working
        // while the single catalog writer is busy. `window` bounds the chunks
        // held in memory, so a slow disk throttles the network.
        let workers = options.max_fetch_workers.unwrap_or(4).clamp(1, 16);
        let window = workers * 2 + 2;
        let next_page = |mut plan: CrawlPlan, delay: Duration| -> Step<'_, (CrawlPlan, Page)> {
            let writer = &writer;
            Box::pin(async move {
                tokio::time::sleep(delay).await;
                let page = plan.advance(writer).await?;
                Ok((plan, page))
            })
        };
        let mut planning = Some(next_page(plan, Duration::ZERO));
        // Set while the rest of the plan is leased to another crawl.
        let mut held = false;
        let mut committing: Option<Step<'_, (u64, CrawlSummary)>> = None;
        // The plan rests here between pages.
        let mut spare_plan: Option<CrawlPlan> = None;
        let mut page = VecDeque::new();
        let mut clients: Vec<Client> = first.into_iter().collect();
        // Size of the next requests, for a crawl that may adjust it.
        let mut request = self.batch;
        let mut fetches = JoinSet::new();
        // Publish completed prefixes in dispatch order, including backward
        // pages. A crash cannot move the backfill floor past unfinished work.
        let mut ready: std::collections::BTreeMap<u64, Fetched> = std::collections::BTreeMap::new();
        let (mut dispatched, mut next) = (0u64, 0u64);
        let mut pending: Vec<Fetched> = Vec::new();
        let mut failure: Option<ContractError> = None;
        // Index of the first chunk of older articles.
        let mut older_from: Option<u64> = None;
        // Lowest chunk of those with dates, and its typical date.
        let mut oldest: Option<(u64, i64)> = None;
        let mut past_keep_limit = false;
        loop {
            self.check_cancel()?;
            // The crawl we wait for may need our connection to finish.
            if held || self.pool.contended() {
                clients.clear();
            }
            if failure.is_none()
                && page.len() <= window
                && let Some(mut plan) = spare_plan.take()
            {
                if options.grow_requests {
                    plan.batch = request;
                    plan.page = window;
                }
                planning = Some(next_page(plan, Duration::ZERO));
            }
            while failure.is_none()
                && fetches.len() < workers
                && fetches.len() + ready.len() + pending.len() < window
                && !page.is_empty()
            {
                // Grow into idle connections, but leave the last one to
                // previews and downloads.
                let connection = if let Some(client) = clients.pop() {
                    Connection::Open(Box::new(client))
                } else if let Some(reserved) = self.pool.reserve_beyond_last() {
                    Connection::Reserved(reserved)
                } else if fetches.is_empty() {
                    self.pool.note_shortage();
                    Connection::Wait
                } else {
                    self.pool.note_shortage();
                    break;
                };
                let range = page.pop_front().expect("nonempty page");
                let (index, source) = (dispatched, source.clone());
                dispatched += 1;
                fetches.spawn(async move {
                    let asked = Instant::now();
                    let (client, chunk) = source.fetch(connection, scope, range).await?;
                    Ok::<_, ContractError>((index, client, chunk, asked.elapsed()))
                });
            }
            while let Some(chunk) = ready.remove(&next) {
                pending.push(chunk);
                next += 1;
            }
            // Commit as soon as the writer is free. While it is busy, chunks pile up
            // and the next batch grows, so batches adapt to the disk.
            if committing.is_none() && !pending.is_empty() {
                let mut size = pending[0].rows.len();
                let mut count = 1;
                while let Some(chunk) = pending.get(count)
                    && size + chunk.rows.len() <= MAX_INGEST_BATCH
                {
                    size += chunk.rows.len();
                    count += 1;
                }
                let batch: Vec<_> = pending.drain(..count).collect();
                let writer = &writer;
                committing = Some(Box::pin(async move {
                    writer.call(move |w| w.commit(batch)).await
                }));
            }
            if fetches.is_empty() && committing.is_none() && pending.is_empty() {
                if let Some(err) = failure {
                    return Err(err);
                }
                if planning.is_none() && page.is_empty() {
                    break;
                }
            }
            tokio::select! {
                Some(result) = fetches.join_next() => match result {
                    Ok(Ok((index, client, chunk, took))) => {
                        let size = chunk.range.1 - chunk.range.0 + 1;
                        if took < QUICK_REQUEST && size >= request {
                            request = (size * 4).min(MAX_REQUEST).max(request);
                        } else if took > SLOW_REQUEST {
                            request = (size / 2).clamp(self.batch, request);
                        }
                        if older_from.is_some_and(|from| index >= from)
                            && let Some((posts, date)) = median_date(&chunk.rows)
                        {
                            if oldest.is_none_or(|(number, _)| chunk.range.0 < number) {
                                oldest = Some((chunk.range.0, date));
                            }
                            if posts >= DATED_POSTS.min((size / 2).max(1) as usize) && options.oldest_utc.is_some_and(|t| date < t) {
                                // What was asked for already is still stored.
                                past_keep_limit = true;
                                held = false;
                                page.clear();
                                (planning, spare_plan) = (None, None);
                            }
                        }
                        ready.insert(index, chunk);
                        clients.extend(client);
                    }
                    Err(err) if err.is_cancelled() && failure.is_some() => {}
                    result => {
                        // Keep what already arrived in order, then report.
                        let err = match result {
                            Ok(result) => result.err().expect("failed fetch"),
                            Err(err) => worker_error(err),
                        };
                        failure.get_or_insert(err);
                        fetches.abort_all();
                    }
                },
                result = step(&mut committing) => {
                    let (len, delta) = result?;
                    report(len, delta);
                }
                result = step(&mut planning) => {
                    let (plan, more) = result?;
                    let waiting = std::mem::replace(&mut held, matches!(more, Page::Held));
                    match more {
                        // Prepare the next page early.
                        Page::Ready(more) => {
                            if plan.reading_older && older_from.is_none() {
                                older_from = Some(dispatched + page.len() as u64);
                            }
                            page.extend(more);
                            spare_plan = Some(plan);
                        }
                        Page::Held if failure.is_none() => {
                            if !waiting {
                                tracing::info!("waiting for ranges leased to another crawl");
                            }
                            planning = Some(next_page(plan, HELD_RANGE_POLL));
                        }
                        Page::Held | Page::End => {}
                    }
                }
            }
        }
        drop(clients);
        summary.read_back = writer
            .call(move |w| {
                if w.commits > 0 {
                    w.db.coalesce_adjacent_crawl_ranges(w.epoch)?;
                }
                if !options.then_older {
                    return Ok(None);
                }
                let articles = high - low + 1;
                let known = w.db.covered_ranges(w.epoch, low, high)?;
                let covered = known.iter().map(|r| r.1 - r.0 + 1).sum();
                Ok(Some(ReadBack {
                    reached: match past_keep_limit {
                        _ if covered == articles => Reached::Start,
                        true => Reached::KeepLimit,
                        false => Reached::More,
                    },
                    covered,
                    articles,
                    oldest_post_utc: oldest.map(|o| o.1),
                }))
            })
            .await?;
        if done < total {
            // Concurrent crawls may already own some of the originally estimated work.
            progress(CrawlProgress {
                done,
                total: done,
                scanned_articles: summary.scanned_articles,
                inserted: summary.inserted,
                high_water: summary.high_water,
                found: summary.found,
            });
        }
        Ok(summary)
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn run_header_crawl_with_progress<'a, F>(
    catalog: impl Into<CrawlCatalog<'a>>,
    pool: &Pool,
    group_name: &str,
    group_id: GroupId,
    epoch_id: EpochId,
    chunk_size: u64,
    cancel: Option<&AtomicBool>,
    options: CrawlOptions,
    on_progress: F,
) -> Result<CrawlSummary, ContractError>
where
    F: FnMut(CrawlProgress),
{
    let session = CrawlSession {
        pool,
        group: group_name,
        group_id,
        epoch: epoch_id,
        options,
        batch: chunk_size.clamp(1, MAX_INGEST_BATCH as u64),
        stop: Arc::default(),
        cancel,
    };
    let (tx, mut rx) = mpsc::channel::<Command>(4);
    let work = async {
        tokio::select! {
            biased;
            _ = async {
                let Some(flag) = cancel else { return std::future::pending::<()>().await; };
                while !flag.load(Ordering::Acquire) {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            } => { session.stop.store(true, Ordering::Release); Err(stopped()) },
            result = session.run(CatalogWriter(tx), on_progress) => result,
        }
    };
    match catalog.into() {
        CrawlCatalog::Shared(db) => {
            let worker = tokio::task::spawn_blocking(move || {
                let mut writer = Writer::new(&db, epoch_id);
                while let Some(op) = rx.blocking_recv() {
                    let _priority =
                        crate::storage::io_priority::BackgroundIoGuard::enter_from_settings();
                    op(&mut writer);
                }
            });
            let result = work.await;
            worker.await.map_err(worker_error)?;
            result
        }
        CrawlCatalog::Borrowed(db) => {
            // The original API borrows a non-cloneable catalog. Cooperate with
            // the runtime's blocking pool without opening a second database handle
            // or losing the caller's disk reserve and connection configuration.
            let serve = async {
                let mut writer = Writer::new(db, epoch_id);
                while let Some(op) = rx.recv().await {
                    if tokio::runtime::Handle::current().runtime_flavor()
                        == tokio::runtime::RuntimeFlavor::MultiThread
                    {
                        tokio::task::block_in_place(|| op(&mut writer));
                    } else {
                        op(&mut writer);
                    }
                }
            };
            tokio::join!(work, serve).0
        }
    }
}

#[cfg(test)]
mod lease_tests {
    use super::*;
    use crate::catalog::test_support::{count, seed_epoch, unique_temp_dir};

    /// Rust ends a program that cuts a text within a character, and one such header would
    /// stop its crawl at the same place each time.
    #[test]
    fn a_wide_space_before_a_part_marker_is_read() {
        for space in ["\u{a0}", "\u{2003}", "\u{3000}", "\u{85}", " "] {
            let parsed = parse_binary_subject(&format!("holiday{space}photo.jpg [1/2]"));
            assert_eq!(
                (parsed.part_number, parsed.total_parts),
                (1, 2),
                "{space:?}"
            );
        }
    }

    #[test]
    fn a_batch_is_written_in_as_many_parts_as_the_drive_needs() {
        let row = |n: u64| CrawlCandidate {
            message_id: Some(format!("{n}@test.invalid")),
            raw_subject: format!("post {n}"),
            base_subject: format!("post {n}"),
            sender: None,
            post_date_utc: Some(1_700_000_000),
            declared_bytes: Some(1),
            article_number: n as i64,
            observed_at_utc: 1,
            filename: None,
            content_type: bindiggity_contracts::ContentType::Unidentified,
            part_number: 1,
            total_parts: 1,
            range_start: 1,
            range_end: 100,
        };
        let chunk = |lo: u64, hi: u64, subranges: Vec<Subrange>| Fetched {
            range: (lo, hi),
            subranges,
            // The provider lacks every fifth, and sent the rest in no order.
            rows: (lo..=hi).rev().filter(|n| n % 5 != 0).map(row).collect(),
            stats: Default::default(),
        };
        let chunks = || {
            vec![
                chunk(1, 40, vec![(1, 25, "processed"), (26, 40, "unresolved")]),
                chunk(41, 44, vec![(41, 44, "processed")]),
                chunk(45, 45, vec![(45, 45, "processed")]),
                chunk(46, 100, vec![(46, 100, "processed")]),
            ]
        };
        for most in [1, 7, 30, 32, 1_000] {
            let (mut rest, mut states, mut rows) = (VecDeque::from(chunks()), Vec::new(), 0);
            let mut next = 1;
            while let Some(write) = next_write(&mut rest, most) {
                assert!(write.iter().map(|c| c.rows.len()).sum::<usize>() <= most);
                for part in write {
                    assert_eq!(part.range.0, next, "no gap and no overlap");
                    next = part.range.1 + 1;
                    let within = |n: i64| (part.range.0 as i64..=part.range.1 as i64).contains(&n);
                    assert!(part.rows.iter().all(|row| within(row.article_number)));
                    rows += part.rows.len();
                    for (lo, hi, state) in part.subranges {
                        assert!(part.range.0 <= lo && lo <= hi && hi <= part.range.1);
                        states.extend((lo..=hi).map(|n| (n, state)));
                    }
                }
            }
            assert_eq!((next, rows), (101, 80));
            let state = |n| {
                if (26..=40).contains(&n) {
                    "unresolved"
                } else {
                    "processed"
                }
            };
            let expected: Vec<_> = (1..=100).map(|n| (n, state(n))).collect();
            assert_eq!(states, expected, "{most} at a time");
        }
    }

    #[test]
    fn reclaimed_chunk_prevents_batch_commit_and_preserves_new_owner() {
        let dir = unique_temp_dir("reclaimed_crawl");
        let db = SqliteCatalog::open(&dir).unwrap();
        seed_epoch(&db);
        let epoch = EpochId(1);
        let mut writer = Writer::new(&db, epoch);
        let ranges = vec![(1, 5), (6, 10)];
        assert_eq!(writer.claim(ranges.clone()).unwrap(), ranges);
        db.lock()
            .unwrap()
            .conn
            .execute_batch("UPDATE crawl_range_leases SET expires_at_utc=0 WHERE range_start=6")
            .unwrap();
        assert!(
            db.claim_crawl_lease(epoch, 6, 10, "second", LEASE_TTL_SECS)
                .unwrap()
        );
        let batch = ranges
            .into_iter()
            .map(|range| Fetched {
                range,
                subranges: vec![(range.0, range.1, "processed")],
                rows: vec![],
                stats: Default::default(),
            })
            .collect();
        assert!(
            writer
                .commit(batch)
                .unwrap_err()
                .to_string()
                .contains("lost crawl lease")
        );
        drop(writer);
        assert_eq!(count(&db, "SELECT count(*) FROM crawl_ranges"), 0);
        assert!(db.release_crawl_lease(epoch, 6, 10, "second").unwrap());
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
