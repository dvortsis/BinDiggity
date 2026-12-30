//! The crawl's write path.
//!
//! One transaction stores one batch of article headers. Whatever the batch needs
//! to know about earlier articles is read once per batch or per file rather than
//! once per article, and derived rows are written here directly instead of by
//! triggers, which would make SQLite journal every single insert.
use super::{
    CrawlCandidate, SqliteCatalog, allocate_file_id, content_type_name, file_id_floor,
    file_index::note_files,
    ingest::{Found, IngestCounts, MAX_INGEST_BATCH, NUMBERING_CONFLICT, estimated_header_bytes},
    message_index::Messages,
    preserve_file_id_floor,
    repository::{WithoutTriggers, persistence, publication, record_range, validate_bounds},
};
use crate::jobs::crawl::{ParsedSubject, classify_subject};
use bindiggity_contracts::{ContentType, ContractError, EpochId};
use rusqlite::{Connection, OptionalExtension, Statement, TransactionBehavior, params};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

macro_rules! match_multipart {
    ($key:literal) => {
        concat!(
            "SELECT f.file_id
FROM files f
WHERE ",
            $key,
            "
  AND f.normalized_sender IS ?3
  AND f.completeness != 'structurally_complete'
  AND f.single_part = 0
  AND EXISTS (
      SELECT 1
      FROM file_segments s
      CROSS JOIN article_locations l ON l.article_id = s.article_id
      WHERE s.file_id = f.file_id
        AND l.epoch_id = ?1
  )
  AND f.file_id < ?4
ORDER BY f.file_id DESC
LIMIT 1"
        )
    };
}
/// The newest incomplete file below an ID that a part with this name can belong to.
pub(super) const MATCH_MULTIPART_FILENAME: &str =
    match_multipart!("f.display_filename IS NOT NULL AND f.display_filename = ?2");
pub(super) const MATCH_MULTIPART_SUBJECT: &str =
    match_multipart!("f.display_filename IS NULL AND f.normalized_subject = ?2");

macro_rules! match_renamed {
    ($key:literal) => {
        concat!(
            "SELECT f.file_id FROM content_checks c CROSS JOIN files f ON f.file_id = c.file_id
WHERE c.",
            $key,
            " = ?2 AND c.",
            $key,
            " IS NOT NULL AND c.renamed = 1
  AND f.normalized_sender IS ?3
  AND f.completeness != 'structurally_complete'
  AND f.single_part = 0
  AND EXISTS (
      SELECT 1
      FROM file_segments s
      CROSS JOIN article_locations l ON l.article_id = s.article_id
      WHERE s.file_id = f.file_id
        AND l.epoch_id = ?1
  )
  AND f.file_id < ?4
ORDER BY f.file_id DESC
LIMIT 1"
        )
    };
}
/// The same for files that were posted under this name and have a better one now.
const MATCH_RENAMED_FILENAME: &str = match_renamed!("posted_name");
const MATCH_RENAMED_SUBJECT: &str = match_renamed!("posted_subject");

/// `file_groups` rows for one file and article, as the segment trigger writes them.
const GROUPS_OF_SEGMENT: &str = "INSERT INTO file_groups(group_id,kind,file_id,post_date_utc)
    SELECT DISTINCT ep.group_id,
           CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 WHEN 'nzb' THEN 4 ELSE 3 END,
           f.file_id,f.post_date_utc
    FROM article_locations l CROSS JOIN numbering_epochs ep ON ep.epoch_id=l.epoch_id
    CROSS JOIN files f ON f.file_id=?1
    WHERE l.article_id=?2 AND NOT EXISTS (
        SELECT 1 FROM file_groups g WHERE g.file_id=?1 AND g.group_id=ep.group_id)
    RETURNING group_id,kind,file_id";
/// The same for a new location of a stored article, as the location trigger writes them.
const GROUPS_OF_LOCATION: &str = "INSERT INTO file_groups(group_id,kind,file_id,post_date_utc)
    SELECT DISTINCT ?2,
           CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 WHEN 'nzb' THEN 4 ELSE 3 END,
           f.file_id,f.post_date_utc
    FROM file_segments s CROSS JOIN files f ON f.file_id=s.file_id
    WHERE s.article_id=?1 AND NOT EXISTS (
        SELECT 1 FROM file_groups g WHERE g.file_id=f.file_id AND g.group_id=?2)
    RETURNING group_id,kind,file_id";

