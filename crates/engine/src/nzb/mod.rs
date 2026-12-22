//! Bounded NZB 1.1 preview, import, supplemental reconciliation, and canonical export.
//!
//! Parsing never resolves DTD or custom entities (only the five predefined XML entities and
//! numeric character references), so external-entity and expansion attacks are rejected.
//! Exports carry only Usenet metadata: never credentials, provider hosts, or filesystem paths.

use crate::catalog::message_index::Messages;
use crate::catalog::{SqliteCatalog, content_type_name};
use crate::jobs::crawl::parse_binary_subject;
use crate::policies::{persistence, publication_meta};
use bindiggity_contracts::{ContentType, ContractError, FileId, QueryPublicationMeta};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_NZB_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_NZB_FILES: usize = 10_000;
pub const MAX_NZB_SEGMENTS: usize = 200_000;
const MAX_FIELD_BYTES: usize = 4096;
const MAX_MESSAGE_ID_BYTES: usize = 998;
const MAX_GROUPS_PER_FILE: usize = 256;
const MAX_SEGMENT_NUMBER: i64 = 1_000_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NzbSegmentDto {
    pub number: i64,
    pub bytes: Option<u64>,
    /// Message-ID without angle brackets, as written in NZB documents.
    pub message_id: String,
}

/// One `<file>` element after validation; segments are sorted and unique by `number`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedNzbFile {
    pub subject: String,
    pub poster: Option<String>,
    pub post_date_utc: Option<i64>,
    pub groups: Vec<String>,
    pub segments: Vec<NzbSegmentDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NzbFilePreviewDto {
    pub subject: String,
    pub poster: Option<String>,
    pub post_date_utc: Option<i64>,
    pub filename: Option<String>,
    pub content_type: ContentType,
    pub groups: Vec<String>,
    pub declared_bytes: Option<u64>,
    pub segment_count: usize,
    pub missing_segment_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NzbPreview {
    pub file_count: usize,
    pub total_segments: usize,
    pub total_declared_bytes: u64,
    pub unknown_size_files: usize,
    pub existing_article_overlaps: usize,
    pub files: Vec<NzbFilePreviewDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NzbImportOutcome {
    pub imported_files: usize,
    pub imported_segments: usize,
    pub skipped_duplicates: usize,
    pub file_ids: Vec<FileId>,
    pub meta: QueryPublicationMeta,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupplementalNzbOutcome {
    pub matched_files: usize,
    pub added_segments: usize,
    pub skipped_existing: usize,
    pub meta: QueryPublicationMeta,
}

fn malformed(detail: impl std::fmt::Display) -> ContractError {
    ContractError::InvalidQuery(format!("malformed NZB: {detail}"))
}

/// Decodes the five predefined XML entities and numeric character references only.
fn unescape_xml(raw: &str) -> Result<String, ContractError> {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp + 1..];
        let semi = tail
            .find(';')
            .filter(|&i| i <= 10)
            .ok_or_else(|| malformed("unterminated entity reference"))?;
        let name = &tail[..semi];
        let ch = match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let code = if let Some(hex) = name.strip_prefix("#x") {
                    u32::from_str_radix(hex, 16).ok()
                } else if let Some(dec) = name.strip_prefix('#') {
                    dec.parse::<u32>().ok()
                } else {
                    None
                };
                code.and_then(char::from_u32)
                    .filter(|c| *c != '\0')
                    .ok_or_else(|| malformed(format!("unsupported entity &{name};")))?
            }
        };
        out.push(ch);
        rest = &tail[semi + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn bounded_text(raw: &[u8], what: &str) -> Result<String, ContractError> {
    let text = std::str::from_utf8(raw).map_err(|_| malformed(format!("{what} is not UTF-8")))?;
    let text = unescape_xml(text)?;
    if text.len() > MAX_FIELD_BYTES {
        return Err(malformed(format!("{what} exceeds {MAX_FIELD_BYTES} bytes")));
    }
    Ok(text)
}

fn attributes(e: &BytesStart<'_>) -> Result<Vec<(Vec<u8>, String)>, ContractError> {
    let mut out = Vec::new();
    for item in e.attributes() {
        let item = item.map_err(malformed)?;
        let key = item.key.local_name().as_ref().as_bytes().to_vec();
        let what = String::from_utf8_lossy(&key).into_owned();
        out.push((key, bounded_text(item.value.as_ref().as_bytes(), &what)?));
    }
    Ok(out)
}

fn attr<'a>(attrs: &'a [(Vec<u8>, String)], name: &[u8]) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k.as_slice() == name)
        .map(|(_, v)| v.as_str())
}

fn valid_message_id(id: &str) -> Result<String, ContractError> {
    let id = id.trim();
    let bare = id
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(id);
    if bare.is_empty()
        || bare.len() > MAX_MESSAGE_ID_BYTES
        || bare
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '<' || c == '>')
    {
        return Err(malformed("invalid segment message-id"));
    }
    Ok(bare.to_owned())
}

