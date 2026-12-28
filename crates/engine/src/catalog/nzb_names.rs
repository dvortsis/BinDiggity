//! Finds the .nzb files among the known files whose subjects earlier versions did not read as such.
//!
//! The search index names every file with the word "nzb" in its name or subject. Their subjects are
//! read again once, in short steps, so crawls and downloads can go on.

use super::auto_grouping::Retyping;
use super::crawl_ingest::extension_of;
use super::nzb_files::NzbStep;
use super::read::content_type;
use super::repository::{persistence, publication};
use super::{SqliteCatalog, content_type_name, file_id_floor};
use crate::jobs::crawl::classify_subject;
use bindiggity_contracts::{ContentType, ContractError};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Instant;

/// Belongs to this catalog's file IDs, so settings backups leave it out.
pub(crate) const NZB_NAMES_KEY: &str = "catalog_nzb_names";
/// Raise this when the app learns to read more subjects, and every catalog is looked at again.
const READING: u32 = 1;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Progress {
    reading: u32,
    /// Files up to this ID are done.
    after: i64,
    /// Files from this ID on were stored by a version that reads these subjects.
    until: i64,
}

/// A file with another type whose subject names an .nzb file.
struct Found {
    file: i64,
    kind: ContentType,
    filename: Option<String>,
}

fn progress(db: &Connection) -> Result<Progress, ContractError> {
    let stored = crate::settings::read::<Progress>(db, NZB_NAMES_KEY)?;
    Ok(match stored {
        Some(progress) if progress.reading == READING => progress,
        _ => Progress {
            reading: READING,
            after: 0,
            until: i64::try_from(file_id_floor(db)?).map_err(persistence)?,
        },
    })
}

/// Reads the subjects of the next files, and says which of them are .nzb files, how many were
/// read, and the last one.
fn read_again(
    db: &Connection,
    progress: Progress,
    limit: usize,
) -> rusqlite::Result<(Vec<Found>, usize, Option<i64>)> {
    let ids: Vec<i64> = db
        .prepare(
            "SELECT rowid FROM files_fts
             WHERE files_fts MATCH '{display_filename normalized_subject} : nzb'
               AND rowid>?1 AND rowid<?2 ORDER BY rowid LIMIT ?3",
        )?
        .query_map(
            params![progress.after, progress.until, limit as i64],
            |row| row.get(0),
        )?
        .collect::<rusqlite::Result<_>>()?;
    let mut post = db.prepare(
        "SELECT f.content_type AS content_type,a.raw_subject,a.declared_bytes FROM files f
         CROSS JOIN file_segments s ON s.file_id=f.file_id
         CROSS JOIN articles a ON a.article_id=s.article_id
         WHERE f.file_id=?1 AND f.content_type<>'nzb' ORDER BY s.part_number LIMIT 1",
    )?;
    let mut found = Vec::new();
    for &file in &ids {
        let read = post
            .query_row([file], |row| {
                let bytes = row.get::<_, Option<i64>>(2)?;
                let parsed = classify_subject(
                    row.get_ref(1)?.as_bytes()?,
                    bytes.and_then(|n| u64::try_from(n).ok()),
                );
                Ok((content_type(row)?, parsed))
            })
            .optional()?;
        if let Some((kind, parsed)) = read
            && parsed.content_type == ContentType::Nzb
        {
            found.push(Found {
                file,
                kind,
                filename: parsed.filename,
            });
        }
    }
    Ok((found, ids.len(), ids.last().copied()))
}

/// Gives the files of one type the new one. Files in a set that the user made or kept stay.
fn retype(
    tx: &Transaction<'_>,
    revision: i64,
    kind: ContentType,
    files: &[Found],
) -> Result<(usize, usize), ContractError> {
    let old = content_type_name(kind);
    let mut sets = Retyping::new(tx, revision, old, "nzb")?;
    let (mut moved, mut kept) = (0, 0);
    let mut forget = tx
        .prepare(
            "INSERT INTO files_fts(files_fts,rowid,display_filename,normalized_subject,normalized_sender)
             SELECT 'delete',file_id,display_filename,normalized_subject,normalized_sender
             FROM files WHERE file_id=?1 AND content_type=?2",
        )
        .map_err(persistence)?;
    let mut update = tx
        .prepare(
            "UPDATE files SET content_type='nzb',display_filename=?2,extension=?3 WHERE file_id=?1",
        )
        .map_err(persistence)?;
    let mut index = tx
        .prepare(
            "INSERT INTO files_fts(rowid,display_filename,normalized_subject,normalized_sender)
             SELECT file_id,display_filename,normalized_subject,normalized_sender
             FROM files WHERE file_id=?1",
        )
        .map_err(persistence)?;
    for found in files {
        let file = found.file;
        if !Retyping::user_sets_of(tx, old, file)
            .map_err(persistence)?
            .is_empty()
        {
            kept += 1;
            continue;
        }
        // Another write may have removed or changed it meanwhile.
        if forget.execute(params![file, old]).map_err(persistence)? == 0 {
            continue;
        }
        sets.leave(file)?;
        let extension = extension_of(found.filename.as_deref(), ContentType::Nzb);
        update
            .execute(params![file, found.filename, extension])
            .map_err(persistence)?;
        index.execute([file]).map_err(persistence)?;
        sets.arrive(file)?;
        moved += 1;
    }
    sets.finish()?;
    Ok((moved, kept))
}

impl SqliteCatalog {
    /// Reads the subjects of the next files that mention an NZB, and gives those that are .nzb
    /// files their type, in one short transaction. Stopping between steps loses nothing, and
    /// once all are done, finding that out is one look at a setting.
    pub fn nzb_names_step(&self, limit: usize) -> Result<NzbStep, ContractError> {
        let limit = limit.min(self.nzb_pace.next()).max(1);
        let (before, found, read, last) = self.with_reader(|db| {
            let progress = progress(db)?;
            if progress.after >= progress.until {
                return Ok((progress, Vec::new(), 0, None));
            }
            let (found, read, last) = read_again(db, progress, limit).map_err(persistence)?;
            Ok((progress, found, read, last))
        })?;
        let mut step = NzbStep {
            last: last.unwrap_or(before.after),
            finished: last.is_none(),
            ..Default::default()
        };
        if before.after >= before.until {
            return Ok(step);
        }
        let mut kinds: BTreeMap<&str, Vec<Found>> = BTreeMap::new();
        for file in found {
            let kind = content_type_name(file.kind);
            kinds.entry(kind).or_default().push(file);
        }
        let mut handle = self.lock_after_others()?;
        let began = Instant::now();
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let revision = publication(&tx)
            .map_err(persistence)?
            .catalog_revision
            .checked_add(1)
            .ok_or_else(|| persistence("catalog revision overflow"))?;
        for files in kinds.values() {
            let (moved, kept) = retype(&tx, revision, files[0].kind, files)?;
            step.moved += moved;
            step.kept += kept;
        }
        if step.moved > 0 {
            tx.execute(
                "UPDATE catalog_meta SET catalog_revision=? WHERE id=1",
                [revision],
            )
            .map_err(persistence)?;
        }
        let after = last.unwrap_or(before.until);
        let json = serde_json::to_string(&Progress { after, ..before }).map_err(persistence)?;
        crate::settings::write(&tx, NZB_NAMES_KEY, &json)?;
        tx.commit().map_err(persistence)?;
        self.nzb_pace.took(read, began.elapsed());
        Ok(step)
    }
}

#[cfg(test)]
#[path = "nzb_names_tests.rs"]
mod tests;