/// Newsgroups that only an NZB named for a file which now has a location.
const LEAVE_NZB_GROUPS: &str = "DELETE FROM file_groups WHERE file_id IN (
        SELECT s.file_id FROM file_segments s CROSS JOIN nzb_file_groups n ON n.file_id=s.file_id
        WHERE s.article_id=?1) AND NOT EXISTS (
        SELECT 1 FROM file_segments s CROSS JOIN article_locations l ON l.article_id=s.article_id
        CROSS JOIN numbering_epochs ep ON ep.epoch_id=l.epoch_id
        WHERE s.file_id=file_groups.file_id AND ep.group_id=file_groups.group_id)
    RETURNING group_id,kind,file_id";

/// Whether a file of one article was stored before the app could read its part number.
pub(super) fn is_misread(parsed: &ParsedSubject, stored_subject: &str) -> bool {
    parsed.part_before_yenc
        && parsed.total_parts > 1
        && parsed.base_subject.to_lowercase() != stored_subject
}

/// A stored file without a type whose post names one that this version knows.
pub(super) struct Identified {
    file: i64,
    kind: ContentType,
    filename: Option<String>,
}

/// An NZB file without a name has this extension too, because the type is found by it.
pub(super) fn extension_of(filename: Option<&str>, kind: ContentType) -> Option<String> {
    filename
        .and_then(|name| std::path::Path::new(name).extension()?.to_str())
        .map(str::to_lowercase)
        .or_else(|| (kind == ContentType::Nzb).then(|| "nzb".to_owned()))
}

/// Files that share a name and sender, newest first, loaded as far as needed.
struct Family {
    files: Vec<(i64, HashSet<i64>)>,
    /// Stored files at or above this ID are in `files` already.
    below: Option<i64>,
    /// The same for files that have another name now.
    renamed_below: Option<i64>,
}

/// Named by filename or, without one, by subject. Then the sender.
type FamilyKey = (bool, String, Option<String>);

pub(super) struct Batch<'a> {
    epoch: i64,
    group: i64,
    first_new_file: i64,
    revision: i64,
    located: HashMap<i64, (i64, Option<String>)>,
    messages: HashMap<String, i64>,
    senders: HashMap<String, i64>,
    new_senders: Vec<String>,
    file_only_sender: bool,
    families: HashMap<FamilyKey, Family>,
    group_counts: HashMap<(i64, i64), i64>,
    /// Files that reached another newsgroup.
    joined: HashSet<i64>,
    /// Files that are no longer in a newsgroup that only an NZB named.
    left: HashSet<i64>,
    /// Files stored before this batch that got more parts.
    grown: HashSet<i64>,
    found: Found,
    identified: Vec<Identified>,
    segment_of: Statement<'a>,
    match_filename: Statement<'a>,
    match_subject: Statement<'a>,
    match_renamed_filename: Statement<'a>,
    match_renamed_subject: Statement<'a>,
    parts: Statement<'a>,
    only_article: Statement<'a>,
    find_sender: Statement<'a>,
    insert_sender: Statement<'a>,
    insert_article: Statement<'a>,
    insert_location: Statement<'a>,
    insert_file: Statement<'a>,
    insert_segment: Statement<'a>,
    insert_group: Statement<'a>,
    groups_of_segment: Statement<'a>,
    groups_of_location: Statement<'a>,
    leave_nzb_groups: Statement<'a>,
}

