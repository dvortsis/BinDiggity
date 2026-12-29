//! Which files are looked into to find out what they are, and what became of them.
//!
//! Most scrambled files are single pieces of large uploads, about which nothing can be found out.
//! So the known files are gone through once, newest first, and only those that can be an NZB, the
//! list of a repair set or the first volume of an archive are put in a queue. New files follow as
//! they arrive. `unscramble::checker` takes files from the queue, reads their first article and
//! hands in what it found, which may give them another type and name (`content_names`).

use super::SqliteCatalog;
use super::read::content_type;
use super::repository::persistence;
use crate::jobs::crawl::classify_subject;
use crate::unscramble::contents::Format;
use crate::unscramble::names::{is_empty_nzb_name, is_scrambled, random_stem, stem};
use bindiggity_contracts::{ContentType, ContractError, FileId};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// Belongs to this catalog's file IDs, so settings backups leave it out.
pub(crate) const PROGRESS_KEY: &str = "catalog_content_search";
/// Raise this when other files are worth a look, and every catalog is gone through again.
const RULES: u32 = 1;
/// File IDs that are looked at together.
const WINDOW: i64 = 8_192;
/// Saved copies that are looked at together.
const COPIES: i64 = 500;

/// Smaller posts are messages.
const LEAST_BYTES: i64 = 700;
/// Most NZB files are smaller than this.
const SMALL_BYTES: i64 = 200_000;
/// Larger single articles are almost always full pieces of something larger.
const FULL_ARTICLE_BYTES: i64 = 690_000;
/// A file in more parts than this is no NZB.
const SMALL_PARTS: u32 = 10;
/// The first part of a file whose size nobody told.
const PART_BYTES: i64 = 750_000;
/// So many files of the same size in one window are pieces of something larger.
const SAME_SIZE: usize = 12;
/// A newsgroup in which so many checks have found nothing is left alone.
const GIVE_UP_AFTER: i64 = 1_000;

/// Why a file waits for a look into it, in the order in which that happens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// It is on the disk already, so nothing has to be fetched.
    Saved,
    /// An .nzb file with no name, or a random one.
    Nzb,
    /// A file without a type that is as small as most NZB files.
    Small,
    /// The list of a repair set, which has the real names of an archive's volumes.
    Repair,
    /// The first volume of an archive with a random name.
    Volume,
    /// A file without a type that is larger. Few of these can be told anything about.
    Large,
}

impl Stage {
    pub const ALL: [Self; 6] = [
        Self::Saved,
        Self::Nzb,
        Self::Small,
        Self::Repair,
        Self::Volume,
        Self::Large,
    ];

    fn of(number: i64) -> Option<Self> {
        Self::ALL.into_iter().find(|stage| *stage as i64 == number)
    }

    /// Whether nothing is known about these files, so that a newsgroup may have none worth a look.
    fn is_guess(self) -> bool {
        matches!(self, Self::Small | Self::Large)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Progress {
    rules: u32,
    /// Files up to this one have been there when this began. Those above it are new.
    top: i64,
    /// Files from this one up to `top` have been looked at.
    below: i64,
    /// Where this began, to tell how much is left.
    first_top: i64,
    /// Saved copies up to this one have been looked at.
    copy: i64,
}

/// How far the search for files worth a look is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Search {
    pub finished: bool,
    /// From 0 to 1.
    pub done: f64,
}

/// What waits, and what the checks of one stage have brought.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct StageCounts {
    pub waiting: u64,
    pub waiting_bytes: u64,
    pub checked: u64,
    pub found: u64,
    /// Waiting in newsgroups that are left alone.
    pub left_out: u64,
    pub left_out_groups: u64,
}

/// A file to look into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub file: FileId,
    pub stage: Option<Stage>,
    /// Of the article with the start of the file.
    pub message_id: Option<String>,
    /// About how much has to be fetched.
    pub bytes: u64,
    pub post_date_utc: Option<i64>,
}

fn progress(db: &Connection) -> Result<Option<Progress>, ContractError> {
    let stored = crate::settings::read::<Progress>(db, PROGRESS_KEY)?;
    Ok(stored.filter(|progress| progress.rules == RULES))
}

