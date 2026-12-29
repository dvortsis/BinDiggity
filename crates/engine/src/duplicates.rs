//! Duplicate evidence and the optional download history (CFW-013).
//!
//! Each fact is reported on its own. A matching name, size or subject only makes a file a possible
//! repost. Only equal verified content hashes mean the same bytes. Nothing here changes a file,
//! hides it, or prevents a download.

use crate::catalog::SqliteCatalog;
use crate::jobs::coordinator::record_evidence;
use crate::policies::evaluate_permissions;
use crate::settings;
use crate::storage::{PrivateRootManager, open_managed_file};
use bindiggity_contracts::{ContractError, FileId};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

pub const MAX_STATUS_FILES: usize = 500;
/// Finished downloads remembered while the history is on. The oldest are forgotten first.
pub const MAX_HISTORY: i64 = 100_000;
const HISTORY_KEY: &str = "download_history";
/// Reported matches of each kind.
const MATCH_LIMIT: usize = 20;
/// Files read to find those matches, some of which can be hidden.
const MATCH_SCAN: i64 = 200;

fn persistence(err: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(err.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalCopyFact {
    Present,
    /// A file is at the recorded path, but it is no longer the file that was downloaded.
    Modified,
    Missing,
}

/// What the opt-in history can say about one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HistoryFact {
    /// The history is off, so nothing is known about earlier downloads.
    Off,
    /// The same source or the same bytes were downloaded at this time.
    Completed { completed_at_utc: i64 },
    /// No record since this time. An earlier download could have been forgotten.
    NoRecord { since_utc: i64 },
}

/// A downloaded copy that is on the disk, and what the page needs to open it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SavedCopy {
    /// A string, because JavaScript cannot hold every number.
    pub local_copy_id: String,
    pub managed_rel_path: String,
    pub openable: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct FileStatus {
    pub file_id: FileId,
    pub queued: bool,
    pub local_copy: Option<LocalCopyFact>,
    /// The copy in the downloads folder. Absent when that file is missing or was replaced.
    pub saved: Option<SavedCopy>,
    pub history: HistoryFact,
    /// Files with an equal key share their first article, so they are the same post.
    pub source_key: Option<String>,
    /// Files with an equal key had the same verified content.
    pub content_key: Option<String>,
    /// Size of the posts, for a file whose own size is not known yet. The encoding adds a few percent.
    pub posted_bytes: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchKind {
    SameSource,
    SameBytes,
    PossibleRepost,
}

#[derive(Clone, Debug, Serialize)]
pub struct DuplicateMatch {
    pub file_id: FileId,
    pub kind: MatchKind,
    pub display_filename: Option<String>,
    pub normalized_sender: Option<String>,
    pub post_date_utc: Option<i64>,
    pub known_bytes: Option<i64>,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct DuplicateReport {
    pub status: FileStatus,
    pub matches: Vec<DuplicateMatch>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorySettings {
    pub enabled: bool,
    /// The history is complete from this moment on.
    pub since_utc: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct HistorySummary {
    #[serde(flatten)]
    pub settings: HistorySettings,
    pub entries: u64,
    pub max_entries: i64,
}

fn history_settings(db: &Connection) -> Result<HistorySettings, ContractError> {
    Ok(settings::read(db, HISTORY_KEY)?.unwrap_or_default())
}

fn write_history_settings(tx: &Connection, value: HistorySettings) -> Result<(), ContractError> {
    let json = serde_json::to_string(&value).map_err(persistence)?;
    settings::write(tx, HISTORY_KEY, &json)
}

/// The article that starts the file, and its Message-ID.
fn first_article(
    db: &Connection,
    file_id: FileId,
) -> Result<Option<(i64, Option<String>)>, ContractError> {
    db.prepare_cached(
        "SELECT a.article_id,a.message_id FROM file_segments s JOIN articles a USING(article_id)
         WHERE s.file_id=? ORDER BY s.variant_id,s.part_number LIMIT 1",
    )
    .and_then(|mut q| {
        q.query_row([file_id.get()], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
    })
    .map_err(persistence)
}

/// Message-IDs are unique across Usenet, so the first one identifies the post. The history keeps
/// only this hash.
fn source_digest(message_id: &str) -> String {
    blake3::hash(message_id.as_bytes()).to_hex().to_string()
}

fn local_copy(
    db: &Connection,
    root: Option<&PrivateRootManager>,
    file_id: FileId,
) -> Result<(Option<LocalCopyFact>, Option<SavedCopy>), ContractError> {
    let copies: Vec<(String, i64, String, i64)> = db
        .prepare_cached("SELECT managed_rel_path,byte_size,state,local_copy_id FROM local_copies WHERE file_id=?")
        .and_then(|mut q| {
            q.query_map([file_id.get()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect()
        })
        .map_err(persistence)?;
    let facts = copies.into_iter().map(|(path, size, state, id)| {
        // The recorded state can be older than the disk, so look at the file itself too.
        let on_disk = root.map(|root| {
            open_managed_file(root, &path)
                .ok()
                .flatten()
                .and_then(|file| file.metadata().ok())
        });
        let fact = match (state.as_str(), on_disk) {
            (_, Some(None)) | ("missing", None) => LocalCopyFact::Missing,
            ("modified", _) => LocalCopyFact::Modified,
            (_, Some(Some(meta))) if !meta.is_file() || meta.len() != size as u64 => {
                LocalCopyFact::Modified
            }
            _ => LocalCopyFact::Present,
        };
        let openable = crate::downloads::opens_directly(&path);
        let saved = SavedCopy {
            local_copy_id: id.to_string(),
            managed_rel_path: path,
            openable,
        };
        (fact, saved)
    });
    // One intact copy is enough.
    let best = facts.min_by_key(|(fact, _)| match fact {
        LocalCopyFact::Present => 0,
        LocalCopyFact::Modified => 1,
        LocalCopyFact::Missing => 2,
    });
    Ok(match best {
        Some((fact, saved)) => (
            Some(fact),
            (fact == LocalCopyFact::Present && saved.managed_rel_path.starts_with("downloads/"))
                .then_some(saved),
        ),
        None => (None, None),
    })
}

fn status(
    db: &Connection,
    root: Option<&PrivateRootManager>,
    history: HistorySettings,
    file_id: FileId,
) -> Result<FileStatus, ContractError> {
    let queued = db
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM durable_jobs WHERE dedupe_key=?
             AND state IN ('queued','running','paused'))",
        )
        .and_then(|mut q| q.query_row([format!("dl:{file_id}")], |r| r.get(0)))
        .map_err(persistence)?;
    let content_key: Option<String> = db
        .prepare_cached("SELECT blake3_hex FROM files WHERE file_id=?")
        .and_then(|mut q| q.query_row([file_id.get()], |r| r.get(0)).optional())
        .map_err(persistence)?
        .flatten();
    let article = first_article(db, file_id)?;
    let (local_copy, saved) = local_copy(db, root, file_id)?;
    let history = if history.enabled {
        let digest = article
            .as_ref()
            .and_then(|(_, message_id)| message_id.as_deref())
            .map(source_digest);
        let completed: Option<i64> = db
            .prepare_cached(
                "SELECT max(completed_at_utc) FROM completed_downloads
                 WHERE blake3_hex=?1 OR source_digest=?2",
            )
            .and_then(|mut q| q.query_row(params![content_key, digest], |r| r.get(0)))
            .map_err(persistence)?;
        completed.map_or(
            HistoryFact::NoRecord {
                since_utc: history.since_utc,
            },
            |completed_at_utc| HistoryFact::Completed { completed_at_utc },
        )
    } else {
        HistoryFact::Off
    };
    Ok(FileStatus {
        file_id,
        queued,
        local_copy,
        saved,
        history,
        source_key: article.map(|(id, _)| id.to_string()),
        content_key,
        posted_bytes: crate::catalog::posted_bytes(db, file_id)?,
    })
}

/// A name that says something. Short or numeric names repeat across unrelated posts.
fn distinctive_name(name: &str) -> Option<&str> {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    (stem.chars().filter(|c| c.is_alphabetic()).count() >= 6).then_some(name)
}

pub struct Duplicates<'a> {
    pub catalog: &'a SqliteCatalog,
    /// The private root that recorded download paths start from.
    pub root: Option<&'a PrivateRootManager>,
}

impl Duplicates<'_> {
    /// Facts for the files on one page. Unknown and hidden files are left out.
    pub fn statuses(&self, file_ids: &[FileId]) -> Result<Vec<FileStatus>, ContractError> {
        if file_ids.len() > MAX_STATUS_FILES {
            return Err(ContractError::InvalidQuery(format!(
                "at most {MAX_STATUS_FILES} files can be checked at once"
            )));
        }
        self.catalog.with_reader(|db| {
            let history = history_settings(db)?;
            let mut found = Vec::with_capacity(file_ids.len());
            for &id in file_ids {
                if evaluate_permissions(db, id).is_ok_and(|p| p.visible) {
                    found.push(status(db, self.root, history, id)?);
                }
            }
            Ok(found)
        })
    }

    /// Everything that suggests another visible file is the same as this one, with the reason.
    pub fn report(&self, file_id: FileId) -> Result<DuplicateReport, ContractError> {
        self.catalog.with_reader(|db| {
            if !evaluate_permissions(db, file_id)?.visible {
                return Err(ContractError::Unauthorized("file unavailable".into()));
            }
            let id = file_id.get();
            let status = status(db, self.root, history_settings(db)?, file_id)?;
            let mut matches: Vec<DuplicateMatch> = Vec::new();
            let mut add = |kind, sql: &str, args: &[&dyn rusqlite::ToSql], reason: &str| {
                let ids: Vec<i64> = db
                    .prepare_cached(sql)
                    .and_then(|mut q| q.query_map(args, |r| r.get(0))?.collect())
                    .map_err(persistence)?;
                let mut added = 0;
                for other in ids {
                    if added == MATCH_LIMIT
                        || matches.iter().any(|m| m.file_id.get() == other)
                        || !evaluate_permissions(db, FileId(other))?.visible
                    {
                        continue;
                    }
                    matches.push(
                        db.query_row(
                            "SELECT display_filename,normalized_sender,post_date_utc,known_bytes
                             FROM files WHERE file_id=?",
                            [other],
                            |r| {
                                Ok(DuplicateMatch {
                                    file_id: FileId(other),
                                    kind,
                                    display_filename: r.get(0)?,
                                    normalized_sender: r.get(1)?,
                                    post_date_utc: r.get(2)?,
                                    known_bytes: r.get(3)?,
                                    reason: reason.into(),
                                })
                            },
                        )
                        .map_err(persistence)?,
                    );
                    added += 1;
                }
                Ok::<_, ContractError>(())
            };
            if let Some(hash) = &status.content_key {
                add(
                    MatchKind::SameBytes,
                    "SELECT file_id FROM files WHERE blake3_hex=?1 AND file_id<>?2 LIMIT ?3",
                    &[hash, &id, &MATCH_SCAN],
                    "Both files were read in full and have the same BLAKE3 hash.",
                )?;
            }
            add(
                MatchKind::SameSource,
                "SELECT DISTINCT other.file_id FROM file_segments mine
                 JOIN file_segments other USING(article_id)
                 WHERE mine.file_id=?1 AND other.file_id<>?1 LIMIT ?2",
                &[&id, &MATCH_SCAN],
                "Both files are built from the same articles (same Message-ID).",
            )?;
            let (name, size): (Option<String>, Option<i64>) = db
                .query_row(
                    "SELECT display_filename,known_bytes FROM files WHERE file_id=?",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(persistence)?;
            if let (Some(name), Some(size)) = (name.as_deref().and_then(distinctive_name), size) {
                let phrase = format!("display_filename:\"{}\"", name.replace('"', "\"\""));
                add(
                    MatchKind::PossibleRepost,
                    "SELECT f.file_id FROM files_fts JOIN files f ON f.file_id=files_fts.rowid
                     WHERE files_fts MATCH ?1 AND f.file_id<>?2 AND lower(f.display_filename)=lower(?3)
                       AND abs(f.known_bytes-?4)*50<=?4 LIMIT ?5",
                    &[&phrase, &id, &name, &size, &MATCH_SCAN],
                    "The filename is the same and the posted size is within 2%. The contents were not compared.",
                )?;
            }
            Ok(DuplicateReport { status, matches })
        })
    }
}

pub struct DownloadHistory<'a>(pub &'a SqliteCatalog);

impl DownloadHistory<'_> {
    pub fn summary(&self) -> Result<HistorySummary, ContractError> {
        self.0.with_reader(|db| {
            let entries: i64 = db
                .query_row("SELECT count(*) FROM completed_downloads", [], |r| r.get(0))
                .map_err(persistence)?;
            Ok(HistorySummary {
                settings: history_settings(db)?,
                entries: entries as u64,
                max_entries: MAX_HISTORY,
            })
        })
    }

    /// Turning the history off also deletes it.
    pub fn set_enabled(&self, enabled: bool, now: i64) -> Result<(), ContractError> {
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        if history_settings(&tx)?.enabled == enabled {
            return Ok(());
        }
        clear(&tx)?;
        write_history_settings(
            &tx,
            HistorySettings {
                enabled,
                since_utc: now,
            },
        )?;
        let state = if enabled { "on" } else { "off" };
        record_evidence(
            &tx,
            "set_download_history",
            Some(HISTORY_KEY),
            None,
            Some(&enabled.to_string()),
            &format!("download history turned {state} by the user"),
        )
        .map_err(persistence)?;
        tx.commit().map_err(persistence)
    }

    /// Forgets every entry and keeps the history on, counting from now.
    pub fn clear(&self, now: i64) -> Result<(), ContractError> {
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let settings = history_settings(&tx)?;
        clear(&tx)?;
        write_history_settings(
            &tx,
            HistorySettings {
                since_utc: now,
                ..settings
            },
        )?;
        tx.commit().map_err(persistence)
    }

    /// Records a finished download when the history is on.
    pub fn record(
        &self,
        file_id: FileId,
        blake3_hex: &str,
        byte_size: u64,
        now: i64,
    ) -> Result<(), ContractError> {
        self.record_bounded(file_id, blake3_hex, byte_size, now, MAX_HISTORY)
    }

    fn record_bounded(
        &self,
        file_id: FileId,
        blake3_hex: &str,
        byte_size: u64,
        now: i64,
        max_entries: i64,
    ) -> Result<(), ContractError> {
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let settings = history_settings(&tx)?;
        let Some((_, Some(message_id))) = first_article(&tx, file_id)?.filter(|_| settings.enabled)
        else {
            return Ok(());
        };
        tx.execute(
            "INSERT OR REPLACE INTO completed_downloads VALUES(?,?,?,?)",
            params![
                blake3_hex,
                byte_size as i64,
                source_digest(&message_id),
                now
            ],
        )
        .map_err(persistence)?;
        let forgotten: Option<i64> = tx
            .query_row(
                "SELECT completed_at_utc FROM completed_downloads
                 ORDER BY completed_at_utc DESC, blake3_hex LIMIT 1 OFFSET ?",
                [max_entries],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?;
        if let Some(time) = forgotten {
            tx.execute(
                "DELETE FROM completed_downloads WHERE completed_at_utc<=?",
                [time],
            )
            .map_err(persistence)?;
            write_history_settings(
                &tx,
                HistorySettings {
                    since_utc: time + 1,
                    ..settings
                },
            )?;
        }
        tx.commit().map_err(persistence)
    }
}

fn clear(tx: &Connection) -> Result<(), ContractError> {
    tx.execute("DELETE FROM completed_downloads", [])
        .map(drop)
        .map_err(persistence)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_support::{add_file, count, seed_epoch, unique_temp_dir};

    fn catalog(label: &str) -> SqliteCatalog {
        let catalog = SqliteCatalog::open(&unique_temp_dir(label).join("catalog")).unwrap();
        seed_epoch(&catalog);
        catalog
    }

    fn sql(catalog: &SqliteCatalog, sql: &str) {
        catalog.lock().unwrap().conn.execute_batch(sql).unwrap();
    }

    fn kinds(catalog: &SqliteCatalog, id: i64) -> Vec<(i64, MatchKind)> {
        let duplicates = Duplicates {
            catalog,
            root: None,
        };
        let report = duplicates.report(FileId(id)).unwrap();
        let mut found: Vec<_> = report
            .matches
            .iter()
            .map(|m| (m.file_id.get(), m.kind))
            .collect();
        found.sort_by_key(|m| m.0);
        found
    }

    #[test]
    fn a_file_without_a_size_gets_one_from_its_posts() {
        let c = catalog("posted-size");
        add_file(&c, 1, "photos", "holiday.jpg");
        let posted = |catalog: &SqliteCatalog| {
            let duplicates = Duplicates {
                catalog,
                root: None,
            };
            duplicates.statuses(&[FileId(1)]).unwrap()[0].posted_bytes
        };
        sql(
            &c,
            "UPDATE files SET known_bytes=NULL WHERE file_id=1;
             UPDATE file_segments SET range_start=0,range_end=700 WHERE file_id=1;
             INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end)
             SELECT file_id,article_id,4,0,50 FROM file_segments WHERE file_id=1;",
        );
        // Parts 2 and 3 have not been seen, and count as large as the first.
        assert_eq!(posted(&c), Some(3 * 700 + 50));
        sql(&c, "UPDATE files SET known_bytes=2000 WHERE file_id=1");
        assert_eq!(posted(&c), None);
    }

    #[test]
    fn each_kind_of_duplicate_keeps_its_own_evidence() {
        let c = catalog("dup_kinds");
        for (id, name) in [
            (1, "Harbour Sunrise.jpg"),
            (2, "Harbour Sunrise.jpg"),
            (3, "renamed.jpg"),
            (4, "imported.jpg"),
            (5, "Harbour Sunrise.jpg"),
            (6, "Harbour Sunrise.jpg"),
        ] {
            add_file(&c, id, "photos", name);
        }
        sql(
            &c,
            "UPDATE files SET blake3_hex='aa' WHERE file_id IN (1,3);
             UPDATE files SET blake3_hex='bb' WHERE file_id=2;
             UPDATE file_segments SET article_id=1 WHERE file_id=4;
             UPDATE files SET known_bytes=5000 WHERE file_id=5;
             INSERT INTO policy_rules(axis,target_kind,target_id) VALUES('hide','logical_file',6);",
        );
        // File 2 has the same name and size as file 1 but other bytes, so it is only a candidate.
        // File 5 differs in size and file 6 is hidden.
        assert_eq!(
            kinds(&c, 1),
            [
                (2, MatchKind::PossibleRepost),
                (3, MatchKind::SameBytes),
                (4, MatchKind::SameSource)
            ]
        );
    }

    #[test]
    fn short_or_numbered_names_are_not_repost_evidence() {
        let c = catalog("dup_names");
        add_file(&c, 1, "photos", "001.jpg");
        add_file(&c, 2, "photos", "001.jpg");
        assert!(kinds(&c, 1).is_empty());
    }

    #[test]
    fn local_copy_state_follows_the_file_on_disk() {
        let c = catalog("dup_local");
        let base = unique_temp_dir("dup_local_root");
        let root = PrivateRootManager::open(&base.join("data")).unwrap();
        for (id, name) in [(1, "one"), (2, "two"), (3, "three")] {
            add_file(&c, id, "photos", name);
            sql(
                &c,
                &format!(
                    "INSERT INTO local_copies(file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc)
                     VALUES({id},'downloads/{name}','aa',4,'finalized',0)"
                ),
            );
        }
        std::fs::write(root.downloads_path().join("one"), b"same").unwrap();
        std::fs::write(root.downloads_path().join("two"), b"longer").unwrap();
        let duplicates = Duplicates {
            catalog: &c,
            root: Some(&root),
        };
        let states: Vec<_> = duplicates
            .statuses(&[FileId(1), FileId(2), FileId(3), FileId(99)])
            .unwrap()
            .into_iter()
            .map(|s| s.local_copy.unwrap())
            .collect();
        assert_eq!(
            states,
            [
                LocalCopyFact::Present,
                LocalCopyFact::Modified,
                LocalCopyFact::Missing
            ]
        );
    }

    #[test]
    fn history_is_opt_in_bounded_and_says_since_when_it_is_complete() {
        let c = catalog("dup_history");
        let history = DownloadHistory(&c);
        for id in 1..=3 {
            add_file(&c, id, "photos", "file");
        }
        let fact = |id| {
            let duplicates = Duplicates {
                catalog: &c,
                root: None,
            };
            duplicates.statuses(&[FileId(id)]).unwrap()[0].history
        };
        history.record(FileId(1), "aa", 4, 10).unwrap();
        assert_eq!(history.summary().unwrap().entries, 0);
        assert_eq!(fact(1), HistoryFact::Off);

        history.set_enabled(true, 100).unwrap();
        assert_eq!(fact(1), HistoryFact::NoRecord { since_utc: 100 });
        for (id, hash) in [(1, "aa"), (2, "bb"), (3, "cc")] {
            history
                .record_bounded(FileId(id), hash, 4, 100 + id, 2)
                .unwrap();
        }
        // The oldest entry was forgotten, which is not the same as never downloaded.
        assert_eq!(fact(1), HistoryFact::NoRecord { since_utc: 102 });
        assert_eq!(
            fact(3),
            HistoryFact::Completed {
                completed_at_utc: 103
            }
        );
        history.set_enabled(false, 200).unwrap();
        assert_eq!(count(&c, "SELECT count(*) FROM completed_downloads"), 0);
    }
}
