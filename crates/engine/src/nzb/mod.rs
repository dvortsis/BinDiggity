//! Bounded NZB 1.1 preview, import, supplemental reconciliation, and canonical export.
//!
//! Parsing never resolves DTD or custom entities (only the five predefined XML entities and
//! numeric character references), so external-entity and expansion attacks are rejected.
//! Exports carry only Usenet metadata: never credentials, provider hosts, or filesystem paths.

use crate::catalog::message_index::Messages;
use crate::catalog::{NewsgroupRow, SqliteCatalog, content_type_name};
use crate::jobs::crawl::parse_binary_subject;
use crate::passwords::{self, PasswordSource};
use crate::policies::{persistence, publication_meta};
use bindiggity_contracts::{ContentType, ContractError, FileId, QueryPublicationMeta};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub(crate) mod summary;

/// A 1 TiB post is about 1.4 million articles and a little over 100 MB of NZB.
pub const MAX_NZB_BYTES: usize = 192 * 1024 * 1024;
pub const MAX_NZB_FILES: usize = 100_000;
pub const MAX_NZB_SEGMENTS: usize = 2_000_000;
const MAX_FIELD_BYTES: usize = 4096;
const MAX_MESSAGE_ID_BYTES: usize = 998;
const MAX_GROUPS_PER_FILE: usize = 256;
const MAX_SEGMENT_NUMBER: i64 = 1_000_000;
const MAX_PASSWORDS: usize = 16;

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
    /// Segments dropped because another one in the file has the same number or Message-ID.
    pub duplicate_segments: usize,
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
    pub duplicate_segment_count: usize,
    /// The catalogued file that already owns an article of this one.
    pub existing_file_id: Option<FileId>,
    /// A queued, running or paused download already targets `existing_file_id`.
    pub download_active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NzbPreview {
    pub file_count: usize,
    pub total_segments: usize,
    pub total_declared_bytes: u64,
    pub unknown_size_files: usize,
    pub existing_article_overlaps: usize,
    /// Files the import would skip. When this equals `file_count`, the NZB adds nothing new.
    pub existing_files: usize,
    /// The NZB or its file name holds an archive password, which an import stores.
    pub has_password: bool,
    pub files: Vec<NzbFilePreviewDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NzbImportOutcome {
    pub imported_files: usize,
    pub imported_segments: usize,
    pub skipped_duplicates: usize,
    /// Archive passwords that the catalog did not have yet.
    pub stored_passwords: usize,
    /// The newsgroup under which most of the files are listed.
    pub newsgroup: Option<NewsgroupRow>,
    pub file_ids: Vec<FileId>,
    pub meta: QueryPublicationMeta,
}

/// Why an NZB file is thought to describe the same binary as a catalogued file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupplementalEvidence {
    /// They have at least one article in common.
    SharedArticles,
    /// Only the filename and poster agree, which does not prove the content is the same.
    NameAndPoster,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupplementalMatch {
    pub subject: String,
    pub evidence: SupplementalEvidence,
    pub shared_articles: usize,
    /// Parts the catalogued file has no article for.
    pub new_parts: Vec<i64>,
    /// Parts that already have a different article. The new one becomes an alternative that is
    /// tried only when the existing article cannot be fetched.
    pub alternative_parts: Vec<i64>,
    pub new_declared_bytes: u64,
}

/// What attaching a supplemental NZB to one catalogued file would change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupplementalProposal {
    pub file_id: FileId,
    pub expected_parts: i64,
    pub missing_parts_before: i64,
    pub missing_parts_after: i64,
    pub matches: Vec<SupplementalMatch>,
    pub unmatched_files: usize,
    /// True when a match rests on the name alone and needs the user's agreement.
    pub needs_confirmation: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupplementalNzbOutcome {
    pub added_segments: usize,
    pub added_alternatives: usize,
    pub proposal: SupplementalProposal,
    pub meta: QueryPublicationMeta,
}

/// Facts to show before an export, because the reader of the NZB cannot see them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NzbExportReport {
    pub file_count: usize,
    pub total_segments: usize,
    pub missing_parts: u64,
    pub incomplete_files: Vec<FileId>,
    /// Files without any article, which are left out of the export.
    pub empty_files: Vec<FileId>,
    pub unnamed_files: usize,
    pub without_groups: usize,
    /// Files whose articles were not confirmed to be on a server.
    pub unconfirmed_availability: usize,
    pub unavailable_files: usize,
    /// Every file has the same stored archive password, so the NZB carries it.
    pub includes_password: bool,
}

impl NzbExportReport {
    /// An export with missing parts is made only when the user asks for it explicitly.
    pub fn is_incomplete(&self) -> bool {
        !self.incomplete_files.is_empty() || !self.empty_files.is_empty()
    }
}

fn malformed(detail: impl std::fmt::Display) -> ContractError {
    ContractError::InvalidQuery(format!("malformed NZB: {detail}"))
}

/// Resolves one of the five predefined XML entities or a numeric character reference.
fn resolve_entity(name: &str) -> Result<char, ContractError> {
    let code = match name {
        "amp" => return Ok('&'),
        "lt" => return Ok('<'),
        "gt" => return Ok('>'),
        "quot" => return Ok('"'),
        "apos" => return Ok('\''),
        _ => name.strip_prefix('#').and_then(|n| {
            n.strip_prefix(['x', 'X']).map_or_else(
                || n.parse::<u32>().ok(),
                |hex| u32::from_str_radix(hex, 16).ok(),
            )
        }),
    };
    code.and_then(char::from_u32)
        .filter(|c| *c != '\0')
        .ok_or_else(|| malformed(format!("unsupported entity &{name};")))
}

/// Decodes entity references. An ampersand that does not start one is kept as written,
/// because many indexers never escaped it.
fn unescape_xml(raw: &str) -> Result<String, ContractError> {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp + 1..];
        // No further than the longest name, because a document can have millions of ampersands.
        let end = tail.bytes().take(11).position(|b| b == b';');
        let name = end.map(|semi| &tail[..semi]).filter(|name| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'#')
        });
        if let Some(name) = name {
            out.push(resolve_entity(name)?);
            rest = &tail[name.len() + 1..];
        } else {
            out.push('&');
            rest = tail;
        }
    }
    out.push_str(rest);
    Ok(out)
}