impl<'a> Batch<'a> {
    pub(super) fn new(
        db: &'a Connection,
        epoch: i64,
        first_new_file: i64,
        revision: i64,
    ) -> rusqlite::Result<Self> {
        Ok(Self {
            epoch,
            group: db.query_row(
                "SELECT group_id FROM numbering_epochs WHERE epoch_id=?",
                [epoch],
                |r| r.get(0),
            )?,
            first_new_file,
            revision,
            located: HashMap::new(),
            messages: HashMap::new(),
            senders: HashMap::new(),
            new_senders: Vec::new(),
            file_only_sender: false,
            families: HashMap::new(),
            group_counts: HashMap::new(),
            left: HashSet::new(),
            joined: HashSet::new(),
            grown: HashSet::new(),
            found: Found::default(),
            identified: Vec::new(),
            segment_of: db.prepare(
                "SELECT f.file_id,f.content_type='unidentified' AND f.display_filename IS NULL
                        OR f.content_type='unidentified' AND f.display_filename IS ?4
                 FROM file_segments s CROSS JOIN files f ON f.file_id=s.file_id
                 LEFT JOIN content_checks c ON c.file_id=f.file_id AND c.renamed=1
                 WHERE s.article_id=?1 AND s.variant_id=1 AND s.part_number=?2
                   AND (?3 OR (f.normalized_sender IS ?5 AND CASE
                        WHEN c.posted_name IS NOT NULL THEN c.posted_name IS ?4
                        WHEN c.file_id IS NOT NULL THEN f.normalized_subject IS ?6
                        -- Earlier versions left files of an unknown type without a name.
                        WHEN f.display_filename IS NULL THEN f.normalized_subject IS ?6
                        ELSE f.display_filename IS ?4 END))",
            )?,
            match_filename: db.prepare(MATCH_MULTIPART_FILENAME)?,
            match_subject: db.prepare(MATCH_MULTIPART_SUBJECT)?,
            match_renamed_filename: db.prepare(MATCH_RENAMED_FILENAME)?,
            match_renamed_subject: db.prepare(MATCH_RENAMED_SUBJECT)?,
            parts: db.prepare(
                "SELECT part_number FROM file_segments WHERE file_id=? AND variant_id=1",
            )?,
            only_article: db.prepare(
                "SELECT a.raw_subject,f.normalized_subject FROM file_segments s
                 CROSS JOIN articles a ON a.article_id=s.article_id
                 CROSS JOIN files f ON f.file_id=s.file_id WHERE s.file_id=?",
            )?,
            find_sender: db.prepare("SELECT sender_id FROM senders WHERE normalized_sender=?")?,
            insert_sender: db.prepare("INSERT INTO senders(normalized_sender) VALUES(?)")?,
            insert_article: db.prepare(
                "INSERT INTO articles(message_id,raw_subject,raw_sender,post_date_utc,declared_bytes,sender_id)
                 VALUES(?,?,?,?,?,?)",
            )?,
            insert_location: db.prepare(
                "INSERT INTO article_locations(article_id,epoch_id,article_number,observed_at_utc) VALUES(?,?,?,?)",
            )?,
            insert_file: db.prepare(
                "INSERT INTO files(file_id,content_type,display_filename,extension,normalized_subject,normalized_sender,
                                   post_date_utc,known_bytes,completeness,availability,created_revision,single_part)
                 VALUES(?,?,?,?,?,?,?,?,'unknown','unknown',?,?)",
            )?,
            insert_segment: db.prepare(
                "INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end) VALUES(?,?,?,?,?)",
            )?,
            insert_group: db.prepare(
                "INSERT INTO file_groups(group_id,kind,file_id,post_date_utc) VALUES(?,?,?,?)",
            )?,
            groups_of_segment: db.prepare(GROUPS_OF_SEGMENT)?,
            groups_of_location: db.prepare(GROUPS_OF_LOCATION)?,
            leave_nzb_groups: db.prepare(LEAVE_NZB_GROUPS)?,
        })
    }

    /// Which article numbers and Message-IDs of the batch are stored already.
    fn load_stored(
        &mut self,
        db: &Connection,
        messages: &Messages,
        ranges: &[(u64, u64, &str)],
        candidates: &[CrawlCandidate],
    ) -> Result<(), ContractError> {
        let mut numbers: Vec<i64> = candidates.iter().map(|c| c.article_number).collect();
        numbers.sort_unstable();
        numbers.dedup();
        let mut stored = db
            .prepare(
                "SELECT l.article_number,l.article_id,a.message_id
             FROM article_locations l CROSS JOIN articles a ON a.article_id=l.article_id
             WHERE l.epoch_id=?1 AND l.article_number BETWEEN ?2 AND ?3",
            )
            .map_err(persistence)?;
        let mut rest = &numbers[..];
        for &(_, end, _) in ranges {
            let (inside, after) = rest.split_at(rest.partition_point(|&n| n as u64 <= end));
            rest = after;
            let (Some(&first), Some(&last)) = (inside.first(), inside.last()) else {
                continue;
            };
            // A dense run is one index range. Sparse numbers are looked up singly.
            let dense = (last - first) as u64 / 8 <= inside.len() as u64;
            let spans = if dense {
                vec![(first, last)]
            } else {
                inside.iter().map(|&n| (n, n)).collect()
            };
            for (first, last) in spans {
                let rows = stored
                    .query_map(params![self.epoch, first, last], |r| {
                        Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))
                    })
                    .map_err(persistence)?;
                for row in rows {
                    let (number, article) = row.map_err(persistence)?;
                    self.located.insert(number, article);
                }
            }
        }
        let unlocated: Vec<&str> = candidates
            .iter()
            .filter(|c| !self.located.contains_key(&c.article_number))
            .filter_map(|c| c.message_id.as_deref())
            .collect();
        for (message, article) in messages.find(db, &unlocated)? {
            self.messages.insert(message.to_owned(), article);
        }
        Ok(())
    }

    fn sender_id(&mut self, normalized: &str) -> rusqlite::Result<i64> {
        if let Some(&id) = self.senders.get(normalized) {
            return Ok(id);
        }
        let id = match self
            .find_sender
            .query_row([normalized], |r| r.get(0))
            .optional()?
        {
            Some(id) => id,
            None => {
                let id = self.insert_sender.insert([normalized])?;
                if !normalized.is_empty() {
                    self.new_senders.push(normalized.to_owned());
                }
                id
            }
        };
        self.senders.insert(normalized.to_owned(), id);
        Ok(id)
    }

    /// The newest file of the family that still lacks this part.
    fn matching_file(&mut self, key: &FamilyKey, part: i64) -> rusqlite::Result<Option<i64>> {
        if !self.families.contains_key(key) {
            let family = Family {
                files: Vec::new(),
                below: Some(self.first_new_file),
                renamed_below: Some(self.first_new_file),
            };
            self.families.insert(key.clone(), family);
        }
        let Some(family) = self.families.get_mut(key) else {
            return Ok(None);
        };
        let mut checked = 0;
        loop {
            for (file, parts) in &mut family.files[checked..] {
                if parts.insert(part) {
                    return Ok(Some(*file));
                }
            }
            checked = family.files.len();
            let (query, below) = match (family.below, family.renamed_below) {
                (Some(_), _) if key.0 => (&mut self.match_filename, &mut family.below),
                (Some(_), _) => (&mut self.match_subject, &mut family.below),
                (None, Some(_)) if key.0 => {
                    (&mut self.match_renamed_filename, &mut family.renamed_below)
                }
                (None, Some(_)) => (&mut self.match_renamed_subject, &mut family.renamed_below),
                (None, None) => return Ok(None),
            };
            *below = query
                .query_row(params![self.epoch, key.1, key.2, *below], |r| r.get(0))
                .optional()?;
            if let Some(file) = *below {
                let parts: HashSet<i64> = self
                    .parts
                    .query_map([file], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                // Catalogs from before `single_part` offer wrongly split parts here too.
                if parts.len() == 1
                    && parts.contains(&1)
                    && self.only_article.query_row([file], |r| {
                        let parsed = classify_subject(r.get_ref(0)?.as_str()?, None);
                        Ok(is_misread(&parsed, r.get_ref(1)?.as_str()?))
                    })?
                {
                    continue;
                }
                family.files.push((file, parts));
            }
        }
    }

    fn add_groups(&mut self, rows: Vec<(i64, i64, i64)>) {
        for (group, kind, file) in rows {
            *self.group_counts.entry((group, kind)).or_default() += 1;
            if file < self.first_new_file {
                self.joined.insert(file);
            }
        }
    }

    /// Store one observation. Returns whether it added anything.
    fn store(&mut self, c: &CrawlCandidate, next_file: &mut u64) -> Result<bool, ContractError> {
        let added_group = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get(1)?, r.get(2)?));
        let sender = c.sender.as_deref().map(str::to_lowercase);
        let subject = c.base_subject.to_lowercase();
        let mut stored_article = true;
        let mut located = false;
        let article = match self.located.get(&c.article_number) {
            Some((_, message)) if *message != c.message_id => {
                return Err(persistence(NUMBERING_CONFLICT));
            }
            Some(&(article, _)) => {
                located = true;
                article
            }
            None => {
                let known = c.message_id.as_ref().and_then(|m| self.messages.get(m));
                let article = match known {
                    Some(&article) => article,
                    None => {
                        stored_article = false;
                        self.found.posts += 1;
                        let sender_id = sender
                            .as_deref()
                            .map(|s| self.sender_id(s))
                            .transpose()
                            .map_err(persistence)?;
                        self.insert_article
                            .insert(params![
                                c.message_id,
                                c.raw_subject,
                                c.sender,
                                c.post_date_utc,
                                c.declared_bytes,
                                sender_id
                            ])
                            .map_err(persistence)?
                    }
                };
                self.insert_location
                    .execute(params![
                        article,
                        self.epoch,
                        c.article_number,
                        c.observed_at_utc
                    ])
                    .map_err(persistence)?;
                self.located
                    .insert(c.article_number, (article, c.message_id.clone()));
                if let Some(message) = &c.message_id {
                    self.messages.insert(message.clone(), article);
                }
                article
            }
        };
        if stored_article {
            if !located {
                let added = self
                    .groups_of_location
                    .query_map([article, self.group], added_group)
                    .and_then(Iterator::collect)
                    .map_err(persistence)?;
                self.add_groups(added);
                let left: Vec<(i64, i64, i64)> = self
                    .leave_nzb_groups
                    .query_map([article], added_group)
                    .and_then(Iterator::collect)
                    .map_err(persistence)?;
                for (group, kind, file) in left {
                    *self.group_counts.entry((group, kind)).or_default() -= 1;
                    self.left.insert(file);
                }
            }
            // A repeated article belongs to a file already, and so does a cross-post
            // of the same file. The stored byte range stays, because NNTP OVER byte
            // counts are advisory (RFC 3977 section 8.3.2).
            let stored: Option<(i64, bool)> = self
                .segment_of
                .query_row(
                    params![article, c.part_number, located, c.filename, sender, subject],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(persistence)?;
            if let Some((file, untyped)) = stored {
                if untyped && c.content_type != ContentType::Unidentified {
                    self.identified.push(Identified {
                        file,
                        kind: c.content_type,
                        filename: c.filename.clone(),
                    });
                }
                return Ok(!located);
            }
        }

        self.attach(article, stored_article, c, next_file)?;
        Ok(true)
    }

    /// Put an article into the file it belongs to, which may be a new one.
    pub(super) fn attach(
        &mut self,
        article: i64,
        stored_article: bool,
        c: &CrawlCandidate,
        next_file: &mut u64,
    ) -> Result<(), ContractError> {
        let added_group = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get(1)?, r.get(2)?));
        let sender = c.sender.as_deref().map(str::to_lowercase);
        let subject = c.base_subject.to_lowercase();
        let family = (c.total_parts > 1).then(|| match &c.filename {
            Some(name) => (true, name.clone(), sender.clone()),
            None => (false, subject.clone(), sender.clone()),
        });
        let matched = match &family {
            Some(key) => self
                .matching_file(key, c.part_number)
                .map_err(persistence)?,
            None => None,
        };
        let kind = c.content_type as i64;
        let file = match matched {
            Some(file) => {
                if file < self.first_new_file {
                    self.found.parts += 1;
                }
                file
            }
            None => {
                let file = allocate_file_id(next_file)?.get();
                self.found.add_file(c.content_type);
                if stored_article
                    && sender
                        .as_ref()
                        .is_some_and(|s| !self.senders.contains_key(s))
                {
                    self.file_only_sender = true;
                }
                let extension = extension_of(c.filename.as_deref(), c.content_type);
                self.insert_file
                    .execute(params![
                        file,
                        content_type_name(c.content_type),
                        c.filename,
                        extension,
                        subject,
                        sender,
                        c.post_date_utc,
                        c.declared_bytes.filter(|_| c.total_parts == 1),
                        self.revision,
                        c.total_parts <= 1
                    ])
                    .map_err(persistence)?;
                if let Some(family) = family.and_then(|key| self.families.get_mut(&key)) {
                    family
                        .files
                        .insert(0, (file, HashSet::from([c.part_number])));
                }
                file
            }
        };
        self.insert_segment
            .execute(params![
                file,
                article,
                c.part_number,
                c.range_start,
                c.range_end
            ])
            .map_err(persistence)?;
        if file < self.first_new_file {
            self.grown.insert(file);
        }
        if stored_article {
            let added = self
                .groups_of_segment
                .query_map(params![file, article], added_group)
                .and_then(Iterator::collect)
                .map_err(persistence)?;
            self.add_groups(added);
        } else if matched.is_none() {
            // A matched file has a segment in this newsgroup already.
            self.insert_group
                .execute(params![self.group, kind, file, c.post_date_utc])
                .map_err(persistence)?;
            self.add_groups(vec![(self.group, kind, file)]);
        }
        Ok(())
    }

    pub(super) fn finish(self, db: &Connection) -> rusqlite::Result<(Found, Vec<Identified>)> {
        let mut add = db.prepare(
            "INSERT INTO group_file_counts(group_id,kind,file_count) VALUES(?1,?2,max(?3,0))
             ON CONFLICT(group_id,kind) DO UPDATE SET file_count=file_count+?3",
        )?;
        for ((group, kind), count) in &self.group_counts {
            add.execute(params![group, kind, count])?;
        }
        db.execute(
            "INSERT INTO files_fts(rowid,display_filename,normalized_subject,normalized_sender)
             SELECT file_id,display_filename,normalized_subject,normalized_sender
             FROM files WHERE file_id>=? ORDER BY file_id",
            [self.first_new_file],
        )?;
        // What the watch triggers record: files that a watch has already passed.
        let mut changed = db.prepare(
            "INSERT INTO watch_dirty_files(file_id,is_new)
             SELECT ?1,coalesce((SELECT is_new FROM watch_dirty_files WHERE file_id=?1),0)
             WHERE EXISTS (SELECT 1 FROM watches WHERE enabled=1 AND cursor_file_id>=?1)",
        )?;
        for file in &self.joined {
            changed.execute([file])?;
        }
        db.execute(
            "INSERT INTO watch_dirty_files(file_id,is_new)
             SELECT file_id,1 FROM files WHERE file_id>=?1
               AND file_id<=(SELECT max(cursor_file_id) FROM watches WHERE enabled=1)",
            [self.first_new_file],
        )?;
        // Lists read the new files from the tables until their block is stored.
        let changed: HashSet<i64> = (self.joined.iter())
            .chain(&self.left)
            .chain(&self.grown)
            .copied()
            .filter(|file| *file < self.first_new_file)
            .collect();
        note_files(db, changed)?;
        Ok((self.found, self.identified))
    }
}