/// Exact RFC 5536 form stored in `articles.message_id`.
fn catalog_message_id(bare: &str) -> String {
    format!("<{bare}>")
}

enum Capture {
    Group(String),
    Segment {
        number: i64,
        bytes: Option<u64>,
        text: String,
    },
}

fn open_file(attrs: &[(Vec<u8>, String)]) -> Result<ParsedNzbFile, ContractError> {
    let subject = attr(attrs, b"subject")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| malformed("file without subject"))?
        .to_owned();
    let poster = attr(attrs, b"poster")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let post_date_utc = match attr(attrs, b"date").map(str::trim) {
        Some(d) if !d.is_empty() => Some(
            d.parse::<i64>()
                .ok()
                .filter(|v| *v >= 0)
                .ok_or_else(|| malformed("invalid file date"))?,
        ),
        _ => None,
    };
    Ok(ParsedNzbFile {
        subject,
        poster,
        post_date_utc,
        groups: Vec::new(),
        segments: Vec::new(),
    })
}

fn open_segment(attrs: &[(Vec<u8>, String)]) -> Result<Capture, ContractError> {
    let number = attr(attrs, b"number")
        .and_then(|n| n.trim().parse::<i64>().ok())
        .filter(|n| (1..=MAX_SEGMENT_NUMBER).contains(n))
        .ok_or_else(|| malformed("invalid segment number"))?;
    let bytes = match attr(attrs, b"bytes").map(str::trim) {
        Some(b) if !b.is_empty() => Some(
            b.parse::<u64>()
                .ok()
                .filter(|v| i64::try_from(*v).is_ok())
                .ok_or_else(|| malformed("invalid segment bytes"))?,
        ),
        _ => None,
    };
    Ok(Capture::Segment {
        number,
        bytes,
        text: String::new(),
    })
}

fn close_file(mut file: ParsedNzbFile) -> Result<ParsedNzbFile, ContractError> {
    if file.segments.is_empty() {
        return Err(malformed("file without segments"));
    }
    file.segments.sort_by_key(|s| s.number);
    file.segments.dedup_by_key(|s| s.number);
    file.groups.sort();
    file.groups.dedup();
    Ok(file)
}

