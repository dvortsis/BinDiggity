//! Stored media metadata (CFW-014). Rows exist only for files whose verified bytes were read
//! for another reason, or because the user asked. The catalog is never downloaded to fill them.

use super::probe::MediaFacts;
use crate::catalog::SqliteCatalog;
use bindiggity_contracts::{ContractError, FileId};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MediaFactsRow {
    pub file_id: FileId,
    #[serde(flatten)]
    pub facts: MediaFacts,
    /// How the values are known. `verified_bytes` means the file passed its checksums first.
    pub evidence: String,
    pub read_at_utc: i64,
}

fn persistence(err: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(err.to_string())
}

pub fn record_media_facts(
    catalog: &SqliteCatalog,
    file_id: FileId,
    facts: &MediaFacts,
) -> Result<(), ContractError> {
    if media_facts(catalog, file_id)?.is_some_and(|row| row.facts == *facts) {
        return Ok(());
    }
    write(&catalog.lock()?.conn, file_id, facts)
}

pub(super) fn write(
    db: &Connection,
    file_id: FileId,
    facts: &MediaFacts,
) -> Result<(), ContractError> {
    if read(db, file_id)?.is_some_and(|row| row.facts == *facts) {
        return Ok(());
    }
    // Selecting from `files` skips a file that was purged while its bytes were read.
    db.execute(
        "INSERT OR REPLACE INTO file_media_facts(file_id,container,width,height,duration_ms,
                video_codec,audio_codec,frame_rate_milli,bit_rate,audio_sample_rate,audio_channels,
                duration_conflict,evidence,read_at_utc)
             SELECT file_id,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,'verified_bytes',unixepoch()
             FROM files WHERE file_id=?1",
        params![
            file_id.get(),
            facts.container,
            facts.width,
            facts.height,
            facts.duration_ms.map(|n| n as i64),
            facts.video_codec,
            facts.audio_codec,
            facts.frame_rate_milli,
            facts.bit_rate.and_then(|n| i64::try_from(n).ok()),
            facts.audio_sample_rate,
            facts.audio_channels,
            facts.duration_conflict,
        ],
    )
    .map(drop)
    .map_err(persistence)
}

pub fn media_facts(
    catalog: &SqliteCatalog,
    file_id: FileId,
) -> Result<Option<MediaFactsRow>, ContractError> {
    catalog.with_reader(|db| read(db, file_id))
}

fn read(db: &Connection, file_id: FileId) -> Result<Option<MediaFactsRow>, ContractError> {
    db.query_row(
        "SELECT container,width,height,duration_ms,video_codec,audio_codec,frame_rate_milli,
                bit_rate,audio_sample_rate,audio_channels,duration_conflict,evidence,read_at_utc
             FROM file_media_facts WHERE file_id=?",
        [file_id.get()],
        |r| {
            Ok(MediaFactsRow {
                file_id,
                facts: MediaFacts {
                    container: r.get(0)?,
                    width: r.get(1)?,
                    height: r.get(2)?,
                    duration_ms: r.get::<_, Option<i64>>(3)?.map(|n| n as u64),
                    video_codec: r.get(4)?,
                    audio_codec: r.get(5)?,
                    frame_rate_milli: r.get(6)?,
                    bit_rate: r.get::<_, Option<i64>>(7)?.map(|n| n as u64),
                    audio_sample_rate: r.get(8)?,
                    audio_channels: r.get(9)?,
                    duration_conflict: r.get(10)?,
                },
                evidence: r.get(11)?,
                read_at_utc: r.get(12)?,
            })
        },
    )
    .optional()
    .map_err(persistence)
}