/// Gives files the type that their post names. Needs the triggers, which keep the newsgroup
/// counts and the watches right.
fn identify(db: &Connection, files: &[Identified]) -> rusqlite::Result<u64> {
    let mut update = db.prepare(
        "UPDATE files SET content_type=?2,display_filename=coalesce(display_filename,?3),
                extension=coalesce(extension,?4)
         WHERE file_id=?1 AND content_type='unidentified'",
    )?;
    let mut renamed = db.prepare(
        "INSERT INTO files_fts(rowid,display_filename,normalized_subject,normalized_sender)
         SELECT file_id,display_filename,normalized_subject,normalized_sender
         FROM files WHERE file_id=?1",
    )?;
    let mut forget = db.prepare(
        "INSERT INTO files_fts(files_fts,rowid,display_filename,normalized_subject,normalized_sender)
         SELECT 'delete',file_id,display_filename,normalized_subject,normalized_sender
         FROM files WHERE file_id=?1",
    )?;
    let mut changed = 0;
    for file in files {
        forget.execute([file.file])?;
        changed += update.execute(params![
            file.file,
            content_type_name(file.kind),
            file.filename,
            extension_of(file.filename.as_deref(), file.kind),
        ])? as u64;
        renamed.execute([file.file])?;
    }
    Ok(changed)
}