struct Entry {
    file: i64,
    stage: Stage,
    bytes: i64,
}

/// What a window of file IDs holds.
#[derive(Default)]
struct Window {
    entries: Vec<Entry>,
    /// Later volumes of posts whose real title is known by now.
    titles: Vec<String>,
}

/// Whether this is the volume that tells what the others hold.
fn is_first_volume(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let Some((base, extension)) = name.rsplit_once('.') else {
        return false;
    };
    let is_one =
        |text: &str| text.ends_with('1') && text[..text.len() - 1].bytes().all(|b| b == b'0');
    match extension {
        "rar" => {
            let part = base
                .rsplit_once('.')
                .and_then(|(_, last)| last.strip_prefix("part"))
                .filter(|part| part.bytes().all(|b| b.is_ascii_digit()));
            part.is_none_or(is_one)
        }
        "zip" | "7z" | "tar" | "gz" => true,
        _ => is_one(extension) && (base.ends_with(".7z") || base.ends_with(".zip")),
    }
}

/// The stage of a file by its name alone, or `None` where its name says enough.
fn stage_of_name(kind: ContentType, name: Option<&str>) -> Option<Stage> {
    let scrambled = name.is_none_or(is_scrambled);
    match kind {
        ContentType::Nzb if name.is_none_or(is_empty_nzb_name) => Some(Stage::Nzb),
        ContentType::Archives if scrambled => {
            let name = name?;
            if name.to_ascii_lowercase().ends_with(".par2") {
                let volume = name.len() - ".par2".len();
                (stem(name).len() == volume).then_some(Stage::Repair)
            } else {
                is_first_volume(name).then_some(Stage::Volume)
            }
        }
        _ => None,
    }
}

fn first_part(db: &Connection, file: i64) -> rusqlite::Result<Option<(Vec<u8>, Option<i64>)>> {
    db.prepare_cached(
        "SELECT a.raw_subject,a.declared_bytes FROM file_segments s
         CROSS JOIN articles a ON a.article_id=s.article_id
         WHERE s.file_id=?1 AND s.variant_id=1 AND s.part_number=1",
    )?
    .query_row([file], |r| {
        Ok((r.get_ref(0)?.as_bytes()?.to_vec(), r.get(1)?))
    })
    .optional()
}

/// The files with IDs above `after` and up to `until` that are worth a look.
fn look_through(db: &Connection, after: i64, until: i64) -> rusqlite::Result<Window> {
    let mut window = Window::default();
    let mut large = Vec::new();
    let mut in_parts = Vec::new();
    let mut titles = db.prepare("SELECT 1 FROM content_titles WHERE posted_stem=?1")?;
    let mut files = db.prepare(
        "SELECT file_id,content_type,display_filename,known_bytes,single_part FROM files
         WHERE file_id>?1 AND file_id<=?2 ORDER BY file_id",
    )?;
    let mut rows = files.query([after, until])?;
    while let Some(row) = rows.next()? {
        let file: i64 = row.get(0)?;
        let kind = content_type(row)?;
        let bytes: Option<i64> = row.get(3)?;
        if kind != ContentType::Unidentified {
            if !matches!(kind, ContentType::Archives | ContentType::Nzb) {
                continue;
            }
            let name: Option<String> = row.get(2)?;
            let stage = stage_of_name(kind, name.as_deref());
            let posted = (name.as_deref())
                .filter(|_| kind == ContentType::Archives)
                .and_then(random_stem);
            if let Some(posted) = posted
                && titles.exists([posted])?
            {
                window.titles.push(posted.to_owned());
            } else if let Some(stage) = stage {
                let bytes = bytes.unwrap_or(PART_BYTES);
                window.entries.push(Entry { file, stage, bytes });
            }
        } else if row.get::<_, bool>(4)? {
            match bytes {
                Some(bytes @ LEAST_BYTES..=SMALL_BYTES) => {
                    let stage = Stage::Small;
                    window.entries.push(Entry { file, stage, bytes });
                }
                Some(bytes) if bytes > SMALL_BYTES && bytes < FULL_ARTICLE_BYTES => {
                    large.push((file, bytes));
                }
                _ => {}
            }
        } else {
            in_parts.push(file);
        }
    }
    let mut sizes: HashMap<i64, usize> = HashMap::new();
    for (_, bytes) in &large {
        *sizes.entry(bytes / 1024).or_default() += 1;
    }
    large.retain(|(_, bytes)| sizes[&(bytes / 1024)] < SAME_SIZE);
    window
        .entries
        .extend(large.into_iter().map(|(file, bytes)| Entry {
            file,
            stage: Stage::Large,
            bytes,
        }));
    for file in in_parts {
        // Without its first part, nothing tells what it is.
        let Some((subject, bytes)) = first_part(db, file)? else {
            continue;
        };
        let parts = classify_subject(&subject, None).total_parts;
        window.entries.push(Entry {
            file,
            stage: if parts <= SMALL_PARTS {
                Stage::Small
            } else {
                Stage::Large
            },
            bytes: bytes.unwrap_or(PART_BYTES),
        });
    }
    window.titles.sort_unstable();
    window.titles.dedup();
    Ok(window)
}