/// Parses and validates an NZB document within the documented bounds.
pub fn parse_nzb(bytes: &[u8]) -> Result<Vec<ParsedNzbFile>, ContractError> {
    if bytes.len() > MAX_NZB_BYTES {
        return Err(malformed(format!("document exceeds {MAX_NZB_BYTES} bytes")));
    }
    let mut reader = Reader::from_reader(bytes);
    let mut files = Vec::new();
    let mut total_segments = 0usize;
    let mut root_open = false;
    let mut root_seen = false;
    let mut current: Option<ParsedNzbFile> = None;
    let mut capture: Option<Capture> = None;
    loop {
        let event = reader.read_event().map_err(malformed)?;
        let (start, empty) = match &event {
            Event::Start(e) => (Some(e), false),
            Event::Empty(e) => (Some(e), true),
            _ => (None, false),
        };
        if let Some(e) = start {
            if capture.is_some() {
                return Err(malformed("unexpected element inside group or segment"));
            }
            let name = e.local_name();
            match name.as_ref() {
                "nzb" if !root_seen => {
                    root_seen = true;
                    root_open = !empty;
                }
                _ if !root_open => return Err(malformed("missing <nzb> root element")),
                "file" => {
                    if current.is_some() {
                        return Err(malformed("nested <file>"));
                    }
                    if files.len() >= MAX_NZB_FILES {
                        return Err(malformed(format!("more than {MAX_NZB_FILES} files")));
                    }
                    let file = open_file(&attributes(e)?)?;
                    if empty {
                        files.push(close_file(file)?);
                    } else {
                        current = Some(file);
                    }
                }
                "group" if current.is_some() => {
                    if empty {
                        return Err(malformed("empty group"));
                    }
                    capture = Some(Capture::Group(String::new()));
                }
                "segment" if current.is_some() => {
                    total_segments += 1;
                    if total_segments > MAX_NZB_SEGMENTS {
                        return Err(malformed(format!("more than {MAX_NZB_SEGMENTS} segments")));
                    }
                    if empty {
                        return Err(malformed("segment without message-id"));
                    }
                    capture = Some(open_segment(&attributes(e)?)?);
                }
                _ => {}
            }
            continue;
        }
        match event {
            Event::Text(t) => {
                if let Some(cap) = capture.as_mut() {
                    let text = unescape_xml(t.as_ref())?;
                    match cap {
                        Capture::Group(s) | Capture::Segment { text: s, .. } => s.push_str(&text),
                    }
                }
            }
            // `&amp;` and the like arrive as their own event between text pieces.
            Event::GeneralRef(name) => {
                if let Some(cap) = capture.as_mut() {
                    let text = unescape_xml(&format!("&{};", &*name))?;
                    match cap {
                        Capture::Group(s) | Capture::Segment { text: s, .. } => s.push_str(&text),
                    }
                }
            }
            Event::CData(t) => {
                if let Some(cap) = capture.as_mut() {
                    let text: &str = t.as_ref();
                    match cap {
                        Capture::Group(s) | Capture::Segment { text: s, .. } => s.push_str(text),
                    }
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                "group" | "segment" => {
                    let file = current.as_mut().ok_or_else(|| malformed("stray end tag"))?;
                    match capture.take() {
                        Some(Capture::Group(name)) => {
                            let name = name.trim();
                            if name.is_empty() || name.len() > MAX_FIELD_BYTES {
                                return Err(malformed("invalid group name"));
                            }
                            if file.groups.len() >= MAX_GROUPS_PER_FILE {
                                return Err(malformed("too many groups"));
                            }
                            file.groups.push(name.to_owned());
                        }
                        Some(Capture::Segment {
                            number,
                            bytes,
                            text,
                        }) => file.segments.push(NzbSegmentDto {
                            number,
                            bytes,
                            message_id: valid_message_id(&text)?,
                        }),
                        None => return Err(malformed("stray end tag")),
                    }
                }
                "file" => {
                    let file = current.take().ok_or_else(|| malformed("stray </file>"))?;
                    files.push(close_file(file)?);
                }
                "nzb" => root_open = false,
                _ => {}
            },
            Event::Eof => break,
            // Declarations, comments, processing instructions and DOCTYPE are inert, but any
            // other event inside captured text is refused.
            _ => {
                if capture.is_some() {
                    return Err(malformed("unsupported content inside group or segment"));
                }
            }
        }
    }
    if !root_seen || root_open || current.is_some() || capture.is_some() {
        return Err(malformed("truncated document"));
    }
    Ok(files)
}

fn declared_bytes(file: &ParsedNzbFile) -> Option<u64> {
    file.segments
        .iter()
        .try_fold(0u64, |acc, s| Some(acc.saturating_add(s.bytes?)))
}

/// Expected part count: the subject's `(n/N)` marker or the highest segment number seen.
fn expected_parts(subject: &str, highest: i64) -> i64 {
    i64::from(parse_binary_subject(subject).total_parts).max(highest)
}

fn preview_file(file: &ParsedNzbFile) -> NzbFilePreviewDto {
    let parsed = parse_binary_subject(&file.subject);
    let highest = file.segments.last().map_or(0, |s| s.number);
    let expected = expected_parts(&file.subject, highest);
    NzbFilePreviewDto {
        subject: file.subject.clone(),
        poster: file.poster.clone(),
        post_date_utc: file.post_date_utc,
        filename: parsed.filename,
        content_type: parsed.content_type,
        groups: file.groups.clone(),
        declared_bytes: declared_bytes(file),
        segment_count: file.segments.len(),
        missing_segment_count: usize::try_from(expected)
            .unwrap_or(0)
            .saturating_sub(file.segments.len()),
    }
}

/// Previews an NZB and counts segments whose Message-ID is already catalogued.
pub fn parse_nzb_preview(
    catalog: &SqliteCatalog,
    bytes: &[u8],
) -> Result<NzbPreview, ContractError> {
    let files = parse_nzb(bytes)?;
    let handle = catalog.lock()?;
    let messages: Vec<_> = files
        .iter()
        .flat_map(|f| &f.segments)
        .map(|s| catalog_message_id(&s.message_id))
        .collect();
    let messages: Vec<&str> = messages.iter().map(|m| &**m).collect();
    catalog.messages.begin(&handle.conn)?;
    let known = catalog.messages.find(&handle.conn, &messages)?;
    let overlaps = messages.iter().filter(|m| known.contains_key(**m)).count();
    drop(handle);
    let previews: Vec<_> = files.iter().map(preview_file).collect();
    Ok(NzbPreview {
        file_count: previews.len(),
        total_segments: previews.iter().map(|f| f.segment_count).sum(),
        total_declared_bytes: files
            .iter()
            .flat_map(|f| &f.segments)
            .filter_map(|s| s.bytes)
            .fold(0u64, u64::saturating_add),
        unknown_size_files: previews
            .iter()
            .filter(|f| f.declared_bytes.is_none())
            .count(),
        existing_article_overlaps: overlaps,
        files: previews,
    })
}

/// Returns the article for `segment`, inserting an unlocated article when it is new.
fn upsert_article(
    conn: &Connection,
    messages: &Messages,
    file: &ParsedNzbFile,
    segment: &NzbSegmentDto,
) -> Result<i64, ContractError> {
    let message_id = catalog_message_id(&segment.message_id);
    if let Some(id) = messages.find(conn, &[&message_id])?.remove(&*message_id) {
        return Ok(id);
    }
    let declared = segment
        .bytes
        .map(i64::try_from)
        .transpose()
        .map_err(persistence)?;
    let id = conn
        .prepare_cached(
            "INSERT INTO articles(message_id,raw_subject,raw_sender,post_date_utc,declared_bytes)
         VALUES(?1,?2,?3,?4,?5)",
        )
        .and_then(|mut q| {
            q.insert(params![
                message_id,
                file.subject,
                file.poster,
                file.post_date_utc,
                declared
            ])
        })
        .map_err(persistence)?;
    messages.inserted(&message_id, id)?;
    Ok(id)
}

/// Byte ranges are unknown until yEnc part headers are fetched, so segments start as `0..=0`.
fn insert_segment(
    conn: &Connection,
    file_id: i64,
    article_id: i64,
    part: i64,
) -> Result<(), ContractError> {
    conn.prepare_cached(
        "INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end)
         VALUES(?1,?2,?3,0,0)",
    )
    .and_then(|mut q| q.execute(params![file_id, article_id, part]))
    .map(drop)
    .map_err(persistence)
}

fn segment_owner_ids(
    conn: &Connection,
    messages: &Messages,
    file: &ParsedNzbFile,
) -> Result<BTreeSet<i64>, ContractError> {
    let ids: Vec<_> = file
        .segments
        .iter()
        .map(|s| catalog_message_id(&s.message_id))
        .collect();
    let ids: Vec<&str> = ids.iter().map(|m| &**m).collect();
    let mut owners = BTreeSet::new();
    let mut stmt = conn
        .prepare_cached("SELECT DISTINCT file_id FROM file_segments WHERE article_id=?1")
        .map_err(persistence)?;
    for article in messages.find(conn, &ids)?.into_values() {
        for id in stmt
            .query_map([article], |r| r.get::<_, i64>(0))
            .map_err(persistence)?
        {
            owners.insert(id.map_err(persistence)?);
        }
    }
    Ok(owners)
}

/// Imports NZB files as new logical files. A file whose segments already belong to a catalogued
/// logical file is skipped as a duplicate (use `reconcile_supplemental_nzb` to extend it).
pub fn import_nzb_into_catalog(
    catalog: &SqliteCatalog,
    bytes: &[u8],
) -> Result<NzbImportOutcome, ContractError> {
    let files = parse_nzb(bytes)?;
    let mut handle = catalog.lock()?;
    let tx = handle
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(persistence)?;
    let revision = publication_meta(&tx)?
        .catalog_revision
        .checked_add(1)
        .ok_or_else(|| persistence("catalog revision overflow"))?;
    catalog.messages.begin(&tx)?;
    let mut next_file_id = crate::catalog::file_id_floor(&tx)?;
    let mut imported_segments = 0;
    let mut skipped_duplicates = 0;
    let mut file_ids = Vec::new();
    for file in &files {
        if !segment_owner_ids(&tx, &catalog.messages, file)?.is_empty() {
            skipped_duplicates += 1;
            continue;
        }
        let preview = preview_file(file);
        let parsed = parse_binary_subject(&file.subject);
        let file_id = crate::catalog::allocate_file_id(&mut next_file_id)?.get();
        let extension = preview
            .filename
            .as_deref()
            .and_then(|name| std::path::Path::new(name).extension()?.to_str())
            .map(str::to_lowercase);
        let completeness = if preview.missing_segment_count > 0 {
            "known_incomplete"
        } else {
            "unknown"
        };
        tx.execute(
            "INSERT INTO files(file_id,content_type,display_filename,extension,normalized_subject,
                               normalized_sender,post_date_utc,known_bytes,completeness,availability,
                               created_revision)
             VALUES(?1,?2,?3,?4,?5,?6,?7,NULL,?8,'unknown',?9)",
            params![
                file_id,
                content_type_name(preview.content_type),
                preview.filename,
                extension,
                parsed.base_subject.to_lowercase(),
                file.poster.as_deref().map(str::to_lowercase),
                file.post_date_utc,
                completeness,
                revision
            ],
        )
        .map_err(persistence)?;
        tx.execute(
            "INSERT INTO files_fts(rowid,display_filename,normalized_subject,normalized_sender)
             SELECT file_id,display_filename,normalized_subject,normalized_sender FROM files WHERE file_id=?1",
            [file_id],
        )
        .map_err(persistence)?;
        for segment in &file.segments {
            let article_id = upsert_article(&tx, &catalog.messages, file, segment)?;
            insert_segment(&tx, file_id, article_id, segment.number)?;
            imported_segments += 1;
        }
        file_ids.push(FileId::new(file_id).ok_or_else(|| persistence("invalid file_id"))?);
    }
    if !file_ids.is_empty() {
        crate::catalog::preserve_file_id_floor(&tx)?;
        tx.execute(
            "UPDATE catalog_meta SET catalog_revision=?1 WHERE id=1",
            [revision],
        )
        .map_err(persistence)?;
    }
    let meta = publication_meta(&tx)?;
    tx.commit().map_err(persistence)?;
    Ok(NzbImportOutcome {
        imported_files: file_ids.len(),
        imported_segments,
        skipped_duplicates,
        file_ids,
        meta,
    })
}

