//! Resumable header-crawl ingestion from NNTP `OVER`/`XOVER` into `SqliteCatalog`.

use crate::catalog::{CrawlCandidate, MAX_INGEST_BATCH, SqliteCatalog};
use crate::nntp::{Client, Error as NntpError, OverviewRow, OverviewUnresolvedStats, Pool};
use bindiggity_contracts::{ContentType, ContractError, EpochId, GroupId, ScopedArticleNumber};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

pub const DEFAULT_INITIAL_CRAWL_WINDOW: u64 = 50_000;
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
    pub initial_window: Option<u64>,
    pub direction: CrawlDirection,
    pub range_start: Option<u64>,
    pub range_end: Option<u64>,
    pub backfill_count: Option<u64>,
    pub max_fetch_workers: Option<usize>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CrawlProgress {
    pub done: u64,
    pub total: u64,
    pub scanned_articles: usize,
    pub inserted: usize,
    pub high_water: Option<u64>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct CrawlSummary {
    pub scanned_articles: usize,
    pub inserted: usize,
    pub ignored: usize,
    pub unresolved: usize,
    pub unresolved_stats: OverviewUnresolvedStats,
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

fn parse_candidate(row: OverviewRow, now_utc: i64) -> Result<CrawlCandidate, ContractError> {
    let subj = String::from_utf8_lossy(&row.subject).into_owned();
    let parsed = parse_binary_subject(&subj);
    let date_str = String::from_utf8_lossy(&row.date);
    let post_date_utc = parse_rfc5322_date_utc(&date_str);

    let article_num = i64::try_from(row.number.article_number)
        .map_err(|_| ContractError::Persistence("article number overflow".into()))?;
    let decl = i64::try_from(row.bytes)
        .map_err(|_| ContractError::Persistence("declared bytes overflow".into()))?;

    Ok(CrawlCandidate {
        message_id: Some(row.message_id),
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

async fn fetch_chunk(
    client: &mut Client,
    scope: ScopedArticleNumber,
    range: Range,
    now: i64,
    stop: Arc<AtomicBool>,
) -> Result<Fetched, ContractError> {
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
    let rows = parse.await.map_err(worker_error)??;
    let stream = stream.map_err(nntp_err)?;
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

// The writer owns leases from claim through commit. Closing the command channel
// also releases them when the caller drops the crawl future or a fetch fails.
struct Writer<'a> {
    db: &'a SqliteCatalog,
    epoch: EpochId,
    owner: String,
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
                claimed.push((lo, hi));
            }
        }
        Ok(claimed)
    }

    fn release(&mut self, range: Range) -> Result<(), ContractError> {
        self.db
            .release_crawl_lease(self.epoch, range.0, range.1, &self.owner)?;
        self.leased.remove(&range);
        Ok(())
    }

    fn renew_for_commit(&self, ranges: &[Range]) -> Result<(), ContractError> {
        let mut db = self.db.lock()?;
        let tx = db.conn.transaction().map_err(worker_error)?;
        {
            let mut renew = tx
                .prepare_cached(
                    "UPDATE crawl_range_leases SET expires_at_utc=unixepoch()+?1
                 WHERE epoch_id=?2 AND range_start=?3 AND range_end=?4 AND owner_token=?5",
                )
                .map_err(worker_error)?;
            for &(lo, hi) in ranges {
                let renewed = renew
                    .execute(rusqlite::params![
                        LEASE_TTL_SECS,
                        self.epoch.get(),
                        lo as i64,
                        hi as i64,
                        self.owner
                    ])
                    .map_err(worker_error)?;
                if renewed != 1 {
                    return Err(worker_error(format!("lost crawl lease for {lo}..={hi}")));
                }
            }
        }
        tx.commit().map_err(worker_error)
    }

    fn commit(&mut self, batch: Vec<Fetched>) -> Result<(u64, CrawlSummary), ContractError> {
        let mut summary = CrawlSummary::default();
        let mut done = 0;
        let mut ranges = Vec::new();
        let mut subranges = Vec::new();
        let mut rows = Vec::new();
        for chunk in batch {
            let (lo, hi) = chunk.range;
            done += hi - lo + 1;
            summary.high_water = Some(summary.high_water.unwrap_or(0).max(hi));
            merge_stats(&mut summary.unresolved_stats, chunk.stats);
            ranges.push(chunk.range);
            subranges.extend(chunk.subranges);
            rows.extend(chunk.rows);
        }
        // A fetch or its wait behind earlier chunks can outlive the initial lease.
        self.renew_for_commit(&ranges)?;
        // ingest_crawl_subranges checks the configured disk reserve, including
        // estimated DB and WAL growth, immediately before the transaction.
        let counts = self
            .db
            .ingest_crawl_subranges(self.epoch, &subranges, &rows)?;
        summary.scanned_articles = rows.len();
        summary.unresolved = summary.unresolved_stats.total as usize;
        summary.inserted = counts.inserted;
        summary.ignored = counts.ignored;
        for range in ranges {
            self.release(range)?;
        }
        self.commits += 1;
        if self.commits.is_multiple_of(32) {
            self.maintain()?;
        }
        Ok((done, summary))
    }

    fn maintain(&self) -> Result<(), ContractError> {
        self.db.passive_checkpoint_if_needed(4096)?;
        self.db.coalesce_adjacent_crawl_ranges(self.epoch)?;
        Ok(())
    }
}

impl Drop for Writer<'_> {
    fn drop(&mut self) {
        for (lo, hi) in std::mem::take(&mut self.leased) {
            if let Err(err) = self.db.release_crawl_lease(self.epoch, lo, hi, &self.owner) {
                tracing::error!(%err, lo, hi, "unable to release crawl lease");
            }
        }
    }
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

struct CrawlPlan {
    retries: VecDeque<Range>,
    low: u64,
    high: u64,
    backward: Option<u64>,
    batch: u64,
    total: u64,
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
            low: start,
            high: end,
            backward: None,
            batch,
            total: 0,
        };
        if start > end {
            return Ok(plan);
        }
        let covered = w.db.covered_ranges(w.epoch, start, end)?;
        if !explicit && opt.direction == CrawlDirection::Backward {
            let count = opt.backfill_count.unwrap_or(DEFAULT_INITIAL_CRAWL_WINDOW);
            plan.backward = Some(count);
            plan.total = count.min(covered.first().map_or(end - start + 1, |r| r.0 - start));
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
        if !explicit && let Some(window) = opt.initial_window.filter(|&n| n > 0) {
            let floor = end.saturating_sub(window - 1).max(start);
            start = covered.first().map_or(floor, |r| floor.min(r.0));
        }
        plan.low = start;
        let occupied: u64 = covered
            .iter()
            .filter(|r| r.1 >= start)
            .map(|r| r.1 - r.0.max(start) + 1)
            .sum();
        plan.total += end - start + 1 - occupied;
        Ok(plan)
    }

    // Bound both planning memory and live leases even for a billions-of-articles group.
    async fn page(&mut self, writer: &CatalogWriter) -> Result<VecDeque<Range>, ContractError> {
        const PAGE: usize = 64;
        let mut page = VecDeque::new();
        while let Some((lo, end)) = self.retries.pop_front() {
            let hi = lo.saturating_add(self.batch - 1).min(end);
            page.push_back((lo, hi));
            if hi < end {
                self.retries.push_front((hi + 1, end));
            }
            if page.len() == PAGE {
                break;
            }
        }
        if !page.is_empty() || self.low > self.high {
            return Ok(page);
        }
        let (lo, hi, batch, backward) = (self.low, self.high, self.batch, self.backward);
        let chunks = writer
            .call(move |w| match backward {
                Some(count) => w.db.plan_backward_ranges(
                    w.epoch,
                    lo,
                    hi,
                    count.min(batch * PAGE as u64),
                    batch,
                ),
                None => {
                    w.db.plan_missing_forward_ranges(w.epoch, lo, hi, batch, PAGE)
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
        Ok(chunks.into())
    }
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

    async fn clients(&self, first: Client, desired: usize) -> Result<Vec<Client>, ContractError> {
        let mut clients = vec![first];
        if desired <= 1 {
            return Ok(clients);
        }
        // Pool capacity can differ from the durable endpoint setting. Probe actual
        // permits once and leave the last spare connection available to downloads.
        let mut spare = None;
        while clients.len() < desired {
            self.check_cancel()?;
            let Ok(result) =
                tokio::time::timeout(Duration::from_millis(250), self.pool.acquire()).await
            else {
                break;
            };
            let Ok(next) = result else { break };
            if let Some(mut extra) = spare.replace(next) {
                extra
                    .group(self.group, self.group_id, self.epoch)
                    .await
                    .map_err(nntp_err)?;
                clients.push(extra);
            }
        }
        Ok(clients)
    }

    async fn run(
        &self,
        writer: CatalogWriter,
        mut progress: impl FnMut(CrawlProgress),
    ) -> Result<CrawlSummary, ContractError> {
        self.check_cancel()?;
        let mut first = self.pool.acquire().await.map_err(nntp_err)?;
        let info = first
            .group(self.group, self.group_id, self.epoch)
            .await
            .map_err(nntp_err)?;
        let (low, high) = (info.low.article_number, info.high.article_number);
        let mut summary = CrawlSummary::default();
        if info.count == 0 || high == 0 || low > high {
            progress(CrawlProgress::default());
            return Ok(summary);
        }
        let (batch, options) = (self.batch, self.options);
        let mut plan = writer
            .call(move |w| CrawlPlan::new(w, low, high, batch, options))
            .await?;
        let mut page = plan.page(&writer).await?;
        let total = plan.total;
        progress(CrawlProgress {
            total,
            ..Default::default()
        });
        let mut done = 0;
        let mut clients = self
            .clients(
                first,
                options
                    .max_fetch_workers
                    .unwrap_or(4)
                    .clamp(1, 4)
                    .min(page.len()),
            )
            .await?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let mut report = |len, delta: CrawlSummary| {
            done += len;
            summary.scanned_articles += delta.scanned_articles;
            summary.inserted += delta.inserted;
            summary.ignored += delta.ignored;
            summary.unresolved += delta.unresolved;
            summary.high_water = summary.high_water.max(delta.high_water);
            merge_stats(&mut summary.unresolved_stats, delta.unresolved_stats);
            progress(CrawlProgress {
                done,
                total,
                scanned_articles: summary.scanned_articles,
                inserted: summary.inserted,
                high_water: summary.high_water,
            });
        };
        while !page.is_empty() {
            self.check_cancel()?;
            let wave = page.drain(..clients.len().min(page.len())).collect();
            let claimed = writer.call(move |w| w.claim(wave)).await?;
            let mut fetches = JoinSet::new();
            for (index, range) in claimed.into_iter().enumerate() {
                self.check_cancel()?;
                let mut client = clients.pop().expect("one client per claimed chunk");
                let stop = self.stop.clone();
                let scope = info.low;
                fetches.spawn(async move {
                    let chunk = fetch_chunk(&mut client, scope, range, now, stop).await?;
                    Ok::<_, ContractError>((index, client, chunk))
                });
            }
            // Publish completed prefixes in dispatch order, including backward
            // pages. A crash cannot move the backfill floor past unfinished work.
            let mut ready = std::collections::BTreeMap::new();
            let mut next = 0;
            let mut pending = Vec::new();
            let mut rows = 0;
            let mut flush_at = None;
            while !fetches.is_empty() {
                let completion = if let Some(deadline) = flush_at {
                    tokio::time::timeout_at(deadline, fetches.join_next())
                        .await
                        .ok()
                        .flatten()
                } else {
                    fetches.join_next().await
                };
                if let Some(result) = completion {
                    let (index, client, chunk) = result.map_err(worker_error)??;
                    clients.push(client);
                    ready.insert(index, chunk);
                }
                while let Some(chunk) = ready.remove(&next) {
                    if rows + chunk.rows.len() > MAX_INGEST_BATCH && !pending.is_empty() {
                        let batch = std::mem::take(&mut pending);
                        let (len, delta) = writer.call(move |w| w.commit(batch)).await?;
                        report(len, delta);
                        rows = 0;
                        flush_at = None;
                    }
                    rows += chunk.rows.len();
                    pending.push(chunk);
                    next += 1;
                    flush_at.get_or_insert_with(|| {
                        tokio::time::Instant::now() + Duration::from_millis(100)
                    });
                }
                if !pending.is_empty()
                    && (rows >= 5_000
                        || fetches.is_empty()
                        || flush_at.is_some_and(|at| tokio::time::Instant::now() >= at))
                {
                    self.check_cancel()?;
                    let batch = std::mem::take(&mut pending);
                    let (len, delta) = writer.call(move |w| w.commit(batch)).await?;
                    report(len, delta);
                    rows = 0;
                    flush_at = None;
                }
            }
            if page.is_empty() {
                page = plan.page(&writer).await?;
            }
        }
        writer
            .call(|w| {
                if w.commits > 0 {
                    w.maintain()?;
                    w.db.optimize_catalog()?;
                }
                Ok(())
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