fn bounded_text(raw: &str, what: &str) -> Result<String, ContractError> {
    let text = unescape_xml(raw)?;
    if text.len() > MAX_FIELD_BYTES {
        return Err(malformed(format!("{what} exceeds {MAX_FIELD_BYTES} bytes")));
    }
    Ok(text)
}

/// Older indexers wrote Latin-1, with or without declaring it, and others declare Latin-1 but
/// write UTF-8. So the bytes come first: valid UTF-8 is read as such. Anything else is read as
/// its byte order mark or its declaration says, and as Windows-1252, which extends Latin-1,
/// when neither says anything useful.
fn decode_document(bytes: &[u8]) -> Cow<'_, str> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Cow::Borrowed(text);
    }
    if let Some((encoding, mark)) = encoding_rs::Encoding::for_bom(bytes) {
        return encoding.decode_without_bom_handling(&bytes[mark..]).0;
    }
    let encoding = declared_encoding(bytes)
        .filter(|declared| declared.is_ascii_compatible() && *declared != encoding_rs::UTF_8)
        .unwrap_or(encoding_rs::WINDOWS_1252);
    encoding.decode_without_bom_handling(bytes).0
}

/// From `<?xml version="1.0" encoding="..."?>`.
fn declared_encoding(bytes: &[u8]) -> Option<&'static encoding_rs::Encoding> {
    let start = String::from_utf8_lossy(&bytes[..bytes.len().min(200)]);
    let (declaration, _) = start.trim_start().strip_prefix("<?xml")?.split_once("?>")?;
    let value = declaration.split_once("encoding")?.1.trim_start();
    let value = value.strip_prefix('=')?.trim_start();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let (label, _) = value[1..].split_once(quote)?;
    encoding_rs::Encoding::for_label(label.as_bytes())
}

