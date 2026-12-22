//! Finds the PAR2 files that protect a catalogued file and matches the names inside them
//! to the catalog.

use super::persistence;
use crate::catalog::SqliteCatalog;
use crate::media::MediaCoordinator;
use bindiggity_contracts::{ContractError, FileId};
use rusqlite::params;
use rust_par2::Par2FileSet;
use std::collections::{BTreeMap, HashMap, HashSet};

/// The PAR2 format allows no more input blocks in one recovery set.
const MAX_BLOCKS: u64 = 32_768;
/// A post has a few dozen recovery files at most.
const MAX_CANDIDATES: usize = 4096;
/// Recovery files to open per base name before giving up on it. Every one of them
/// repeats the description of the set.
const MAX_TRIES: usize = 3;

/// A catalogued `.par2` file.
#[derive(Clone, Debug)]
pub(super) struct Volume {
    pub file_id: FileId,
    base: String,
    /// Recovery blocks announced by a `volXX+YY` name.
    pub blocks: Option<u32>,
    pub declared_bytes: u64,
    pub local: bool,
}

/// One file protected by the recovery set.
#[derive(Clone, Debug)]
pub(super) struct Protected {
    pub info: rust_par2::Par2File,
    pub first_block: usize,
    pub blocks: usize,
    pub file_id: Option<FileId>,
}

pub(super) struct RecoverySet {
    pub id: [u8; 16],
    pub block_size: u64,
    pub total_blocks: usize,
    pub files: Vec<Protected>,
    pub volumes: Vec<Volume>,
    /// Index of the file that was asked for.
    pub target: usize,
}

/// Splits `name.vol003+04.par2` into its base name and block count.
fn parse_volume_name(name: &str) -> Option<(&str, Option<u32>)> {
    let cut = name.len().checked_sub(5)?;
    if !name.is_char_boundary(cut) || !name[cut..].eq_ignore_ascii_case(".par2") {
        return None;
    }
    let stem = &name[..cut];
    if let Some((base, volume)) = stem.rsplit_once('.')
        && let Some(range) = volume
            .get(..3)
            .filter(|v| v.eq_ignore_ascii_case("vol"))
            .map(|_| &volume[3..])
        && range.starts_with(|c: char| c.is_ascii_digit())
    {
        let blocks = range
            .split_once('+')
            .and_then(|(_, count)| count.parse().ok());
        return Some((base, blocks));
    }
    Some((stem, Some(0)))
}

