use super::crawl_ingest::extension_of;
use super::message_index::Messages;
use super::repository::{persistence, publication};
use super::{SqliteCatalog, content_type_name};
use bindiggity_contracts::{ContentType, ContractError, EpochId, FileId};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use std::collections::{HashMap, HashSet};

pub const MAX_INGEST_BATCH: usize = 25_000;

/// Error text when a stored article number returns with another Message-ID.
pub(crate) const NUMBERING_CONFLICT: &str =
    "article number belongs to another message in this epoch";

// Estimate catalog rows and indexes from the header, independent of the advertised media size.
pub(super) fn estimated_header_bytes(
    subject: &str,
    message: Option<&str>,
    sender: Option<&str>,
    filename: Option<&str>,
) -> u64 {
    512 + 3
        * (subject.len()
            + message.map_or(0, str::len)
            + sender.map_or(0, str::len)
            + filename.map_or(0, str::len)) as u64
}

#[derive(Default)]
pub(super) struct BatchCache {
    locations: HashMap<(i64, i64), (i64, Option<String>)>,
    messages: HashMap<String, i64>,
    senders: HashMap<String, i64>,
    new_senders: Vec<String>,
    file_only_sender: bool,
    files: HashSet<i64>,
}

/// A source observation with its reconstructed logical file and segment.
/// The caller supplies an existing endpoint/group numbering epoch.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct IngestRecord {
    pub message_id: Option<String>,
    pub subject: String,
    pub sender: Option<String>,
    pub post_date_utc: Option<i64>,
    pub declared_bytes: Option<i64>,
    pub epoch_id: EpochId,
    pub article_number: i64,
    pub observed_at_utc: i64,
    pub file_id: FileId,
    pub filename: Option<String>,
    pub content_type: ContentType,
    pub known_bytes: Option<i64>,
    pub part_number: i64,
    pub range_start: i64,
    pub range_end: i64,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct IngestCounts {
    /// Number of input observations that added or changed catalog data.
    pub inserted: usize,
    pub ignored: usize,
}

/// What a crawl brought in that the catalog did not have.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Found {
    /// Posts that no crawl had seen, at any provider and in any newsgroup.
    pub posts: u64,
    /// New files by type.
    pub photos: u64,
    pub videos: u64,
    pub archives: u64,
    pub nzb: u64,
    pub unidentified: u64,
    /// Parts added to files that were known already.
    pub parts: u64,
    /// Known files without a type that now have one.
    pub identified: u64,
}

impl Found {
    pub(super) fn add_file(&mut self, kind: ContentType) {
        *match kind {
            ContentType::Photos => &mut self.photos,
            ContentType::Videos => &mut self.videos,
            ContentType::Archives => &mut self.archives,
            ContentType::Nzb => &mut self.nzb,
            ContentType::Unidentified => &mut self.unidentified,
        } += 1;
    }
}

impl std::ops::AddAssign for Found {
    fn add_assign(&mut self, other: Self) {
        self.posts += other.posts;
        self.photos += other.photos;
        self.videos += other.videos;
        self.archives += other.archives;
        self.nzb += other.nzb;
        self.unidentified += other.unidentified;
        self.parts += other.parts;
        self.identified += other.identified;
    }
}