impl SqliteCatalog {
    /// Store a batch of article headers and mark their article ranges, atomically.
    pub fn ingest_crawl_subranges(
        &self,
        epoch_id: EpochId,
        subranges: &[(u64, u64, &str)],
        candidates: &[CrawlCandidate],
    ) -> Result<IngestCounts, ContractError> {
        self.ingest_crawl_found(epoch_id, subranges, candidates)
            .map(|(counts, _)| counts)
    }

    /// [`Self::ingest_crawl_subranges`], and what the batch had that the catalog lacked.
    pub fn ingest_crawl_found(
        &self,
        epoch_id: EpochId,
        subranges: &[(u64, u64, &str)],
        candidates: &[CrawlCandidate],
    ) -> Result<(IngestCounts, Found), ContractError> {
        if candidates.len() > MAX_INGEST_BATCH {
            return Err(persistence(format!(
                "ingest batch exceeds {MAX_INGEST_BATCH} observations"
            )));
        }
        let mut ranges = subranges.to_vec();
        ranges.sort_unstable_by_key(|r| r.0);
        let mut previous_end = 0;
        for &(lo, hi, state) in &ranges {
            validate_bounds(lo, hi)?;
            if lo <= previous_end
                || !matches!(
                    state,
                    "unscanned" | "partial" | "processed" | "unresolved" | "pruned"
                )
            {
                return Err(persistence(
                    "overlapping subranges or unknown crawl range state",
                ));
            }
            previous_end = hi;
        }
        for candidate in candidates {
            let n = u64::try_from(candidate.article_number).map_err(persistence)?;
            if !ranges
                .get(ranges.partition_point(|r| r.1 < n))
                .is_some_and(|r| r.0 <= n)
            {
                return Err(persistence("article outside recorded crawl subranges"));
            }
        }
        self.let_checkpoint_catch_up();
        let mut handle = self.lock_after_others()?;
        let began = Instant::now();
        let header_bytes: u64 = candidates
            .iter()
            .map(|r| {
                estimated_header_bytes(
                    &r.raw_subject,
                    r.message_id.as_deref(),
                    r.sender.as_deref(),
                    r.filename.as_deref(),
                ) + r.base_subject.len() as u64
            })
            .sum();
        self.check_ingest_disk_reserve(
            self.config.min_free_bytes,
            header_bytes.saturating_add(128 * ranges.len() as u64),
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
        let mut counts = IngestCounts::default();
        let mut found = Found::default();
        let mut identified = Vec::new();
        let last_segment = || {
            tx.query_row("SELECT max(segment_id) FROM file_segments", [], |r| {
                r.get::<_, Option<i64>>(0)
            })
            .map(Option::unwrap_or_default)
            .map_err(persistence)
        };
        let segments = last_segment()?;
        let mut grown = HashSet::new();
        let mut new_senders = None;
        if !candidates.is_empty() {
            let _off = WithoutTriggers::new(&tx).map_err(persistence)?;
            let mut next_file = file_id_floor(&tx)?;
            let first_new_file = i64::try_from(next_file).map_err(persistence)?;
            let mut batch =
                Batch::new(&tx, epoch_id.get(), first_new_file, revision).map_err(persistence)?;
            self.messages.begin(&tx)?;
            batch.load_stored(&tx, &self.messages, &ranges, candidates)?;
            for candidate in candidates {
                if batch.store(candidate, &mut next_file)? {
                    counts.inserted += 1;
                } else {
                    counts.ignored += 1;
                }
            }
            grown.clone_from(&batch.grown);
            if !batch.file_only_sender && batch.left.is_empty() {
                new_senders = Some(std::mem::take(&mut batch.new_senders));
            }
            (found, identified) = batch.finish(&tx).map_err(persistence)?;
        }
        if !identified.is_empty() {
            found.identified = identify(&tx, &identified).map_err(persistence)?;
        }
        if counts.inserted > 0 || found.identified > 0 {
            preserve_file_id_floor(&tx)?;
            tx.execute(
                "UPDATE catalog_meta SET catalog_revision=? WHERE id=1",
                [revision],
            )
            .map_err(persistence)?;
        }
        for (start, end, state) in ranges {
            record_range(&tx, epoch_id, start as i64, end as i64, state)?;
        }
        let segments_now = last_segment()?;
        tx.commit().map_err(persistence)?;
        // Reclassification and NZB-only removals require a fresh union at the next read.
        if counts.inserted > 0
            && found.identified == 0
            && let Some(names) = new_senders
        {
            self.sender_dict.note_added(revision, names);
        }
        self.crawl_pace.took(candidates.len(), began.elapsed());
        self.posted_sizes.grew(segments, segments_now, grown);
        Ok((counts, found))
    }
}
