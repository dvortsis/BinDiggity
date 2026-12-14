//! Resumable header-crawl ingestion from NNTP `OVER`/`XOVER` into `SqliteCatalog`.

use crate::catalog::{CrawlCandidate, MAX_INGEST_BATCH, SqliteCatalog};
use crate::nntp::{Error as NntpError, Pool};
use schmooze_contracts::{ContentType, ContractError, EpochId, GroupId, ScopedArticleNumber};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CrawlSummary {
    pub scanned_articles: usize,
    pub inserted: usize,
    pub ignored: usize,
    pub unresolved: usize,
    pub high_water: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSubject {
    pub filename: Option<String>,
    pub part_number: u32,
    pub total_parts: u32,
    pub base_subject: String,
    pub content_type: ContentType,
}

fn classify_extension(filename: Option<&str>) -> ContentType {
    let Some(ext) = filename
        .and_then(|f| std::path::Path::new(f).extension()?.to_str())
        .map(str::to_ascii_lowercase)
    else {
        return ContentType::Unidentified;
    };
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "tif" | "tiff" => ContentType::Photos,
        "mkv" | "mp4" | "avi" | "mov" | "webm" | "wmv" | "m4v" => ContentType::Videos,
        "rar" | "zip" | "7z" | "tar" | "gz" | "par2" | "nzb" => ContentType::Archives,
        _ => ContentType::Unidentified,
    }
}

fn is_known_binary_ext(token: &str) -> bool {
    !matches!(classify_extension(Some(token)), ContentType::Unidentified)
        || token.rsplit_once('.').is_some_and(|(_, ext)| {
            ext.eq_ignore_ascii_case("bin") || ext.eq_ignore_ascii_case("dat")
        })
}

fn parse_part_marker(token: &str) -> Option<(u32, u32)> {
    let inner = token
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .or_else(|| token.strip_prefix('(').and_then(|s| s.strip_suffix(')')))?;
    let (p, n) = inner.split_once('/')?;
    let part: u32 = p.parse().ok()?;
    let total: u32 = n.parse().ok()?;
    (part >= 1 && total >= part).then_some((part, total))
}