/// Saved copies of files that nothing is known about. They are read from the disk.
fn saved_copies(db: &Connection, after: i64) -> rusqlite::Result<(Vec<Entry>, Option<i64>)> {
    let mut copies = db.prepare(
        "SELECT f.file_id,f.content_type,f.display_filename,c.local_copy_id
         FROM local_copies c CROSS JOIN files f ON f.file_id=c.file_id
         WHERE c.local_copy_id>?1 AND c.state='finalized' ORDER BY c.local_copy_id LIMIT ?2",
    )?;
    let mut rows = copies.query([after, COPIES])?;
    let mut entries = Vec::new();
    let mut last = None;
    while let Some(row) = rows.next()? {
        last = Some(row.get(3)?);
        let kind = content_type(row)?;
        let name: Option<String> = row.get(2)?;
        let unknown = match kind {
            ContentType::Unidentified => true,
            ContentType::Nzb => name.as_deref().is_none_or(is_empty_nzb_name),
            ContentType::Archives => name.as_deref().is_none_or(is_scrambled),
            ContentType::Photos | ContentType::Videos => false,
        };
        if unknown {
            entries.push(Entry {
                file: row.get(0)?,
                stage: Stage::Saved,
                bytes: 0,
            });
        }
    }
    Ok((entries, last))
}

fn add_waiting(
    tx: &Connection,
    (stage, group): (i64, i64),
    files: i64,
    bytes: i64,
) -> rusqlite::Result<()> {
    tx.prepare_cached(
        "INSERT INTO content_yield(stage,group_id,waiting,waiting_bytes) VALUES(?1,?2,max(?3,0),max(?4,0))
         ON CONFLICT(stage,group_id) DO UPDATE SET waiting=max(waiting+?3,0),
            waiting_bytes=max(waiting_bytes+?4,0)",
    )?
    .execute(params![stage, group, files, bytes])
    .map(drop)
}