fn volumes_for(catalog: &SqliteCatalog, file: FileId) -> Result<Vec<Volume>, ContractError> {
    let handle = catalog.lock()?;
    let conn = &handle.conn;
    let (name, sender): (Option<String>, Option<String>) = conn
        .query_row(
            "SELECT display_filename,normalized_sender FROM files WHERE file_id=?1",
            [file.get()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(persistence)?;
    let mut found: BTreeMap<i64, String> = BTreeMap::new();
    // `a.part01.rar` may be protected by `a.part01.rar.par2`, `a.part01.par2` or `a.par2`.
    let mut by_name = conn
        .prepare_cached(
            "SELECT file_id,display_filename FROM files
             WHERE extension='par2' AND display_filename>=?1 AND display_filename<?2
               AND normalized_sender IS ?3 LIMIT ?4",
        )
        .map_err(persistence)?;
    let mut prefix = name.as_deref();
    while let Some(base) = prefix.filter(|p| !p.is_empty()) {
        for (from, to) in [
            (".par2", ".par3"),
            (".PAR2", ".PAR3"),
            (".vol", ".vom"),
            (".VOL", ".VOM"),
        ] {
            let rows = by_name
                .query_map(
                    params![
                        format!("{base}{from}"),
                        format!("{base}{to}"),
                        sender,
                        MAX_CANDIDATES as i64
                    ],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(persistence)?;
            for row in rows {
                let (id, name): (i64, String) = row.map_err(persistence)?;
                found.insert(id, name);
            }
        }
        prefix = base.rsplit_once('.').map(|(p, _)| p);
    }
    // Obfuscated posts share no name, but the grouping may know that they belong together.
    let mut by_set = conn
        .prepare_cached(
            "SELECT f.file_id,f.display_filename FROM set_members t
             JOIN set_members m ON m.set_id=t.set_id JOIN files f ON f.file_id=m.file_id
             WHERE t.file_id=?1 AND f.extension='par2' AND f.display_filename IS NOT NULL LIMIT ?2",
        )
        .map_err(persistence)?;
    let rows = by_set
        .query_map(params![file.get(), MAX_CANDIDATES as i64], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(persistence)?;
    for row in rows {
        let (id, name): (i64, String) = row.map_err(persistence)?;
        found.insert(id, name);
    }
    let mut details = conn
        .prepare_cached(
            "SELECT COALESCE((SELECT SUM(a.declared_bytes) FROM file_segments s
                              JOIN articles a ON a.article_id=s.article_id WHERE s.file_id=?1),0),
                    EXISTS(SELECT 1 FROM local_copies WHERE file_id=?1 AND state='finalized')",
        )
        .map_err(persistence)?;
    found
        .into_iter()
        .filter_map(|(id, name)| {
            let (base, blocks) = parse_volume_name(&name)?;
            let file_id = FileId::new(id)?;
            Some((file_id, base.to_owned(), blocks))
        })
        .map(|(file_id, base, blocks)| {
            let (bytes, local): (i64, bool) = details
                .query_row([file_id.get()], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(persistence)?;
            Ok(Volume {
                file_id,
                base,
                blocks,
                declared_bytes: bytes.unsigned_abs(),
                local,
            })
        })
        .collect()
}

/// Checks everything the repair arithmetic relies on. The packets come from a stranger.
fn protected_files(set: &Par2FileSet) -> Option<(Vec<Protected>, usize)> {
    if set.slice_size == 0 || !set.slice_size.is_multiple_of(4) || set.file_order.is_empty() {
        return None;
    }
    let mut files = Vec::with_capacity(set.file_order.len());
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for id in &set.file_order {
        // A file without a description would shift the number of every later block.
        let info = set.files.get(id).filter(|_| seen.insert(*id))?;
        let blocks = info.size.div_ceil(set.slice_size);
        let first = total;
        total = total.checked_add(blocks).filter(|t| *t <= MAX_BLOCKS)?;
        if info.slices.len() as u64 != blocks {
            return None;
        }
        files.push(Protected {
            info: info.clone(),
            first_block: usize::try_from(first).ok()?,
            blocks: usize::try_from(blocks).ok()?,
            file_id: None,
        });
    }
    Some((files, usize::try_from(total).ok()?))
}

fn leaf(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

/// Links protected names to files of the same poster. A wrong link is harmless: blocks are
/// used only when their checksums match.
fn link_catalog(
    catalog: &SqliteCatalog,
    target: FileId,
    files: &mut [Protected],
) -> Result<(), ContractError> {
    let handle = catalog.lock()?;
    let conn = &handle.conn;
    let mut known: HashMap<String, i64> = HashMap::new();
    let add = |known: &mut HashMap<String, i64>, sql: &str| -> Result<(), ContractError> {
        let mut stmt = conn.prepare(sql).map_err(persistence)?;
        let rows = stmt
            .query_map([target.get()], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(persistence)?;
        for row in rows {
            let (name, id): (String, i64) = row.map_err(persistence)?;
            known.insert(name, id);
        }
        Ok(())
    };
    // Later sources replace earlier ones, so a file that is on disk wins.
    add(
        &mut known,
        "SELECT f.display_filename,f.file_id FROM set_members t
         JOIN set_members m ON m.set_id=t.set_id JOIN files f ON f.file_id=m.file_id
         WHERE t.file_id=?1 AND f.display_filename IS NOT NULL",
    )?;
    let mut by_name = conn
        .prepare_cached(
            "SELECT f.file_id FROM files f JOIN files t ON t.file_id=?1
             WHERE f.display_filename=?2 AND f.normalized_sender IS t.normalized_sender
               AND f.completeness!='structurally_complete' ORDER BY f.file_id DESC LIMIT 1",
        )
        .map_err(persistence)?;
    for file in files.iter() {
        let name = leaf(&file.info.filename);
        let mut rows = by_name
            .query(params![target.get(), name])
            .map_err(persistence)?;
        if let Some(row) = rows.next().map_err(persistence)? {
            known.insert(name.to_owned(), row.get(0).map_err(persistence)?);
        }
    }
    add(
        &mut known,
        "SELECT f.display_filename,f.file_id FROM filesystem_operations o
         JOIN download_partials p ON p.op_id=o.op_id JOIN files f ON f.file_id=o.file_id
         JOIN files t ON t.file_id=?1 AND f.normalized_sender IS t.normalized_sender
         WHERE o.state='staging' AND f.display_filename IS NOT NULL",
    )?;
    add(&mut known, "SELECT f.display_filename,f.file_id FROM local_copies c JOIN files f ON f.file_id=c.file_id
         JOIN files t ON t.file_id=?1 AND f.normalized_sender IS t.normalized_sender
         WHERE c.state='finalized' AND f.display_filename IS NOT NULL")?;
    for file in files {
        file.file_id = known
            .get(leaf(&file.info.filename))
            .and_then(|id| FileId::new(*id));
    }
    Ok(())
}

/// Position of the wanted file in the set: by name, or by size when only one file has it.
fn locate_target(files: &[Protected], name: Option<&str>, size: Option<u64>) -> Option<usize> {
    let named = files
        .iter()
        .position(|f| name.is_some_and(|name| leaf(&f.info.filename).eq_ignore_ascii_case(name)));
    named.or_else(|| {
        let size = size?;
        let mut same = files
            .iter()
            .enumerate()
            .filter(|(_, f)| f.info.size == size);
        match (same.next(), same.next()) {
            (Some((index, _)), None) => Some(index),
            _ => None,
        }
    })
}

/// Finds and reads the recovery set of `file`. `size` is its real size if known.
/// Returns `None` when no recovery file for it is catalogued.
pub(super) async fn find_recovery_set(
    media: &MediaCoordinator,
    file: FileId,
    size: Option<u64>,
) -> Result<Option<RecoverySet>, ContractError> {
    let catalog = media.catalog();
    let mut bases: HashMap<String, Vec<Volume>> = HashMap::new();
    for volume in volumes_for(catalog, file)? {
        bases.entry(volume.base.clone()).or_default().push(volume);
    }
    if bases.is_empty() {
        return Ok(None);
    }
    let name = catalog.get_file_display_filename(file)?;
    let mut bases: Vec<_> = bases.into_iter().collect();
    // The most specific name first.
    bases.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    let mut failure = None;
    for (_, mut volumes) in bases {
        volumes.sort_by_key(|v| (!v.local, v.declared_bytes, v.file_id));
        for volume in volumes.iter().take(MAX_TRIES) {
            let bytes = match media.get_or_retrieve(volume.file_id).await {
                Ok(bytes) => bytes,
                Err(err) => {
                    failure = Some(err);
                    continue;
                }
            };
            let length = bytes.len() as u64;
            let mut cursor = std::io::Cursor::new(bytes.as_slice());
            let Ok(set) = rust_par2::parse_par2_reader(&mut cursor, length) else {
                continue;
            };
            let Some((mut files, total_blocks)) = protected_files(&set) else {
                continue;
            };
            let Some(target) = locate_target(&files, name.as_deref(), size) else {
                break;
            };
            link_catalog(catalog, file, &mut files)?;
            files[target].file_id = Some(file);
            return Ok(Some(RecoverySet {
                id: set.recovery_set_id,
                block_size: set.slice_size,
                total_blocks,
                files,
                volumes,
                target,
            }));
        }
    }
    match failure {
        Some(err) => Err(err),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_names() {
        assert_eq!(parse_volume_name("a.b.par2"), Some(("a.b", Some(0))));
        assert_eq!(parse_volume_name("a.vol003+04.PAR2"), Some(("a", Some(4))));
        assert_eq!(parse_volume_name("a.vol003-06.par2"), Some(("a", None)));
        assert_eq!(
            parse_volume_name("a.volume.par2"),
            Some(("a.volume", Some(0)))
        );
        assert_eq!(parse_volume_name("a.rar"), None);
        assert_eq!(parse_volume_name("é2"), None);
    }
}