fn attributes(e: &BytesStart<'_>) -> Result<Vec<(Vec<u8>, String)>, ContractError> {
    let mut out = Vec::new();
    for item in e.attributes() {
        let item = item.map_err(malformed)?;
        let key = item.key.local_name().as_ref().as_bytes().to_vec();
        let what = String::from_utf8_lossy(&key).into_owned();
        out.push((key, bounded_text(item.value.as_ref(), &what)?));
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
        duplicate_segments: 0,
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
    let listed = file.segments.len();
    let mut seen = HashSet::with_capacity(listed);
    let unique: Vec<bool> = file
        .segments
        .iter()
        .map(|s| seen.insert(s.message_id.as_str()))
        .collect();
    let mut unique = unique.into_iter();
    file.segments.retain(|_| unique.next().unwrap_or(false));
    file.segments.sort_by_key(|s| s.number);
    file.segments.dedup_by_key(|s| s.number);
    file.duplicate_segments = listed - file.segments.len();
    file.groups.sort();
    file.groups.dedup();
    Ok(file)
}

struct ParsedNzb {
    files: Vec<ParsedNzbFile>,
    /// From `<meta type="password">`.
    passwords: Vec<String>,
}

/// Parses and validates an NZB document within the documented bounds.
pub fn parse_nzb(bytes: &[u8]) -> Result<Vec<ParsedNzbFile>, ContractError> {
    parse_within(bytes, MAX_NZB_SEGMENTS).map(|nzb| nzb.files)
}

fn is_password_meta(e: &BytesStart<'_>) -> bool {
    e.local_name().as_ref() == "meta"
        && attributes(e).is_ok_and(|attrs| {
            attr(&attrs, b"type").is_some_and(|t| t.trim().eq_ignore_ascii_case("password"))
        })
}

/// The document's own passwords, then the one in its file name.
fn named_passwords(
    nzb: &ParsedNzb,
    file_name: Option<&str>,
) -> impl Iterator<Item = (String, PasswordSource)> {
    let named = file_name
        .and_then(passwords::from_nzb_name)
        .filter(|value| !nzb.passwords.contains(value));
    nzb.passwords
        .clone()
        .into_iter()
        .map(|value| (value, PasswordSource::Nzb))
        .chain(named.map(|value| (value, PasswordSource::NzbName)))
}

fn parse_within(bytes: &[u8], max_segments: usize) -> Result<ParsedNzb, ContractError> {
    if bytes.len() > MAX_NZB_BYTES {
        return Err(malformed(format!("document exceeds {MAX_NZB_BYTES} bytes")));
    }
    let document = decode_document(bytes);
    let mut reader = Reader::from_str(&document);
    reader.config_mut().allow_dangling_amp = true;
    let mut files = Vec::new();
    let mut total_segments = 0usize;
    let mut root_open = false;
    let mut root_seen = false;
    let mut current: Option<ParsedNzbFile> = None;
    let mut capture: Option<Capture> = None;
    // An unusual <head> never makes the document invalid, so its text is captured apart.
    let mut password: Option<String> = None;
    let mut found_passwords = Vec::new();
    loop {
        let event = reader.read_event().map_err(malformed)?;
        let (start, empty) = match &event {
            Event::Start(e) => (Some(e), false),
            Event::Empty(e) => (Some(e), true),
            _ => (None, false),
        };
        if let Some(e) = start {
            password =
                (root_open && current.is_none() && !empty && is_password_meta(e)).then(String::new);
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
                    if total_segments > max_segments {
                        return Err(malformed(format!("more than {max_segments} segments")));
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
        if let Some(text) = password.as_mut() {
            match &event {
                Event::Text(t) => text.push_str(&unescape_xml(t.as_ref()).unwrap_or_default()),
                Event::GeneralRef(name) => {
                    text.push_str(&unescape_xml(&format!("&{};", &**name)).unwrap_or_default());
                }
                Event::CData(t) => text.push_str(t.as_ref()),
                Event::End(_) => {
                    let value = password.take().and_then(|text| passwords::clean(&text));
                    if let Some(value) = value.filter(|v| {
                        found_passwords.len() < MAX_PASSWORDS && !found_passwords.contains(v)
                    }) {
                        found_passwords.push(value);
                    }
                }
                _ => {}
            }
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
            // Declarations, comments, processing instructions and DOCTYPE are inert, but are
            // refused inside captured text.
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
    Ok(ParsedNzb {
        files,
        passwords: found_passwords,
    })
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
        duplicate_segment_count: file.duplicate_segments,
        existing_file_id: None,
        download_active: false,
    }
}

fn active_download_targets(conn: &Connection) -> Result<HashSet<i64>, ContractError> {
    let mut stmt = conn
        .prepare(
            "SELECT CAST(json_extract(payload_json,'$.file_id') AS INTEGER) FROM durable_jobs
             WHERE kind='file_download' AND state IN ('queued','running','paused')
               AND json_extract(payload_json,'$.file_id') IS NOT NULL",
        )
        .map_err(persistence)?;
    stmt.query_map([], |r| r.get(0))
        .map_err(persistence)?
        .collect::<rusqlite::Result<_>>()
        .map_err(persistence)
}

/// Previews an NZB: what it holds, and what the catalog already has of it.
pub fn parse_nzb_preview(
    catalog: &SqliteCatalog,
    bytes: &[u8],
    file_name: Option<&str>,
) -> Result<NzbPreview, ContractError> {
    let nzb = parse_within(bytes, MAX_NZB_SEGMENTS)?;
    let has_password = named_passwords(&nzb, file_name).next().is_some();
    let files = nzb.files;
    let active = active_download_targets(&catalog.lock()?.conn)?;
    let mut overlaps = 0;
    let mut previews = Vec::with_capacity(files.len());
    for file in &files {
        let mut preview = preview_file(file);
        // Locked per file, so a huge NZB does not hold up everything else.
        let handle = catalog.lock()?;
        catalog.messages.begin(&handle.conn)?;
        let (articles, owners) = segment_owners(&handle.conn, &catalog.messages, file)?;
        overlaps += articles;
        preview.existing_file_id = owners.first().copied().and_then(FileId::new);
        preview.download_active = preview
            .existing_file_id
            .is_some_and(|id| active.contains(&id.get()));
        previews.push(preview);
    }
    Ok(NzbPreview {
        file_count: previews.len(),
        total_segments: previews.iter().map(|f| f.segment_count).sum(),
        total_declared_bytes: files
            .iter()
            .map(known_declared_bytes)
            .fold(0, u64::saturating_add),
        unknown_size_files: previews
            .iter()
            .filter(|f| f.declared_bytes.is_none())
            .count(),
        existing_article_overlaps: overlaps,
        existing_files: previews
            .iter()
            .filter(|f| f.existing_file_id.is_some())
            .count(),
        has_password,
        files: previews,
    })
}

fn known_declared_bytes(file: &ParsedNzbFile) -> u64 {
    file.segments
        .iter()
        .filter_map(|s| s.bytes)
        .fold(0, u64::saturating_add)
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
    variant: i64,
) -> Result<(), ContractError> {
    conn.prepare_cached(
        "INSERT INTO file_segments(file_id,article_id,part_number,variant_id,range_start,range_end)
         VALUES(?1,?2,?3,?4,0,0)",
    )
    .and_then(|mut q| q.execute(params![file_id, article_id, part, variant]))
    .map(drop)
    .map_err(persistence)
}

/// How many of the segments are catalogued, and the files that hold them in segment order.
fn segment_owners(
    conn: &Connection,
    messages: &Messages,
    file: &ParsedNzbFile,
) -> Result<(usize, Vec<i64>), ContractError> {
    let ids: Vec<_> = file
        .segments
        .iter()
        .map(|s| catalog_message_id(&s.message_id))
        .collect();
    let ids: Vec<&str> = ids.iter().map(|m| &**m).collect();
    let known = messages.find(conn, &ids)?;
    let mut stmt = conn
        .prepare_cached("SELECT file_id FROM file_segments WHERE article_id=?1 ORDER BY rowid")
        .map_err(persistence)?;
    let mut articles = 0;
    let mut owners = Vec::new();
    for article in ids.iter().filter_map(|id| known.get(*id)) {
        articles += 1;
        for id in stmt
            .query_map([article], |r| r.get::<_, i64>(0))
            .map_err(persistence)?
        {
            let id = id.map_err(persistence)?;
            if !owners.contains(&id) {
                owners.push(id);
            }
        }
    }
    Ok((articles, owners))
}

fn add_groups(conn: &Connection, file_id: i64, groups: &[String]) -> Result<(), ContractError> {
    let mut insert = conn
        .prepare_cached("INSERT OR IGNORE INTO nzb_file_groups(file_id,group_name) VALUES(?1,?2)")
        .map_err(persistence)?;
    for group in groups {
        insert
            .execute(params![file_id, group])
            .map_err(persistence)?;
    }
    Ok(())
}

/// Imports NZB files as new logical files. A file whose segments already belong to a catalogued
/// logical file is skipped as a duplicate (use `reconcile_supplemental_nzb` to extend it).
/// An archive password in the NZB or in `file_name` is stored for its files, also for those
/// that a crawl had already found.
pub fn import_nzb_into_catalog(
    catalog: &SqliteCatalog,
    bytes: &[u8],
    file_name: Option<&str>,
) -> Result<NzbImportOutcome, ContractError> {
    let nzb = parse_within(bytes, MAX_NZB_SEGMENTS)?;
    let files = &nzb.files;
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
    let mut known_ids = Vec::new();
    for file in files {
        let owners = segment_owners(&tx, &catalog.messages, file)?.1;
        if !owners.is_empty() {
            skipped_duplicates += 1;
            known_ids.extend(owners);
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
            insert_segment(&tx, file_id, article_id, segment.number, 1)?;
            imported_segments += 1;
        }
        add_groups(&tx, file_id, &file.groups)?;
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
    known_ids.extend(file_ids.iter().map(|id| id.get()));
    let newsgroup = crate::catalog::list_nzb_newsgroup(&tx, &known_ids)?;
    let mut stored_passwords = 0;
    for (value, source) in named_passwords(&nzb, file_name) {
        stored_passwords += usize::from(passwords::store(&tx, &value, source, None, &known_ids)?);
    }
    let meta = publication_meta(&tx)?;
    tx.commit().map_err(persistence)?;
    Ok(NzbImportOutcome {
        imported_files: file_ids.len(),
        imported_segments,
        skipped_duplicates,
        stored_passwords,
        newsgroup,
        file_ids,
        meta,
    })
}

struct KnownFile {
    name: Option<String>,
    sender: Option<String>,
    subject: Option<String>,
    /// Message-IDs without angle brackets, by part.
    parts: BTreeMap<i64, Vec<String>>,
}

fn known_file(conn: &Connection, file_id: FileId) -> Result<KnownFile, ContractError> {
    let mut known = conn
        .query_row(
            "SELECT display_filename,normalized_sender FROM files WHERE file_id=?1",
            [file_id.get()],
            |r| {
                Ok(KnownFile {
                    name: r.get(0)?,
                    sender: r.get(1)?,
                    subject: None,
                    parts: BTreeMap::new(),
                })
            },
        )
        .optional()
        .map_err(persistence)?
        .ok_or_else(|| ContractError::InvalidQuery(format!("unknown file_id {file_id}")))?;
    let mut stmt = conn
        .prepare_cached(
            "SELECT s.part_number,a.message_id,a.raw_subject FROM file_segments s
             JOIN articles a ON a.article_id=s.article_id
             WHERE s.file_id=?1 AND a.message_id IS NOT NULL",
        )
        .map_err(persistence)?;
    let mut rows = stmt.query([file_id.get()]).map_err(persistence)?;
    while let Some(row) = rows.next().map_err(persistence)? {
        let id: String = row.get(1).map_err(persistence)?;
        known
            .parts
            .entry(row.get(0).map_err(persistence)?)
            .or_default()
            .push(id.trim_matches(['<', '>']).to_owned());
        if known.subject.is_none() {
            known.subject = row.get(2).map_err(persistence)?;
        }
    }
    Ok(known)
}

/// Compares the NZB with one catalogued file. Returns the proposal and, for each match, the
/// index of its NZB file.
fn propose(
    file_id: FileId,
    known: &KnownFile,
    files: &[ParsedNzbFile],
) -> (SupplementalProposal, Vec<usize>) {
    let ids: HashSet<&str> = known.parts.values().flatten().map(String::as_str).collect();
    let mut matches = Vec::new();
    let mut indexes = Vec::new();
    let mut covered: BTreeSet<i64> = known.parts.keys().copied().collect();
    let mut expected = expected_parts(
        known.subject.as_deref().unwrap_or_default(),
        covered.last().copied().unwrap_or(0),
    );
    for (index, file) in files.iter().enumerate() {
        let shared = file
            .segments
            .iter()
            .filter(|s| ids.contains(s.message_id.as_str()))
            .count();
        let same_name = || {
            known.name.is_some()
                && parse_binary_subject(&file.subject).filename == known.name
                && file.poster.as_deref().map(str::to_lowercase) == known.sender
        };
        let evidence = if shared > 0 {
            SupplementalEvidence::SharedArticles
        } else if same_name() {
            SupplementalEvidence::NameAndPoster
        } else {
            continue;
        };
        let mut found = SupplementalMatch {
            subject: file.subject.clone(),
            evidence,
            shared_articles: shared,
            new_parts: Vec::new(),
            alternative_parts: Vec::new(),
            new_declared_bytes: 0,
        };
        for segment in &file.segments {
            if ids.contains(segment.message_id.as_str()) {
                continue;
            }
            if covered.insert(segment.number) {
                found.new_parts.push(segment.number);
                found.new_declared_bytes = found
                    .new_declared_bytes
                    .saturating_add(segment.bytes.unwrap_or(0));
            } else {
                found.alternative_parts.push(segment.number);
            }
        }
        expected = expected.max(expected_parts(
            &file.subject,
            file.segments.last().map_or(0, |s| s.number),
        ));
        matches.push(found);
        indexes.push(index);
    }
    let count = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
    let proposal = SupplementalProposal {
        file_id,
        expected_parts: expected,
        missing_parts_before: expected.saturating_sub(count(known.parts.len())),
        missing_parts_after: expected.saturating_sub(count(covered.len())),
        unmatched_files: files.len() - matches.len(),
        needs_confirmation: matches
            .iter()
            .any(|m| m.evidence == SupplementalEvidence::NameAndPoster),
        matches,
    };
    (proposal, indexes)
}

/// Shows what a supplemental NZB would add to one catalogued file, without changing anything.
pub fn propose_supplemental_nzb(
    catalog: &SqliteCatalog,
    file_id: FileId,
    bytes: &[u8],
) -> Result<SupplementalProposal, ContractError> {
    let files = parse_nzb(bytes)?;
    let known = known_file(&catalog.lock()?.conn, file_id)?;
    Ok(propose(file_id, &known, &files).0)
}

/// Adds the missing parts of one catalogued file from a supplemental NZB. A different article
/// for a part that is already known becomes an alternative and never replaces it. A match by
/// name alone is refused unless `accept_name_match` is set.
pub fn reconcile_supplemental_nzb(
    catalog: &SqliteCatalog,
    file_id: FileId,
    bytes: &[u8],
    accept_name_match: bool,
) -> Result<SupplementalNzbOutcome, ContractError> {
    let files = parse_nzb(bytes)?;
    let mut handle = catalog.lock()?;
    let tx = handle
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(persistence)?;
    catalog.messages.begin(&tx)?;
    let known = known_file(&tx, file_id)?;
    let (proposal, indexes) = propose(file_id, &known, &files);
    if proposal.matches.is_empty() {
        return Err(ContractError::InvalidQuery(
            "no file in this NZB belongs to the download".into(),
        ));
    }
    if proposal.needs_confirmation && !accept_name_match {
        return Err(ContractError::InvalidQuery(
            "a file in this NZB matches by name only and needs confirmation".into(),
        ));
    }
    let id = file_id.get();
    let mut linked: HashSet<&str> = known.parts.values().flatten().map(String::as_str).collect();
    let mut added_segments = 0;
    let mut added_alternatives = 0;
    for file in indexes.into_iter().map(|i| &files[i]) {
        for segment in &file.segments {
            if !linked.insert(&segment.message_id) {
                continue;
            }
            let article_id = upsert_article(&tx, &catalog.messages, file, segment)?;
            let variant: i64 = tx
                .prepare_cached(
                    "SELECT COALESCE(MAX(variant_id),0)+1 FROM file_segments
                     WHERE file_id=?1 AND part_number=?2",
                )
                .and_then(|mut q| q.query_row([id, segment.number], |r| r.get(0)))
                .map_err(persistence)?;
            insert_segment(&tx, id, article_id, segment.number, variant)?;
            if variant == 1 {
                added_segments += 1;
            } else {
                added_alternatives += 1;
            }
        }
        add_groups(&tx, id, &file.groups)?;
    }
    if proposal.missing_parts_after == 0 {
        tx.execute(
            "UPDATE files SET completeness='unknown'
             WHERE file_id=?1 AND completeness='known_incomplete'",
            [id],
        )
        .map_err(persistence)?;
    }
    if added_segments + added_alternatives > 0 {
        crate::policies::bump_catalog_revision(&tx)?;
    }
    let meta = publication_meta(&tx)?;
    tx.commit().map_err(persistence)?;
    Ok(SupplementalNzbOutcome {
        added_segments,
        added_alternatives,
        proposal,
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

struct ExportedSegment {
    part: i64,
    message_id: Option<String>,
    declared_bytes: Option<i64>,
    subject: String,
    sender: Option<String>,
    date: Option<i64>,
}

/// What the catalog knows about one file of an export.
struct ExportedFile {
    name: Option<String>,
    subject: Option<String>,
    sender: Option<String>,
    date: Option<i64>,
    availability: String,
    /// By part number, the preferred article of a part first.
    segments: Vec<ExportedSegment>,
    groups: Vec<String>,
}

impl ExportedFile {
    fn read(conn: &Connection, id: i64) -> rusqlite::Result<Option<Self>> {
        let Some(mut file) = conn
            .prepare_cached(
                "SELECT display_filename,normalized_subject,normalized_sender,post_date_utc,availability
                 FROM files WHERE file_id=?1",
            )?
            .query_row([id], |r| {
                Ok(Self {
                    name: r.get(0)?,
                    subject: r.get(1)?,
                    sender: r.get(2)?,
                    date: r.get(3)?,
                    availability: r.get(4)?,
                    segments: Vec::new(),
                    groups: Vec::new(),
                })
            })
            .optional()?
        else {
            return Ok(None);
        };
        file.segments = conn
            .prepare_cached(
                "SELECT s.part_number,a.message_id,a.declared_bytes,a.raw_subject,a.raw_sender,a.post_date_utc
                 FROM file_segments s JOIN articles a ON a.article_id=s.article_id
                 WHERE s.file_id=?1
                 ORDER BY s.part_number,s.variant_id,s.segment_id",
            )?
            .query_map([id], |r| {
                Ok(ExportedSegment {
                    part: r.get(0)?,
                    message_id: r.get(1)?,
                    declared_bytes: r.get(2)?,
                    subject: r.get(3)?,
                    sender: r.get(4)?,
                    date: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        // `file_groups` already holds the newsgroups of all articles. Looking up where each
        // article is instead takes as long as reading the articles does.
        file.groups = conn
            .prepare_cached(
                "SELECT ng.group_name FROM file_groups g JOIN newsgroups ng ON ng.group_id=g.group_id
                 WHERE g.file_id=?1
                 UNION SELECT group_name FROM nzb_file_groups WHERE file_id=?1
                 ORDER BY 1",
            )?
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Some(file))
    }

    fn add_to(&self, id: FileId, report: &mut NzbExportReport) {
        let Some(highest) = self.segments.last().map(|s| s.part) else {
            report.empty_files.push(id);
            return;
        };
        let parts = self.segments.chunk_by(|a, b| a.part == b.part).count();
        report.total_segments += parts;
        let subject = self.segments.iter().map(|s| s.subject.as_str()).min();
        let parts = i64::try_from(parts).unwrap_or(i64::MAX);
        let missing = expected_parts(subject.unwrap_or_default(), highest).saturating_sub(parts);
        if missing > 0 {
            report.missing_parts += missing.unsigned_abs();
            report.incomplete_files.push(id);
        }
        report.unnamed_files += usize::from(self.name.is_none());
        report.without_groups += usize::from(self.groups.is_empty());
        match self.availability.as_str() {
            "unavailable" => report.unavailable_files += 1,
            "available" => {}
            _ => report.unconfirmed_availability += 1,
        }
    }

    /// Adds the file to the document, unless none of its articles has a Message-ID.
    fn write(&self, xml: &mut String) {
        let mut segments = self
            .segments
            .iter()
            .filter_map(|s| s.message_id.as_deref().map(|id| (id, s)))
            .peekable();
        let Some(&(_, first)) = segments.peek() else {
            return;
        };
        let subject = Some(first.subject.as_str())
            .filter(|s| !s.is_empty())
            .or(self.subject.as_deref())
            .unwrap_or_default();
        xml.push_str("  <file");
        if let Some(poster) = first.sender.as_deref().or(self.sender.as_deref()) {
            push_attr(xml, "poster", poster);
        }
        if let Some(date) = self.date.or(first.date) {
            push_attr(xml, "date", &date.to_string());
        }
        push_attr(xml, "subject", subject);
        xml.push_str(">\n    <groups>\n");
        for group in &self.groups {
            xml.push_str("      <group>");
            xml.push_str(&quick_xml::escape::escape(group.as_str()));
            xml.push_str("</group>\n");
        }
        xml.push_str("    </groups>\n    <segments>\n");
        let mut last_part = None;
        for (message_id, segment) in segments {
            if last_part == Some(segment.part) {
                continue;
            }
            last_part = Some(segment.part);
            let bare = message_id
                .strip_prefix('<')
                .and_then(|s| s.strip_suffix('>'))
                .unwrap_or(message_id);
            xml.push_str("      <segment");
            if let Some(bytes) = segment.declared_bytes {
                push_attr(xml, "bytes", &bytes.to_string());
            }
            push_attr(xml, "number", &segment.part.to_string());
            xml.push('>');
            xml.push_str(&quick_xml::escape::escape(bare));
            xml.push_str("</segment>\n");
        }
        xml.push_str("    </segments>\n  </file>\n");
    }
}

/// Checks a selection and makes a canonical, deterministic NZB 1.1 of it (files ascending by ID,
/// segments by part number). Groups come from crawled source observations and from imported NZBs.
/// When parts are missing and `allow_incomplete` is not set, there is only a report.
pub fn export_nzb(
    catalog: &SqliteCatalog,
    file_ids: &[FileId],
    allow_incomplete: bool,
) -> Result<(NzbExportReport, Option<String>), ContractError> {
    let ids: BTreeSet<FileId> = file_ids.iter().copied().collect();
    if ids.len() > MAX_NZB_FILES {
        return Err(ContractError::InvalidQuery(format!(
            "export exceeds {MAX_NZB_FILES} files"
        )));
    }
    let mut report = NzbExportReport {
        file_count: ids.len(),
        ..NzbExportReport::default()
    };
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE nzb PUBLIC \"-//newzBin//DTD NZB 1.1//EN\" \"http://www.newzbin.com/DTD/nzb/nzb-1.1.dtd\">\n\
         <nzb xmlns=\"http://www.newzbin.com/DTD/2003/nzb\">\n",
    );
    let head = xml.len();
    let mut exported = Vec::with_capacity(ids.len());
    for id in ids {
        // A reader for each file, so that a long export doesn't keep one from everyone else.
        let file = catalog
            .with_reader(|conn| ExportedFile::read(conn, id.get()).map_err(persistence))?
            .ok_or_else(|| ContractError::InvalidQuery(format!("unknown file_id {id}")))?;
        file.add_to(id, &mut report);
        // The rest of the report is still needed, but not the document.
        if allow_incomplete || !report.is_incomplete() {
            file.write(&mut xml);
        }
        if !file.segments.is_empty() {
            exported.push(id.get());
        }
    }
    let password = catalog.with_reader(|conn| passwords::shared(conn, &exported))?;
    report.includes_password = password.is_some();
    if report.is_incomplete() && !allow_incomplete {
        return Ok((report, None));
    }
    xml.push_str("</nzb>\n");
    if let Some(password) = password {
        let value = quick_xml::escape::escape(&password);
        xml.insert_str(
            head,
            &format!("  <head>\n    <meta type=\"password\">{value}</meta>\n  </head>\n"),
        );
    }
    Ok((report, Some(xml)))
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
    fn millions_of_ampersands_are_read_at_once() {
        let text = "&".repeat(2_000_000) + ";";
        let began = std::time::Instant::now();
        assert_eq!(unescape_xml(&text).unwrap(), text);
        assert!(began.elapsed() < std::time::Duration::from_secs(20));
    }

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
            import_nzb_into_catalog(&db, first.as_bytes(), None)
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
            import_nzb_into_catalog(&db, first.as_bytes(), None)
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
        let preview = parse_nzb_preview(&catalog, doc.as_bytes(), None).unwrap();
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
    fn imported_files_browse_under_the_groups_their_nzb_names() {
        use crate::query::{QueryInputs, compile_browse, predicate_match_count};
        use bindiggity_contracts::{
            AttributeKey, FieldPredicate, MemberExpr, Projection, QueryAst, QueryScope,
        };
        let (db, dir) = catalog("nzb_browse");
        let doc = nzb(&[("\"d.jpg\" yEnc (1/1)", &[(1, "d1@test.invalid")])]);
        import_nzb_into_catalog(&db, doc.as_bytes(), None).unwrap();
        let shown = |scope: QueryScope| {
            let ast = QueryAst {
                semantic_version: 1,
                content_type: ContentType::Photos,
                projection: Projection::Files,
                scope,
                set_gate: None,
                member_selector: None,
                hierarchy_keys: vec![],
                sort_keys: vec![],
                include_singletons_in_sets: true,
                hide_known_incomplete: false,
                evaluated_at_utc_secs: 0,
                timezone_offset_secs: 0,
                page_size: 50,
            };
            let inputs = QueryInputs {
                inline_predicate_rules: Some(vec![]),
                ..Default::default()
            };
            let request = compile_browse(&ast, &inputs).unwrap();
            db.execute_file_query_page(&request, 0).unwrap().items.len()
        };
        assert_eq!(shown(QueryScope::FollowedGroups), 0);
        // The newsgroup was not in the catalog, so the import listed it without following it.
        let listed = db.list_newsgroups().unwrap();
        assert_eq!(listed.len(), 1);
        assert!(!listed[0].followed);
        assert_eq!(shown(QueryScope::Group(listed[0].group_id)), 1);
        let (_, group, _) = db
            .ensure_provider_group_epoch("primary", "news.example", 563, "alt.binaries.test")
            .unwrap();
        db.set_group_followed(group, true).unwrap();
        assert_eq!(shown(QueryScope::FollowedGroups), 1);
        assert_eq!(shown(QueryScope::Group(group)), 1);
        assert_eq!(shown(QueryScope::VirtualGroups(vec![group])), 1);
        let rule = MemberExpr::Leaf(FieldPredicate::Eq {
            field: AttributeKey::GroupName,
            value: "alt.binaries.test".into(),
        });
        let matches = || predicate_match_count(&db.lock().unwrap().conn, &rule).unwrap();
        assert_eq!(matches(), 1);
        db.set_group_followed(group, false).unwrap();
        assert_eq!(shown(QueryScope::FollowedGroups), 0);

        // Once a crawl has seen the article, its real locations decide the groups.
        let (_, other, epoch) = db
            .ensure_provider_group_epoch("primary", "news.example", 563, "alt.other")
            .unwrap();
        db.lock()
            .unwrap()
            .conn
            .execute(
                "INSERT INTO article_locations(epoch_id,article_number,article_id,observed_at_utc)
                 SELECT ?1,1,article_id,0 FROM articles",
                [epoch.get()],
            )
            .unwrap();
        assert_eq!(shown(QueryScope::Group(group)), 0);
        assert_eq!(shown(QueryScope::Group(other)), 1);
        assert_eq!(matches(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_import_lists_a_newsgroup_only_for_files_that_no_list_would_show() {
        let (db, dir) = catalog("nzb_groups");
        let import = |name: &str, id: &str, groups: &[&str]| {
            let named: String = groups
                .iter()
                .map(|g| format!("<group>{g}</group>"))
                .collect();
            let doc = nzb(&[(&format!("\"{name}\" yEnc (1/1)"), &[(1, id)])])
                .replace("<group>alt.binaries.test</group>", &named);
            import_nzb_into_catalog(&db, doc.as_bytes(), None)
                .unwrap()
                .newsgroup
                .map(|g| (g.group_name, g.followed))
        };
        let names = || {
            let rows = db.list_newsgroups().unwrap();
            rows.into_iter().map(|g| g.group_name).collect::<Vec<_>>()
        };
        db.ensure_provider_group_epoch("primary", "news.example", 563, "alt.known")
            .unwrap();
        db.set_group_followed(db.list_newsgroups().unwrap()[0].group_id, true)
            .unwrap();
        let known = Some(("alt.known".to_owned(), true));
        assert_eq!(import("a.jpg", "a@x", &["alt.a", "alt.known"]), known);
        assert_eq!(names(), ["alt.known"]);
        // Only a usable name is listed, and one is enough.
        let new = Some(("alt.b".to_owned(), false));
        assert_eq!(import("b.jpg", "b@x", &["alt b", "alt.b", "alt.c"]), new);
        assert_eq!(import("c.jpg", "c@x", &["not a group"]), None);
        assert_eq!(names(), ["alt.known", "alt.b"]);

        // Imported by an earlier version, which left it out of every list.
        db.lock()
            .unwrap()
            .conn
            .execute_batch(
                "DELETE FROM file_groups WHERE group_id=(SELECT group_id FROM newsgroups WHERE group_name='alt.b');
                 DELETE FROM newsgroups WHERE group_name='alt.b';",
            )
            .unwrap();
        let revision = crate::catalog::CatalogReadRepository::current_publication_meta(&db)
            .unwrap()
            .catalog_revision;
        assert_eq!(import("b.jpg", "b@x", &["alt.b"]), new);
        assert!(
            crate::catalog::CatalogReadRepository::current_publication_meta(&db)
                .unwrap()
                .catalog_revision
                > revision
        );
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
        let outcome = import_nzb_into_catalog(&catalog, doc.as_bytes(), None).unwrap();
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

        let export = || {
            export_nzb(&catalog, &outcome.file_ids, true)
                .unwrap()
                .1
                .unwrap()
        };
        let exported = export();
        assert_eq!(exported, export());
        assert!(!exported.contains('\\') && !exported.contains("<c1@"));
        let original = parse_nzb(doc.as_bytes()).unwrap();
        let round = parse_nzb(exported.as_bytes()).unwrap();
        assert_eq!(round.len(), original.len());
        for (a, b) in original.iter().zip(&round) {
            assert_eq!(a.subject, b.subject);
            assert_eq!(a.poster, b.poster);
            assert_eq!(a.post_date_utc, b.post_date_utc);
            assert_eq!(a.segments, b.segments);
            assert_eq!(a.groups, b.groups);
        }
        let preview = parse_nzb_preview(&catalog, exported.as_bytes(), None).unwrap();
        assert_eq!(preview.existing_article_overlaps, 3);
        assert_eq!(preview.existing_files, 2);
        assert_eq!(preview.files[0].existing_file_id, Some(FileId(1)));

        let again = import_nzb_into_catalog(&catalog, exported.as_bytes(), None).unwrap();
        assert_eq!(again.imported_files, 0);
        assert_eq!(again.skipped_duplicates, 2);
        assert_eq!(again.meta.catalog_revision, outcome.meta.catalog_revision);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn passwords_come_with_an_import_and_go_out_with_an_export() {
        let (catalog, dir) = catalog("nzb_passwords");
        let doc = nzb(&[
            ("\"a.rar\" yEnc (1/1)", &[(1, "a1@test.invalid")]),
            ("\"b.rar\" yEnc (1/1)", &[(1, "b1@test.invalid")]),
        ])
        .replace(
            "<head>",
            "<head><!-- c --><meta type=\"Password\"> s&amp;<![CDATA[<3>]]> </meta>\
             <meta type=\"password\"/><meta type=\"password\">&nope;</meta>\
             <meta type=\"password\"><b>x</b></meta>",
        );
        let ask = |name| {
            parse_nzb_preview(&catalog, doc.as_bytes(), name)
                .unwrap()
                .has_password
        };
        assert!(ask(None));
        let plain = nzb(&[("\"a.rar\" yEnc (1/1)", &[(1, "a1@test.invalid")])]);
        let preview = |name| parse_nzb_preview(&catalog, plain.as_bytes(), name).unwrap();
        assert!(!preview(Some("a.nzb")).has_password);
        assert!(preview(Some("a{{pw}}.nzb")).has_password);

        // A crawl or an earlier import found the first file already. It gets the password too.
        let first = import_nzb_into_catalog(&catalog, plain.as_bytes(), None).unwrap();
        assert_eq!(first.stored_passwords, 0);
        let outcome = import_nzb_into_catalog(&catalog, doc.as_bytes(), None).unwrap();
        assert_eq!((outcome.imported_files, outcome.stored_passwords), (1, 1));
        let ids = [first.file_ids[0], outcome.file_ids[0]];
        for id in ids {
            let known = passwords::list(&catalog, id).unwrap().passwords;
            assert_eq!(known.len(), 1);
            assert_eq!(known[0].value, "s&<3>");
            assert_eq!(known[0].source, PasswordSource::Nzb);
        }
        let again = import_nzb_into_catalog(&catalog, doc.as_bytes(), None).unwrap();
        assert_eq!(again.stored_passwords, 0);

        let (report, exported) = export_nzb(&catalog, &ids, true).unwrap();
        assert!(report.includes_password);
        let exported = exported.unwrap();
        assert!(exported.contains("<meta type=\"password\">s&amp;&lt;3&gt;</meta>"));
        let round = parse_within(exported.as_bytes(), MAX_NZB_SEGMENTS).unwrap();
        assert_eq!(
            (round.files.len(), round.passwords),
            (2, vec!["s&<3>".to_owned()])
        );

        // A second password makes it unclear which one belongs in the NZB.
        import_nzb_into_catalog(&catalog, plain.as_bytes(), Some("a{{other}}.nzb")).unwrap();
        let (report, exported) = export_nzb(&catalog, &ids, true).unwrap();
        assert!(!report.includes_password);
        assert!(!exported.unwrap().contains("password"));
        let (report, _) = export_nzb(&catalog, &[], true).unwrap();
        assert!(!report.includes_password);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn supplemental_nzb_adds_missing_part() {
        let (catalog, dir) = catalog("nzb_supplemental");
        let partial = nzb(&[(
            "\"e.rar\" yEnc (1/3)",
            &[(1, "e1@test.invalid"), (3, "e3@test.invalid")],
        )]);
        let imported = import_nzb_into_catalog(&catalog, partial.as_bytes(), None).unwrap();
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
        let file = imported.file_ids[0];
        let proposal = propose_supplemental_nzb(&catalog, file, full.as_bytes()).unwrap();
        assert_eq!(
            (proposal.missing_parts_before, proposal.missing_parts_after),
            (1, 0)
        );
        assert_eq!(proposal.matches[0].new_parts, [2]);
        assert_eq!(count(&catalog, "SELECT count(*) FROM file_segments"), 2);
        let outcome = reconcile_supplemental_nzb(&catalog, file, full.as_bytes(), false).unwrap();
        assert_eq!(outcome.proposal, proposal);
        assert_eq!(outcome.added_segments, 1);
        assert!(outcome.meta.catalog_revision > imported.meta.catalog_revision);
        assert_eq!(count(&catalog, "SELECT count(*) FROM file_segments"), 3);
        assert_eq!(
            count(
                &catalog,
                "SELECT count(*) FROM files WHERE completeness='known_incomplete'"
            ),
            0
        );

        // A repost shares no article, so it needs confirmation and only adds alternatives.
        let repost = nzb(&[
            (
                "\"e.rar\" yEnc (1/3)",
                &[(1, "r1@test.invalid"), (2, "r2@test.invalid")],
            ),
            ("\"other.rar\" yEnc (1/1)", &[(1, "o1@test.invalid")]),
        ]);
        assert!(matches!(
            reconcile_supplemental_nzb(&catalog, file, repost.as_bytes(), false),
            Err(ContractError::InvalidQuery(_))
        ));
        let outcome = reconcile_supplemental_nzb(&catalog, file, repost.as_bytes(), true).unwrap();
        assert_eq!((outcome.added_segments, outcome.added_alternatives), (0, 2));
        assert_eq!(outcome.proposal.unmatched_files, 1);
        let segments = catalog.get_file_segments(file).unwrap();
        assert_eq!(segments[0].message_id, "<e1@test.invalid>");
        assert_eq!(segments[3].variant_id, 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn export_report_finds_what_is_missing() {
        let (catalog, dir) = catalog("nzb_export_report");
        let doc = nzb(&[
            (
                "\"f.rar\" yEnc (1/4)",
                &[(1, "f1@test.invalid"), (3, "f3@test.invalid")],
            ),
            ("\"g.rar\" yEnc (1/1)", &[(1, "g1@test.invalid")]),
        ]);
        let ids = import_nzb_into_catalog(&catalog, doc.as_bytes(), None)
            .unwrap()
            .file_ids;
        let (report, document) = export_nzb(&catalog, &ids, false).unwrap();
        assert!(report.is_incomplete());
        assert_eq!(document, None);
        assert_eq!(report.incomplete_files, [ids[0]]);
        assert_eq!((report.missing_parts, report.total_segments), (2, 3));
        assert_eq!(
            (report.without_groups, report.unconfirmed_availability),
            (0, 2)
        );
        let (allowed, document) = export_nzb(&catalog, &ids, true).unwrap();
        assert_eq!(allowed, report);
        assert_eq!(parse_nzb(document.unwrap().as_bytes()).unwrap().len(), 2);
        let (report, document) = export_nzb(&catalog, &ids[1..], false).unwrap();
        assert!(!report.is_incomplete());
        assert!(document.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_export_does_not_wait_for_a_crawl_that_writes() {
        let (catalog, dir) = catalog("nzb_export_during_a_write");
        let doc = nzb(&[("\"h.rar\" yEnc (1/1)", &[(1, "h1@test.invalid")])]);
        let ids = import_nzb_into_catalog(&catalog, doc.as_bytes(), None)
            .unwrap()
            .file_ids;
        std::thread::scope(|scope| {
            let writer = catalog.lock().unwrap();
            let (done, finished) = std::sync::mpsc::channel();
            let (catalog, ids) = (&catalog, &ids);
            scope.spawn(move || {
                let _ = done.send(export_nzb(catalog, ids, false).unwrap());
            });
            let export = finished.recv_timeout(std::time::Duration::from_secs(20));
            drop(writer);
            assert!(export.expect("waited for the writer").1.is_some());
        });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reads_documents_real_indexers_wrote() {
        // Latin-1 bytes, a bare ampersand, an escaped one, a repeated part and a repeated id.
        let mut doc = b"<?xml version=\"1.0\" encoding=\"iso-8859-1\"?><nzb><file poster=\"Ren\xe9 & co\" subject=\"a &amp; b\"><groups><group>alt.b</group></groups><segments>".to_vec();
        doc.extend_from_slice(b"<segment number=\"1\">a&amp;b$1@x</segment><segment number=\"2\">c&d@x</segment><segment number=\"2\">e@x</segment><segment number=\"3\">c&d@x</segment></segments></file></nzb>");
        let files = parse_nzb(&doc).unwrap();
        assert_eq!(files[0].poster.as_deref(), Some("Ren\u{e9} & co"));
        assert_eq!(files[0].subject, "a & b");
        let ids: Vec<_> = files[0].segments.iter().map(|s| &s.message_id).collect();
        assert_eq!(ids, ["a&b$1@x", "c&d@x"]);
        assert_eq!(files[0].duplicate_segments, 2);
    }

    #[test]
    fn a_document_is_read_in_the_encoding_it_declares() {
        let subject = "Привет";
        let xml = |label: &str| {
            format!(
                "<?xml version='1.0' encoding='{label}'?><nzb><file subject=\"{subject}\"><segments><segment number=\"1\">a@b</segment></segments></file></nzb>"
            )
        };
        let read = |bytes: &[u8]| parse_nzb(bytes).unwrap().remove(0).subject;
        let cyrillic = |label| encoding_rs::WINDOWS_1251.encode(&xml(label)).0.into_owned();
        assert_eq!(read(&cyrillic("windows-1251")), subject);
        // Declared wrongly or not at all: UTF-8 is recognised, and the rest is Windows-1252.
        assert_eq!(read(xml("iso-8859-1").as_bytes()), subject);
        assert_eq!(read(&cyrillic("no-such-thing")), "Ïðèâåò");
        let mut wide = vec![0xff, 0xfe];
        wide.extend(xml("utf-16").encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(read(&wide), subject);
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
        for n in 1..=6 {
            many.push_str(&format!("<segment number=\"1\">{n}@x</segment>"));
        }
        many.push_str("</segments></file></nzb>");
        assert!(matches!(
            parse_within(many.as_bytes(), 5),
            Err(ContractError::InvalidQuery(_))
        ));
    }
}