/// Stage, newsgroup and size of a file that was in the queue.
fn delete_from_queue(tx: &Connection, file: i64) -> rusqlite::Result<Option<(i64, i64, i64)>> {
    tx.prepare_cached("DELETE FROM content_queue WHERE file_id=?1 RETURNING stage,group_id,bytes")?
        .query_row([file], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()
}

/// Takes a file out of the queue, and says for which stage and newsgroup it waited.
pub(super) fn leave_queue(tx: &Connection, file: i64) -> rusqlite::Result<Option<(i64, i64)>> {
    let left = delete_from_queue(tx, file)?;
    if let Some((stage, group, bytes)) = left {
        add_waiting(tx, (stage, group), -1, -bytes)?;
    }
    Ok(left.map(|(stage, group, _)| (stage, group)))
}

/// Puts files in the queue. One that has been looked into stays out, unless its article was not
/// there and it has been saved since.
fn enqueue(tx: &Transaction<'_>, entries: &[Entry]) -> rusqlite::Result<usize> {
    let mut known = tx.prepare("SELECT found FROM content_checks WHERE file_id=?1")?;
    let mut group = tx.prepare("SELECT min(group_id) FROM file_groups WHERE file_id=?1")?;
    let mut insert = tx.prepare(
        "INSERT INTO content_queue(file_id,stage,group_id,bytes)
         SELECT ?1,?2,?3,?4 WHERE EXISTS (SELECT 1 FROM files WHERE file_id=?1)",
    )?;
    let mut totals: BTreeMap<(i64, i64), (i64, i64)> = BTreeMap::new();
    let mut added = 0;
    for entry in entries {
        let found: Option<Option<String>> =
            known.query_row([entry.file], |r| r.get(0)).optional()?;
        let may_differ = entry.stage == Stage::Saved
            && matches!(&found, Some(Some(found)) if found == MISSING || found == UNREADABLE);
        if found.is_some() && !may_differ {
            continue;
        }
        // It may be in these entries twice, so the totals are not written before the end.
        if let Some((stage, group, bytes)) = delete_from_queue(tx, entry.file)? {
            let total = totals.entry((stage, group)).or_default();
            total.0 -= 1;
            total.1 -= bytes;
        }
        let group = group
            .query_row([entry.file], |r| r.get::<_, Option<i64>>(0))?
            .unwrap_or(0);
        let stage = entry.stage as i64;
        if insert.execute(params![entry.file, stage, group, entry.bytes])? > 0 {
            let total = totals.entry((stage, group)).or_default();
            total.0 += 1;
            total.1 += entry.bytes;
            added += 1;
        }
    }
    for (place, (files, bytes)) in totals {
        add_waiting(tx, place, files, bytes)?;
    }
    Ok(added)
}

/// In `content_checks.found`, beside the names of the formats.
pub(super) const MISSING: &str = "missing";
pub(super) const UNREADABLE: &str = "unreadable";

/// Newsgroups with files of this stage, and whether they are left alone.
fn groups_of(db: &Connection, stage: Stage) -> rusqlite::Result<Vec<(i64, bool)>> {
    db.prepare_cached(
        "SELECT group_id,?2 AND found=0 AND checked>=?3 FROM content_yield
         WHERE stage=?1 AND waiting>0",
    )?
    .query_map(
        params![stage as i64, stage.is_guess(), GIVE_UP_AFTER],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?
    .collect()
}

fn candidate(row: &Row<'_>) -> rusqlite::Result<Candidate> {
    Ok(Candidate {
        file: FileId(row.get(0)?),
        stage: row.get::<_, Option<i64>>(1)?.and_then(Stage::of),
        message_id: row.get(2)?,
        bytes: row.get::<_, Option<i64>>(3)?.unwrap_or(0).unsigned_abs(),
        post_date_utc: row.get(4)?,
    })
}

impl SqliteCatalog {
    /// Looks for files worth a look among the next ones, in one short read and one short write.
    /// New files come first. Says whether all have been gone through. While a crawl is running,
    /// the newest files wait, because the crawl may not have come to their first parts yet.
    pub fn content_search_step(&self, crawling: bool) -> Result<Search, ContractError> {
        let (before, top) = self.with_reader(|db| {
            let top: Option<i64> = db
                .query_row("SELECT max(file_id) FROM files", [], |r| r.get(0))
                .map_err(persistence)?;
            let growing = if crawling { WINDOW } else { 0 };
            Ok((progress(db)?, (top.unwrap_or(0) - growing).max(0)))
        })?;
        let before = before.unwrap_or(Progress {
            rules: RULES,
            top,
            below: top,
            first_top: top,
            copy: 0,
        });
        // A removed newsgroup may have taken the last files with it.
        let above = before.top < top;
        let (after, until) = if above {
            (before.top, top.min(before.top + WINDOW))
        } else {
            ((before.below - WINDOW).max(0), before.below)
        };
        let (mut found, copies, last_copy) = self.with_reader(|db| {
            let (copies, last_copy) = saved_copies(db, before.copy).map_err(persistence)?;
            let found = look_through(db, after, until).map_err(persistence)?;
            Ok((found, copies, last_copy))
        })?;
        let now = Progress {
            top: if above { until } else { before.top },
            below: if above { before.below } else { after },
            copy: last_copy.unwrap_or(before.copy),
            ..before
        };
        let search = Search {
            finished: now.below == 0 && now.top >= top && last_copy.is_none(),
            done: 1.0 - now.below as f64 / now.first_top.max(1) as f64,
        };
        if after == until && last_copy.is_none() {
            return Ok(search);
        }
        // Last, because a file is in the queue once and the disk is the better place to read it.
        found.entries.extend(copies);
        let mut handle = self.lock_after_others()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        enqueue(&tx, &found.entries).map_err(persistence)?;
        for title in &found.titles {
            tx.prepare_cached("UPDATE content_titles SET waiting=1 WHERE posted_stem=?1")
                .and_then(|mut q| q.execute([title]))
                .map_err(persistence)?;
        }
        let json = serde_json::to_string(&now).map_err(persistence)?;
        crate::settings::write(&tx, PROGRESS_KEY, &json)?;
        tx.commit().map_err(persistence)?;
        Ok(search)
    }

    /// How far [`Self::content_search_step`] is, without going on with it.
    pub fn content_search(&self) -> Result<Search, ContractError> {
        self.with_reader(|db| {
            let top: Option<i64> = db
                .query_row("SELECT max(file_id) FROM files", [], |r| r.get(0))
                .map_err(persistence)?;
            Ok(match progress(db)? {
                Some(now) => Search {
                    finished: now.below == 0 && now.top >= top.unwrap_or(0),
                    done: 1.0 - now.below as f64 / now.first_top.max(1) as f64,
                },
                None => Search {
                    finished: top.is_none(),
                    done: 0.0,
                },
            })
        })
    }

    /// The next files to look into: the most promising stage first, and in it the newest files
    /// of each newsgroup in turn, so that a very large one does not keep the others waiting.
    pub fn next_content_checks(
        &self,
        stages: &[Stage],
        limit: usize,
        without: &[FileId],
    ) -> Result<Vec<Candidate>, ContractError> {
        for &stage in stages {
            let (candidates, empty) = self.with_reader(|db| {
                let groups = groups_of(db, stage).map_err(persistence)?;
                let mut next = db
                    .prepare(
                        "SELECT q.file_id,q.stage,a.message_id,q.bytes,f.post_date_utc FROM content_queue q
                         JOIN files f ON f.file_id=q.file_id
                         LEFT JOIN file_segments s ON s.file_id=q.file_id AND s.variant_id=1 AND s.part_number=1
                         LEFT JOIN articles a ON a.article_id=s.article_id
                         WHERE q.stage=?1 AND q.group_id=?2 ORDER BY q.file_id DESC LIMIT ?3",
                    )
                    .map_err(persistence)?;
                let mut lists = Vec::new();
                let mut empty = Vec::new();
                for (group, left_alone) in groups {
                    if left_alone {
                        continue;
                    }
                    let most = (limit + without.len()) as i64;
                    let list: Vec<Candidate> = next
                        .query_map(params![stage as i64, group, most], candidate)
                        .and_then(Iterator::collect)
                        .map_err(persistence)?;
                    if list.is_empty() {
                        empty.push(group);
                    }
                    let wanted = |c: &Candidate| !without.contains(&c.file);
                    lists.push(list.into_iter().filter(wanted).collect::<Vec<_>>().into_iter());
                }
                let mut candidates = Vec::new();
                while candidates.len() < limit {
                    let before = candidates.len();
                    candidates.extend(lists.iter_mut().filter_map(Iterator::next));
                    if candidates.len() == before {
                        break;
                    }
                }
                candidates.truncate(limit);
                Ok((candidates, empty))
            })?;
            if !empty.is_empty() {
                // The files were deleted meanwhile, with their places in the queue.
                let handle = self.lock_after_others()?;
                for group in empty {
                    handle
                        .conn
                        .execute(
                            "UPDATE content_yield SET waiting=0,waiting_bytes=0
                             WHERE stage=?1 AND group_id=?2 AND NOT EXISTS (
                                SELECT 1 FROM content_queue WHERE stage=?1 AND group_id=?2)",
                            params![stage as i64, group],
                        )
                        .map_err(persistence)?;
                }
            }
            if !candidates.is_empty() {
                return Ok(candidates);
            }
        }
        Ok(Vec::new())
    }

    /// The same for files that the user chose. Those that no longer exist are left out.
    pub fn content_candidates(&self, files: &[FileId]) -> Result<Vec<Candidate>, ContractError> {
        self.with_reader(|db| {
            let mut find = db
                .prepare(
                    "SELECT f.file_id,q.stage,a.message_id,coalesce(a.declared_bytes,f.known_bytes,?2),f.post_date_utc
                     FROM files f LEFT JOIN content_queue q ON q.file_id=f.file_id
                     LEFT JOIN file_segments s ON s.file_id=f.file_id AND s.variant_id=1 AND s.part_number=1
                     LEFT JOIN articles a ON a.article_id=s.article_id WHERE f.file_id=?1",
                )
                .map_err(persistence)?;
            let mut found = Vec::new();
            for file in files {
                found.extend(
                    find.query_row(params![file.get(), PART_BYTES], candidate)
                        .optional()
                        .map_err(persistence)?,
                );
            }
            Ok(found)
        })
    }

    /// Whether a crawl is running, and whether a download is.
    pub fn running_transfers(&self) -> Result<(bool, bool), ContractError> {
        self.with_reader(|db| {
            db.prepare_cached(
                "SELECT coalesce(max(kind='header_crawl'),0),
                        coalesce(max(kind IN ('file_download','file_retrieve')),0)
                 FROM durable_jobs WHERE state='running'",
            )
            .and_then(|mut q| q.query_row([], |r| Ok((r.get(0)?, r.get(1)?))))
            .map_err(persistence)
        })
    }

    /// What waits and what was found so far, by stage.
    pub fn content_stages(&self) -> Result<Vec<(Stage, StageCounts)>, ContractError> {
        self.with_reader(|db| {
            let mut counts = Stage::ALL.map(|stage| (stage, StageCounts::default()));
            let mut rows = db
                .prepare("SELECT stage,waiting,waiting_bytes,checked,found FROM content_yield")
                .map_err(persistence)?;
            let mut rows = rows.query([]).map_err(persistence)?;
            while let Some(row) = rows.next().map_err(persistence)? {
                let number = |at| {
                    row.get::<_, i64>(at)
                        .map(i64::unsigned_abs)
                        .map_err(persistence)
                };
                let stage: i64 = row.get(0).map_err(persistence)?;
                let Some((stage, sum)) =
                    usize::try_from(stage).ok().and_then(|n| counts.get_mut(n))
                else {
                    continue;
                };
                let (waiting, checked, found) = (number(1)?, number(3)?, number(4)?);
                sum.checked += checked;
                sum.found += found;
                if stage.is_guess() && found == 0 && checked >= GIVE_UP_AFTER as u64 && waiting > 0
                {
                    sum.left_out += waiting;
                    sum.left_out_groups += 1;
                } else {
                    sum.waiting += waiting;
                    sum.waiting_bytes += number(2)?;
                }
            }
            Ok(counts.to_vec())
        })
    }
}

/// Counts a check for the newsgroup in which the file waited.
pub(super) fn count_check(
    tx: &Connection,
    (stage, group): (i64, i64),
    found: bool,
) -> rusqlite::Result<()> {
    tx.prepare_cached(
        "UPDATE content_yield SET checked=checked+1,found=found+?3 WHERE stage=?1 AND group_id=?2",
    )?
    .execute(params![stage, group, found])
    .map(drop)
}

/// Whether such a file is one that is looked for.
pub(super) fn is_find(format: Format) -> bool {
    format.content_type().is_some()
}

#[cfg(test)]
#[path = "content_checks_tests.rs"]
pub(super) mod tests;
