//! About how large a file is by its posts, for files whose own size is not known yet.
use super::{SqliteCatalog, repository::persistence};
use bindiggity_contracts::{ContractError, FileId};
use rusqlite::{Connection, OptionalExtension};
use std::collections::HashMap;

/// An SQL expression for the file `f`: null when its size is known or nothing can be said.
///
/// All parts but the last are equally large, so this reads two rows where a sum would read
/// thousands. Sizes come from strangers, and the cast keeps one that is too large a number.
pub(crate) const POSTED_BYTES: &str = "CASE WHEN f.known_bytes IS NULL THEN (
    SELECT CAST(nullif((a.range_end-a.range_start)*(z.part_number-1)+(z.range_end-z.range_start),0) AS INTEGER)
    FROM file_segments z CROSS JOIN file_segments a
    WHERE z.segment_id=(SELECT s.segment_id FROM file_segments s
        WHERE s.file_id=f.file_id AND s.variant_id=1 ORDER BY s.part_number DESC LIMIT 1)
      AND a.segment_id=(SELECT s.segment_id FROM file_segments s
        WHERE s.file_id=f.file_id AND s.variant_id=1 ORDER BY s.part_number LIMIT 1)) END";

pub(crate) fn posted_bytes(db: &Connection, file: FileId) -> Result<Option<i64>, ContractError> {
    db.prepare_cached(&format!(
        "SELECT {POSTED_BYTES} FROM files f WHERE f.file_id=?"
    ))
    .and_then(|mut q| q.query_row([file.get()], |r| r.get(0)).optional())
    .map(Option::flatten)
    .map_err(persistence)
}

impl SqliteCatalog {
    /// Sizes by the posts, for those of the files whose own size is not known.
    pub fn posted_sizes(
        &self,
        files: impl IntoIterator<Item = FileId>,
    ) -> Result<HashMap<i64, i64>, ContractError> {
        let db = self.checkout_reader()?;
        let mut sizes = HashMap::new();
        for file in files {
            if let Some(bytes) = posted_bytes(&db, file)? {
                sizes.insert(file.get(), bytes);
            }
        }
        Ok(sizes)
    }
}