/// Adds missing parts from a supplemental NZB to already-catalogued logical files. A file matches
/// by a shared segment Message-ID, else by a unique `(display_filename, sender)` pair; ambiguous
/// or unmatched NZB files are ignored.
pub fn reconcile_supplemental_nzb(
    catalog: &SqliteCatalog,
    bytes: &[u8],
) -> Result<SupplementalNzbOutcome, ContractError> {
    let files = parse_nzb(bytes)?;
    let mut handle = catalog.lock()?;
    let tx = handle
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(persistence)?;
    catalog.messages.begin(&tx)?;
    let mut matched_files = 0;
    let mut added_segments = 0;
    let mut skipped_existing = 0;
    for file in &files {
        let mut owners = segment_owner_ids(&tx, &catalog.messages, file)?;
        if owners.is_empty()
            && let Some(name) = parse_binary_subject(&file.subject).filename
        {
            let sender = file.poster.as_deref().map(str::to_lowercase);
            let mut stmt = tx
                .prepare_cached(
                    "SELECT file_id FROM files WHERE display_filename=?1 AND normalized_sender IS ?2
                     ORDER BY file_id LIMIT 2",
                )
                .map_err(persistence)?;
            for id in stmt
                .query_map(params![name, sender], |r| r.get::<_, i64>(0))
                .map_err(persistence)?
            {
                owners.insert(id.map_err(persistence)?);
            }
        }
        let mut owners = owners.into_iter();
        let (Some(file_id), None) = (owners.next(), owners.next()) else {
            continue;
        };
        matched_files += 1;
        for segment in &file.segments {
            let present: bool = tx
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM file_segments
                     WHERE file_id=?1 AND variant_id=1 AND part_number=?2)",
                )
                .and_then(|mut q| q.query_row(params![file_id, segment.number], |r| r.get(0)))
                .map_err(persistence)?;
            if present {
                skipped_existing += 1;
                continue;
            }
            let article_id = upsert_article(&tx, &catalog.messages, file, segment)?;
            insert_segment(&tx, file_id, article_id, segment.number)?;
            added_segments += 1;
        }
        let (present, highest): (i64, i64) = tx
            .query_row(
                "SELECT count(DISTINCT part_number),COALESCE(MAX(part_number),0)
                 FROM file_segments WHERE file_id=?1 AND variant_id=1",
                [file_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(persistence)?;
        if present >= expected_parts(&file.subject, highest) {
            tx.execute(
                "UPDATE files SET completeness='unknown'
                 WHERE file_id=?1 AND completeness='known_incomplete'",
                [file_id],
            )
            .map_err(persistence)?;
        }
    }
    if added_segments > 0 {
        crate::policies::bump_catalog_revision(&tx)?;
    }
    let meta = publication_meta(&tx)?;
    tx.commit().map_err(persistence)?;
    Ok(SupplementalNzbOutcome {
        matched_files,
        added_segments,
        skipped_existing,
        meta,
    })
}