pub fn parse_binary_subject(subject: &str) -> ParsedSubject {
    let mut part_number = 1;
    let mut total_parts = 1;
    let mut kept_tokens = Vec::new();
    let mut filename: Option<String> = None;

    if let Some(first_q) = subject.find('"')
        && let Some(rel_end) = subject[first_q + 1..].find('"')
    {
        let quoted = subject[first_q + 1..first_q + 1 + rel_end].trim();
        if is_known_binary_ext(quoted) {
            filename = Some(quoted.to_string());
        }
    }

    for raw_tok in subject.split_whitespace() {
        let trimmed = raw_tok.trim_matches(|c| c == '"' || c == '\'' || c == ',');
        if trimmed.eq_ignore_ascii_case("yenc") {
            continue;
        }
        if let Some((p, n)) = parse_part_marker(trimmed) {
            part_number = p;
            total_parts = n;
            continue;
        }
        if filename.is_none() && is_known_binary_ext(trimmed) {
            filename = Some(trimmed.to_string());
        }
        kept_tokens.push(raw_tok);
    }

    let base_subject = kept_tokens.join(" ");
    let content_type = classify_extension(filename.as_deref());
    ParsedSubject {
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

fn nntp_err(e: NntpError) -> ContractError {
    ContractError::Persistence(format!("NNTP crawl error ({:?}): {e}", e.failure_class()))
}

const MAX_UNRESOLVED_RETRIES_PER_RUN: usize = 8;

async fn crawl_range_chunk(
    catalog: &SqliteCatalog,
    client: &mut crate::nntp::Client,
    low_scope: ScopedArticleNumber,
    range: (u64, u64),
    now_utc: i64,
    summary: &mut CrawlSummary,
) -> Result<bool, ContractError> {
    let (lo, hi) = range;
    let lo_scope = ScopedArticleNumber {
        article_number: lo,
        ..low_scope
    };
    let hi_scope = ScopedArticleNumber {
        article_number: hi,
        ..low_scope
    };
    let ov = client
        .overview(lo_scope, hi_scope)
        .await
        .map_err(nntp_err)?;
    summary.scanned_articles += ov.records.len();
    summary.unresolved += ov.unresolved.len();

    let mut candidates = Vec::with_capacity(ov.records.len());
    for row in &ov.records {
        let subj = String::from_utf8_lossy(&row.subject).into_owned();
        let parsed = parse_binary_subject(&subj);
        let date_str = String::from_utf8_lossy(&row.date);
        let post_date_utc = parse_rfc5322_date_utc(&date_str);

        let article_num = i64::try_from(row.number.article_number)
            .map_err(|_| ContractError::Persistence("article number overflow".into()))?;
        let decl = i64::try_from(row.bytes)
            .map_err(|_| ContractError::Persistence("declared bytes overflow".into()))?;

        candidates.push(CrawlCandidate {
            message_id: Some(row.message_id.clone()),
            raw_subject: subj,
            base_subject: parsed.base_subject,
            sender: Some(String::from_utf8_lossy(&row.from).into_owned()),
            post_date_utc,
            declared_bytes: Some(decl),
            article_number: article_num,
            observed_at_utc: now_utc,
            filename: parsed.filename,
            content_type: parsed.content_type,
            part_number: i64::from(parsed.part_number),
            total_parts: parsed.total_parts,
            // Overview only reports raw article sizes; true byte ranges come from yEnc `=ypart`.
            range_start: 0,
            range_end: decl,
        });
    }

    let range_state = if ov.unresolved.is_empty() {
        "processed"
    } else {
        "unresolved"
    };
    let counts =
        catalog.ingest_crawl_batch(low_scope.epoch_id, lo, hi, range_state, &candidates)?;
    summary.inserted += counts.inserted;
    summary.ignored += counts.ignored;
    summary.high_water = Some(summary.high_water.map_or(hi, |prev| prev.max(hi)));
    Ok(ov.unresolved.is_empty())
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
    let batch_size = chunk_size.clamp(1, MAX_INGEST_BATCH as u64);
    let mut client = pool.acquire().await.map_err(nntp_err)?;
    let info = client
        .group(group_name, group_id, epoch_id)
        .await
        .map_err(nntp_err)?;

    let mut summary = CrawlSummary::default();
    if info.count == 0
        || (info.low.article_number == 0 && info.high.article_number == 0)
        || info.low.article_number.checked_sub(1) == Some(info.high.article_number)
    {
        let _ = client.quit().await;
        return Ok(summary);
    }

    let now_utc = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(0))
        .unwrap_or(0);

    // 1. Bounded retry of previously recorded unresolved ranges only (never rescan processed gaps).
    for (u_lo, u_hi) in catalog.list_unresolved_ranges(epoch_id, MAX_UNRESOLVED_RETRIES_PER_RUN)? {
        let clamped_lo = u_lo.max(info.low.article_number);
        let clamped_hi = u_hi.min(info.high.article_number);
        if clamped_lo > clamped_hi {
            if u_hi < info.low.article_number {
                catalog.mark_unresolved_range_pruned(epoch_id, u_lo, u_hi)?;
            }
            continue;
        }
        let split_or_clamped = clamped_lo != u_lo
            || clamped_hi != u_hi
            || (clamped_hi - clamped_lo + 1) > MAX_INGEST_BATCH as u64;
        let mut cur = clamped_lo;
        while cur <= clamped_hi {
            if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                return Err(ContractError::Persistence("cancelled by user".into()));
            }
            let step_hi = cur
                .saturating_add((MAX_INGEST_BATCH as u64) - 1)
                .min(clamped_hi);
            crawl_range_chunk(
                catalog,
                &mut client,
                info.low,
                (cur, step_hi),
                now_utc,
                &mut summary,
            )
            .await?;
            cur = step_hi.saturating_add(1);
        }
        if split_or_clamped {
            catalog.mark_unresolved_range_pruned(epoch_id, u_lo, u_hi)?;
        }
    }

    // 2. Continue forward incrementally past all previously recorded ranges (processed or unresolved).
    let resume_from = match catalog.next_new_crawl_start(epoch_id)? {
        Some(prev) => prev.max(info.low.article_number),
        None => info.low.article_number,
    };

    let mut next_lo = resume_from;
    while next_lo <= info.high.article_number {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            return Err(ContractError::Persistence("cancelled by user".into()));
        }
        let hi = next_lo
            .saturating_add(batch_size - 1)
            .min(info.high.article_number);
        crawl_range_chunk(
            catalog,
            &mut client,
            info.low,
            (next_lo, hi),
            now_utc,
            &mut summary,
        )
        .await?;
        next_lo = hi.saturating_add(1);
    }

    let _ = client.quit().await;
    Ok(summary)
}