impl SqliteCatalog {
    pub fn ingest_batch(&self, records: &[IngestRecord]) -> Result<IngestCounts, ContractError> {
        if records.len() > MAX_INGEST_BATCH {
            return Err(persistence(format!(
                "ingest batch exceeds {MAX_INGEST_BATCH} observations"
            )));
        }
        let mut handle = self.lock()?;
        self.check_ingest_disk_reserve(
            self.config.min_free_bytes,
            records
                .iter()
                .map(|r| {
                    estimated_header_bytes(
                        &r.subject,
                        r.message_id.as_deref(),
                        r.sender.as_deref(),
                        r.filename.as_deref(),
                    )
                })
                .sum(),
        )?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let revision = publication(&tx)
            .map_err(persistence)?
            .catalog_revision
            .checked_add(1)
            .ok_or_else(|| persistence("catalog revision overflow"))?;
        self.messages.begin(&tx)?;
        let floor = super::file_id_floor(&tx)?;
        let mut counts = IngestCounts::default();
        let mut cache = BatchCache::default();
        for record in records {
            let id = record.file_id.get();
            if (id as u64) < floor
                && !cache.files.contains(&id)
                && !tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM files WHERE file_id=?)",
                        [id],
                        |r| r.get::<_, bool>(0),
                    )
                    .map_err(persistence)?
            {
                return Err(ContractError::InvalidQuery(
                    "file ID is below the allocation floor".into(),
                ));
            }
            let before = tx.total_changes();
            cache.ingest_one(&tx, &self.messages, record, revision)?;
            if tx.total_changes() == before {
                counts.ignored += 1;
            } else {
                counts.inserted += 1;
            }
        }
        if counts.inserted > 0 {
            super::preserve_file_id_floor(&tx)?;
            tx.execute(
                "UPDATE catalog_meta SET catalog_revision=? WHERE id=1",
                [revision],
            )
            .map_err(persistence)?;
        }
        tx.commit().map_err(persistence)?;
        if counts.inserted > 0 && !cache.file_only_sender {
            self.sender_dict.note_added(revision, cache.new_senders);
        }
        Ok(counts)
    }
}

impl BatchCache {
    fn sender_id(&mut self, tx: &Transaction<'_>, sender: &str) -> Result<i64, ContractError> {
        let normalized = sender.to_lowercase();
        if let Some(&id) = self.senders.get(&normalized) {
            return Ok(id);
        }
        let inserted = tx.prepare_cached("INSERT INTO senders(normalized_sender) VALUES(?) ON CONFLICT DO NOTHING RETURNING sender_id")
            .and_then(|mut q| q.query_row([&normalized], |r| r.get(0)).optional()).map_err(persistence)?;
        let id = match inserted {
            Some(id) => {
                if !normalized.is_empty() {
                    self.new_senders.push(normalized.clone());
                }
                id
            }
            None => tx
                .prepare_cached("SELECT sender_id FROM senders WHERE normalized_sender=?")
                .and_then(|mut q| q.query_row([&normalized], |r| r.get(0)))
                .map_err(persistence)?,
        };
        self.senders.insert(normalized, id);
        Ok(id)
    }

    fn article_id(
        &mut self,
        tx: &Transaction<'_>,
        messages: &Messages,
        r: &IngestRecord,
    ) -> Result<i64, ContractError> {
        let location = (r.epoch_id.get(), r.article_number);
        let stored = match self.locations.get(&location) {
            Some((id, message)) => Some((*id, message.clone())),
            None => tx.prepare_cached(
                "SELECT a.article_id,a.message_id FROM article_locations l CROSS JOIN articles a USING(article_id)
                 WHERE epoch_id=?1 AND article_number=?2"
            ).and_then(|mut q| q.query_row(params![location.0,location.1], |row| Ok((row.get(0)?,row.get(1)?))).optional()).map_err(persistence)?,
        };
        let id = if let Some((id, message)) = stored {
            if message != r.message_id {
                return Err(persistence(NUMBERING_CONFLICT));
            }
            id
        } else {
            let known = match r.message_id.as_ref() {
                None => None,
                Some(message) => match self.messages.get(message) {
                    Some(id) => Some(*id),
                    None => messages.find(tx, &[message])?.remove(message.as_str()),
                },
            };
            let id = if let Some(id) = known {
                id
            } else {
                let sender_id = r
                    .sender
                    .as_deref()
                    .map(|s| self.sender_id(tx, s))
                    .transpose()?;
                tx.prepare_cached("INSERT INTO articles(message_id,raw_subject,raw_sender,post_date_utc,declared_bytes,sender_id) VALUES(?,?,?,?,?,?)")
                    .and_then(|mut q| q.insert(params![r.message_id,r.subject,r.sender,r.post_date_utc,r.declared_bytes,sender_id])).map_err(persistence)?
            };
            tx.prepare_cached("INSERT INTO article_locations(article_id,epoch_id,article_number,observed_at_utc) VALUES(?,?,?,?)")
                .and_then(|mut q| q.execute(params![id,location.0,location.1,r.observed_at_utc])).map_err(persistence)?;
            id
        };
        self.locations
            .entry(location)
            .or_insert_with(|| (id, r.message_id.clone()));
        if let Some(message) = &r.message_id {
            self.messages.insert(message.clone(), id);
        }
        Ok(id)
    }