fn push_attr(xml: &mut String, name: &str, value: &str) {
    xml.push(' ');
    xml.push_str(name);
    xml.push_str("=\"");
    xml.push_str(&quick_xml::escape::escape(value));
    xml.push('"');
}

/// Canonical, deterministic NZB 1.1 export (files ascending by ID, segments by part number).
/// Groups come from crawled source observations; NZB-only imports carry none.
pub fn export_nzb(catalog: &SqliteCatalog, file_ids: &[FileId]) -> Result<String, ContractError> {
    let ids: BTreeSet<i64> = file_ids.iter().map(|id| id.get()).collect();
    if ids.len() > MAX_NZB_FILES {
        return Err(ContractError::InvalidQuery(format!(
            "export exceeds {MAX_NZB_FILES} files"
        )));
    }
    let handle = catalog.lock()?;
    let conn = &handle.conn;
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE nzb PUBLIC \"-//newzBin//DTD NZB 1.1//EN\" \"http://www.newzbin.com/DTD/nzb/nzb-1.1.dtd\">\n\
         <nzb xmlns=\"http://www.newzbin.com/DTD/2003/nzb\">\n",
    );
    for id in ids {
        let file: Option<(Option<String>, Option<String>, Option<i64>)> = conn
            .query_row(
                "SELECT normalized_subject,normalized_sender,post_date_utc FROM files WHERE file_id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(persistence)?;
        let Some((norm_subject, norm_sender, file_date)) = file else {
            return Err(ContractError::InvalidQuery(format!("unknown file_id {id}")));
        };
        let mut stmt = conn
            .prepare_cached(
                "SELECT s.part_number,a.message_id,a.declared_bytes,a.raw_subject,a.raw_sender,a.post_date_utc
                 FROM file_segments s JOIN articles a ON a.article_id=s.article_id
                 WHERE s.file_id=?1 AND a.message_id IS NOT NULL
                 ORDER BY s.part_number,s.variant_id,s.segment_id",
            )
            .map_err(persistence)?;
        type SegmentRow = (
            i64,
            String,
            Option<i64>,
            String,
            Option<String>,
            Option<i64>,
        );
        let rows = stmt
            .query_map([id], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })
            .map_err(persistence)?
            .collect::<rusqlite::Result<Vec<SegmentRow>>>()
            .map_err(persistence)?;
        let Some(first) = rows.first() else {
            continue;
        };
        let subject = Some(first.3.clone())
            .filter(|s| !s.is_empty())
            .or(norm_subject)
            .unwrap_or_default();
        let poster = first.4.clone().or(norm_sender);
        let date = file_date.or(first.5);
        xml.push_str("  <file");
        if let Some(poster) = &poster {
            push_attr(&mut xml, "poster", poster);
        }
        if let Some(date) = date {
            push_attr(&mut xml, "date", &date.to_string());
        }
        push_attr(&mut xml, "subject", &subject);
        xml.push_str(">\n    <groups>\n");
        let mut groups = conn
            .prepare_cached(
                "SELECT DISTINCT ng.group_name FROM file_segments seg
                 JOIN article_locations loc ON loc.article_id=seg.article_id
                 JOIN numbering_epochs ep ON ep.epoch_id=loc.epoch_id
                 JOIN newsgroups ng ON ng.group_id=ep.group_id
                 WHERE seg.file_id=?1 ORDER BY ng.group_name",
            )
            .map_err(persistence)?;
        for group in groups
            .query_map([id], |r| r.get::<_, String>(0))
            .map_err(persistence)?
        {
            xml.push_str("      <group>");
            xml.push_str(&quick_xml::escape::escape(
                group.map_err(persistence)?.as_str(),
            ));
            xml.push_str("</group>\n");
        }
        xml.push_str("    </groups>\n    <segments>\n");
        let mut last_part = None;
        for (part, message_id, declared, ..) in &rows {
            if last_part == Some(*part) {
                continue;
            }
            last_part = Some(*part);
            let bare = message_id
                .strip_prefix('<')
                .and_then(|s| s.strip_suffix('>'))
                .unwrap_or(message_id.as_str());
            xml.push_str("      <segment");
            if let Some(bytes) = declared {
                push_attr(&mut xml, "bytes", &bytes.to_string());
            }
            push_attr(&mut xml, "number", &part.to_string());
            xml.push('>');
            xml.push_str(&quick_xml::escape::escape(bare));
            xml.push_str("</segment>\n");
        }
        xml.push_str("    </segments>\n  </file>\n");
    }
    xml.push_str("</nzb>\n");
    Ok(xml)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_support::{count, unique_temp_dir};

    fn nzb(files: &[(&str, &[(i64, &str)])]) -> String {
        let mut xml = String::from(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!DOCTYPE nzb PUBLIC \"-//newzBin//DTD NZB 1.1//EN\" \"http://www.newzbin.com/DTD/nzb/nzb-1.1.dtd\">\n<nzb xmlns=\"http://www.newzbin.com/DTD/2003/nzb\">\n<head><meta type=\"title\">t</meta></head>\n",
        );
        for (subject, segments) in files {
            let subject = quick_xml::escape::escape(*subject);
            xml.push_str(&format!(
                "<file poster=\"Poster &lt;p@example.invalid&gt;\" date=\"1700000000\" subject=\"{subject}\">\n<groups><group>alt.binaries.test</group></groups>\n<segments>\n"
            ));
            for (number, id) in *segments {
                xml.push_str(&format!(
                    "<segment bytes=\"1000\" number=\"{number}\">{id}</segment>\n"
                ));
            }
            xml.push_str("</segments>\n</file>\n");
        }
        xml.push_str("</nzb>\n");
        xml
    }

    fn catalog(label: &str) -> (SqliteCatalog, std::path::PathBuf) {
        let dir = unique_temp_dir(label);
        let catalog = SqliteCatalog::open(&dir.join("catalog")).unwrap();
        (catalog, dir)
    }

    /// F-027: an escaped character inside a Message-ID or group name.
    #[test]
    fn escaped_text_is_decoded_and_unknown_entities_are_refused() {
        let xml = nzb(&[("a.jpg", &[(1, "&lt;x&amp;y&#38;z$1@test&gt;")])]);
        let files = parse_nzb(xml.as_bytes()).unwrap();
        assert_eq!(files[0].segments[0].message_id, "x&y&z$1@test");
        let custom = nzb(&[("a.jpg", &[(1, "x&secret;y@test")])]);
        assert!(parse_nzb(custom.as_bytes()).is_err());
    }

    #[test]
    fn deleted_ids_stay_retired_across_reopen_crawl_and_import() {
        let (db, dir) = catalog("file_id_floor");
        let (_, _, epoch) = db
            .ensure_provider_group_epoch("primary", "news.example", 563, "alt.test")
            .unwrap();
        let first = nzb(&[("first.jpg", &[(1, "first@test")])]);
        assert_eq!(
            import_nzb_into_catalog(&db, first.as_bytes())
                .unwrap()
                .file_ids,
            [FileId(1)]
        );
        // Existing catalogs can predate the persisted allocator.
        db.lock()
            .unwrap()
            .conn
            .execute(
                "DELETE FROM settings WHERE key='monotonic_file_id_floor'",
                [],
            )
            .unwrap();
        crate::policies::PolicyEngine(&db)
            .purge_file_metadata(FileId(1))
            .unwrap();
        drop(db);
        let db = SqliteCatalog::open(&dir.join("catalog")).unwrap();
        let post = crate::catalog::CrawlCandidate {
            message_id: Some("<next@test>".into()),
            raw_subject: "next.jpg".into(),
            base_subject: "next.jpg".into(),
            sender: None,
            post_date_utc: None,
            declared_bytes: Some(3),
            article_number: 1,
            observed_at_utc: 0,
            filename: Some("next.jpg".into()),
            content_type: ContentType::Photos,
            part_number: 1,
            total_parts: 1,
            range_start: 0,
            range_end: 2,
        };
        db.ingest_crawl_batch(epoch, 1, 1, "processed", &[post])
            .unwrap();
        assert_eq!(count(&db, "SELECT max(file_id) FROM files"), 2);
        crate::policies::PolicyEngine(&db)
            .purge_file_metadata(FileId(2))
            .unwrap();
        assert_eq!(
            import_nzb_into_catalog(&db, first.as_bytes())
                .unwrap()
                .file_ids,
            [FileId(3)]
        );
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_counts_missing_parts_and_existing_overlaps() {
        let (catalog, dir) = catalog("nzb_preview");
        catalog
            .lock()
            .unwrap()
            .conn
            .execute(
                "INSERT INTO articles(message_id,raw_subject) VALUES('<b1@test.invalid>','x')",
                [],
            )
            .unwrap();
        let doc = nzb(&[
            (
                "pics \"a.jpg\" yEnc (1/2)",
                &[(1, "a1@test.invalid"), (2, "a2@test.invalid")],
            ),
            (
                "\"b.rar\" yEnc (1/3)",
                &[(1, "b1@test.invalid"), (3, "b3@test.invalid")],
            ),
        ]);
        let preview = parse_nzb_preview(&catalog, doc.as_bytes()).unwrap();
        assert_eq!(preview.file_count, 2);
        assert_eq!(preview.total_segments, 4);
        assert_eq!(preview.total_declared_bytes, 4000);
        assert_eq!(preview.unknown_size_files, 0);
        assert_eq!(preview.existing_article_overlaps, 1);
        assert_eq!(preview.files[0].filename.as_deref(), Some("a.jpg"));
        assert_eq!(preview.files[0].content_type, ContentType::Photos);
        assert_eq!(preview.files[0].missing_segment_count, 0);
        assert_eq!(
            preview.files[0].poster.as_deref(),
            Some("Poster <p@example.invalid>")
        );
        assert_eq!(preview.files[1].content_type, ContentType::Archives);
        assert_eq!(preview.files[1].missing_segment_count, 1);
        assert_eq!(preview.files[1].groups, vec!["alt.binaries.test"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn import_export_round_trip_and_duplicate_skip() {
        let (catalog, dir) = catalog("nzb_round_trip");
        let doc = nzb(&[
            (
                "\"c.mkv\" yEnc (1/2)",
                &[(2, "c2@test.invalid"), (1, "c1@test.invalid")],
            ),
            ("\"d.jpg\" yEnc (1/1)", &[(1, "d1@test.invalid")]),
        ]);
        let outcome = import_nzb_into_catalog(&catalog, doc.as_bytes()).unwrap();
        assert_eq!(outcome.imported_files, 2);
        assert_eq!(outcome.imported_segments, 3);
        assert_eq!(outcome.skipped_duplicates, 0);
        assert_eq!(count(&catalog, "SELECT count(*) FROM files"), 2);
        assert_eq!(
            count(
                &catalog,
                "SELECT count(*) FROM files_fts WHERE files_fts MATCH 'mkv'"
            ),
            1
        );

        let exported = export_nzb(&catalog, &outcome.file_ids).unwrap();
        assert_eq!(exported, export_nzb(&catalog, &outcome.file_ids).unwrap());
        assert!(!exported.contains('\\') && !exported.contains("<c1@"));
        let original = parse_nzb(doc.as_bytes()).unwrap();
        let round = parse_nzb(exported.as_bytes()).unwrap();
        assert_eq!(round.len(), original.len());
        for (a, b) in original.iter().zip(&round) {
            assert_eq!(a.subject, b.subject);
            assert_eq!(a.poster, b.poster);
            assert_eq!(a.post_date_utc, b.post_date_utc);
            assert_eq!(a.segments, b.segments);
        }
        let preview = parse_nzb_preview(&catalog, exported.as_bytes()).unwrap();
        assert_eq!(preview.existing_article_overlaps, 3);

        let again = import_nzb_into_catalog(&catalog, exported.as_bytes()).unwrap();
        assert_eq!(again.imported_files, 0);
        assert_eq!(again.skipped_duplicates, 2);
        assert_eq!(again.meta.catalog_revision, outcome.meta.catalog_revision);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn supplemental_nzb_adds_missing_part() {
        let (catalog, dir) = catalog("nzb_supplemental");
        let partial = nzb(&[(
            "\"e.rar\" yEnc (1/3)",
            &[(1, "e1@test.invalid"), (3, "e3@test.invalid")],
        )]);
        let imported = import_nzb_into_catalog(&catalog, partial.as_bytes()).unwrap();
        assert_eq!(
            count(
                &catalog,
                "SELECT count(*) FROM files WHERE completeness='known_incomplete'"
            ),
            1
        );
        let full = nzb(&[(
            "\"e.rar\" yEnc (1/3)",
            &[
                (1, "e1@test.invalid"),
                (2, "e2@test.invalid"),
                (3, "e3@test.invalid"),
            ],
        )]);
        let outcome = reconcile_supplemental_nzb(&catalog, full.as_bytes()).unwrap();
        assert_eq!(outcome.matched_files, 1);
        assert_eq!(outcome.added_segments, 1);
        assert_eq!(outcome.skipped_existing, 2);
        assert!(outcome.meta.catalog_revision > imported.meta.catalog_revision);
        assert_eq!(count(&catalog, "SELECT count(*) FROM file_segments"), 3);
        assert_eq!(
            count(
                &catalog,
                "SELECT count(*) FROM files WHERE completeness='known_incomplete'"
            ),
            0
        );
        // Matching by filename + poster when no Message-ID overlaps.
        let only_new = nzb(&[("\"e.rar\" yEnc (1/4)", &[(4, "e4@test.invalid")])]);
        let outcome = reconcile_supplemental_nzb(&catalog, only_new.as_bytes()).unwrap();
        assert_eq!((outcome.matched_files, outcome.added_segments), (1, 1));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_malformed_and_oversized_documents() {
        let ok_file =
            "<file subject=\"s\"><segments><segment number=\"1\">a@b</segment></segments></file>";
        for doc in [
            "not xml at all".to_owned(),
            format!("<nzb>{ok_file}"),
            "<nzb><file subject=\"s\"><segments><segment number=\"1\">a@b</segment></segments></nzb>"
                .to_owned(),
            ok_file.to_owned(),
            "<nzb><file subject=\"s\"><segments><segment number=\"0\">a@b</segment></segments></file></nzb>".to_owned(),
            "<nzb><file subject=\"s\"><segments><segment number=\"1\">a b@c</segment></segments></file></nzb>".to_owned(),
            "<nzb><file subject=\"s\"><segments><segment number=\"1\">&xxe;</segment></segments></file></nzb>".to_owned(),
            "<nzb><file subject=\"s\"><segments></segments></file></nzb>".to_owned(),
            "<nzb><file><segments><segment number=\"1\">a@b</segment></segments></file></nzb>".to_owned(),
        ] {
            assert!(
                matches!(parse_nzb(doc.as_bytes()), Err(ContractError::InvalidQuery(_))),
                "{doc}"
            );
        }
        assert!(parse_nzb(format!("<nzb>{ok_file}</nzb>").as_bytes()).is_ok());
        let oversized = vec![b' '; MAX_NZB_BYTES + 1];
        assert!(matches!(
            parse_nzb(&oversized),
            Err(ContractError::InvalidQuery(_))
        ));
        let mut many = String::from("<nzb><file subject=\"s\"><segments>");
        for n in 1..=MAX_NZB_SEGMENTS + 1 {
            many.push_str(&format!("<segment number=\"1\">{n}@x</segment>"));
        }
        many.push_str("</segments></file></nzb>");
        assert!(matches!(
            parse_nzb(many.as_bytes()),
            Err(ContractError::InvalidQuery(_))
        ));
    }
}