    pub(super) fn ingest_one(
        &mut self,
        tx: &Transaction<'_>,
        messages: &Messages,
        r: &IngestRecord,
        revision: i64,
    ) -> Result<(), ContractError> {
        let article = self.article_id(tx, messages, r)?;
        let file = r.file_id.get();
        if file <= 0 {
            return Err(persistence("invalid file ID"));
        }
        // A logical file can have multiple source observations. Its first observation
        // initializes the file metadata; subsequent parts only establish relationships.
        if self.files.insert(file) {
            let norm_subject = r.subject.to_lowercase();
            let inserted = tx.prepare_cached(
        "INSERT INTO files(file_id,content_type,display_filename,extension,normalized_subject,normalized_sender,
                           post_date_utc,known_bytes,completeness,availability,created_revision)
         VALUES(?,?,?,?,?,?,?,?,'unknown','unknown',?) ON CONFLICT(file_id) DO NOTHING"
    ).and_then(|mut q| q.execute(params![file,content_type_name(r.content_type),r.filename,
        extension_of(r.filename.as_deref(),r.content_type),
        norm_subject,r.sender.as_deref().map(str::to_lowercase),r.post_date_utc,r.known_bytes,revision])).map_err(persistence)?;
            if inserted != 0 {
                // A reused article may supply a file spelling absent from senders.
                if let Some(sender) = &r.sender
                    && !self.senders.contains_key(&sender.to_lowercase())
                {
                    self.file_only_sender = true;
                }
                tx.prepare_cached("INSERT INTO files_fts(rowid,display_filename,normalized_subject,normalized_sender)
                           SELECT file_id,display_filename,normalized_subject,normalized_sender FROM files WHERE file_id=?")
            .and_then(|mut q| q.execute([file])).map_err(persistence)?;
            }
        }
        let existing = tx.prepare_cached("SELECT article_id,range_start,range_end FROM file_segments WHERE file_id=? AND variant_id=1 AND part_number=?")
        .and_then(|mut q| q.query_row(params![file,r.part_number], |row| Ok((row.get::<_, i64>(0)?,row.get::<_, i64>(1)?,row.get::<_, i64>(2)?))).optional()).map_err(persistence)?;
        match existing {
            None => {
                tx.prepare_cached("INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end) VALUES(?,?,?,?,?)")
                .and_then(|mut q| q.execute(params![file,article,r.part_number,r.range_start,r.range_end])).map_err(persistence)?;
            }
            Some(segment) if segment == (article, r.range_start, r.range_end) => {}
            Some(_) => {
                return Err(persistence(format!(
                    "conflicting file segment (file_id={file}, part={})",
                    r.part_number
                )));
            }
        }
        Ok(())
    }
}

pub fn generate_synthetic_corpus(seed: u64, count: usize) -> Vec<IngestRecord> {
    let mut state = seed;
    (1..=count)
        .map(|i| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let size = 1 + (state % 4_194_304) as i64;
            let name = format!("photo-{state:016x}.jpg");
            IngestRecord {
                message_id: Some(format!("<{i}.{seed:x}@corpus.invalid>")),
                subject: format!("{name} (1/1)"),
                sender: Some(format!("sender-{}@corpus.invalid", state % 97)),
                post_date_utc: Some(1_700_000_000 + i as i64),
                declared_bytes: Some(size),
                epoch_id: EpochId(1),
                article_number: i as i64,
                observed_at_utc: 1_700_000_000 + i as i64,
                file_id: FileId(i as i64),
                filename: Some(name),
                content_type: ContentType::Photos,
                known_bytes: Some(size),
                part_number: 1,
                range_start: 0,
                range_end: size - 1,
            }
        })
        .collect()
}
