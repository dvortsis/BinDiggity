//! Bounded, metadata-only archive member listing (ZIP, TAR, RAR4, RAR5, 7z).
//!
//! The parser reads headers from an in-memory prefix of the archive. It never executes
//! external binaries, never decompresses payloads, and never writes members to disk.
//! Truncated input yields the entries parsed so far when at least one header is intact.

use crate::catalog::SqliteCatalog;
use crate::policies::{bump_catalog_revision, persistence};
use bindiggity_contracts::{ContractError, FileId};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

pub const MAX_ARCHIVE_ENTRIES: usize = 10_000;
const MAX_DANGEROUS_REPORTED: usize = 50;
const MAX_MEMBER_PATH_BYTES: usize = 4096;
const MAX_RAR5_HEADER_BYTES: u64 = 2 * 1024 * 1024;
const SEVEN_Z_SIGNATURE: &[u8] = b"7z\xBC\xAF\x27\x1C";
const RAR4_SIGNATURE: &[u8] = b"Rar!\x1A\x07\x00";
const RAR5_SIGNATURE: &[u8] = b"Rar!\x1A\x07\x01\x00";
const SEVEN_Z_CONTAINER_ENTRY: &str = "(7z container)";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveEntryRow {
    pub entry_id: i64,
    pub file_id: FileId,
    pub format: String,
    pub member_path: String,
    pub uncompressed_bytes: Option<u64>,
    pub compressed_bytes: Option<u64>,
    pub encrypted: bool,
    pub observed_at_utc: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InspectedArchiveEntry {
    pub member_path: String,
    pub uncompressed_bytes: Option<u64>,
    pub compressed_bytes: Option<u64>,
    pub encrypted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveInspection {
    pub format: String,
    /// True when any member is encrypted or the archive encrypts its own headers.
    pub encrypted: bool,
    pub entries: Vec<InspectedArchiveEntry>,
}

/// Flag unsafe paths even with no configured extensions. Return original paths
/// so identical basenames in different folders remain distinct.
pub fn dangerous_entries(
    entries: &[ArchiveEntryRow],
    dangerous_extensions: &[String],
) -> Vec<String> {
    use std::collections::HashSet;
    let extensions: HashSet<_> = dangerous_extensions
        .iter()
        .map(|ext| ext.trim().trim_start_matches('.').to_ascii_lowercase())
        .collect();
    let has_dangerous_extension = |path: &str| {
        let basename = path
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default();
        if let Some((stem, ext)) = basename.rsplit_once('.')
            && !stem.is_empty()
            && !ext.is_empty()
            && extensions.contains(&ext.to_ascii_lowercase())
        {
            return true;
        }
        // Only non-empty segments between the first and last can disguise an extension.
        let mut segments = basename.split('.').filter(|part| !part.is_empty());
        segments.next();
        segments.next_back();
        segments.any(|part| extensions.contains(&part.to_ascii_lowercase()))
    };
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for entry in entries {
        let path = entry.member_path.as_str();
        let bytes = path.as_bytes();
        let unsafe_path = path.contains('\0')
            || path.starts_with(['/', '\\'])
            || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
            || path.split(['/', '\\']).any(|part| part == "..");
        if (unsafe_path || (!extensions.is_empty() && has_dangerous_extension(path)))
            && seen.insert(path)
        {
            result.push(path.to_owned());
            if result.len() == MAX_DANGEROUS_REPORTED {
                break;
            }
        }
    }
    result
}

fn unsupported() -> ContractError {
    ContractError::InvalidQuery("unsupported or truncated archive header".into())
}

fn le_u16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        b.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn le_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn le_u64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        b.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn slice(b: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    b.get(at..at.checked_add(len)?)
}

/// Lossy UTF-8 member path without NULs, capped on a character boundary.
fn member_name(raw: &[u8]) -> String {
    let mut name = String::from_utf8_lossy(raw).replace('\0', "");
    if name.len() > MAX_MEMBER_PATH_BYTES {
        let mut end = MAX_MEMBER_PATH_BYTES;
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        name.truncate(end);
    }
    name
}

/// 32-bit ZIP sizes; `0xFFFFFFFF` defers to ZIP64 extra fields, reported as unknown.
fn zip_size(v: u32) -> Option<u64> {
    (v != u32::MAX).then_some(u64::from(v))
}

fn entry(
    name: &[u8],
    uncompressed: Option<u64>,
    compressed: Option<u64>,
    encrypted: bool,
) -> InspectedArchiveEntry {
    InspectedArchiveEntry {
        member_path: member_name(name),
        uncompressed_bytes: uncompressed,
        compressed_bytes: compressed,
        encrypted,
    }
}

fn zip_central_directory(b: &[u8]) -> Option<Vec<InspectedArchiveEntry>> {
    let last = b.len().checked_sub(22)?;
    let first = last.saturating_sub(usize::from(u16::MAX));
    let eocd = (first..=last)
        .rev()
        .find(|&i| b.get(i..i + 4) == Some(&b"PK\x05\x06"[..]))?;
    let total = usize::from(le_u16(b, eocd + 10)?);
    let mut pos = usize::try_from(le_u32(b, eocd + 16)?).ok()?;
    let mut entries = Vec::new();
    for _ in 0..total.min(MAX_ARCHIVE_ENTRIES) {
        if slice(b, pos, 4)? != b"PK\x01\x02" {
            return None;
        }
        let flags = le_u16(b, pos + 8)?;
        let compressed = le_u32(b, pos + 20)?;
        let uncompressed = le_u32(b, pos + 24)?;
        let name_len = usize::from(le_u16(b, pos + 28)?);
        let extra_len = usize::from(le_u16(b, pos + 30)?);
        let comment_len = usize::from(le_u16(b, pos + 32)?);
        let name = slice(b, pos + 46, name_len)?;
        entries.push(entry(
            name,
            zip_size(uncompressed),
            zip_size(compressed),
            flags & 1 != 0,
        ));
        pos = pos.checked_add(46 + name_len + extra_len + comment_len)?;
    }
    Some(entries)
}

/// Fallback for a truncated prefix without the end-of-central-directory record.
fn zip_local_headers(b: &[u8]) -> Option<Vec<InspectedArchiveEntry>> {
    let mut pos = 0usize;
    let mut entries = Vec::new();
    while entries.len() < MAX_ARCHIVE_ENTRIES && slice(b, pos, 4) == Some(&b"PK\x03\x04"[..]) {
        let (Some(flags), Some(compressed), Some(uncompressed), Some(name_len), Some(extra_len)) = (
            le_u16(b, pos + 6),
            le_u32(b, pos + 18),
            le_u32(b, pos + 22),
            le_u16(b, pos + 26),
            le_u16(b, pos + 28),
        ) else {
            break;
        };
        let name_len = usize::from(name_len);
        let Some(name) = slice(b, pos + 30, name_len) else {
            break;
        };
        let deferred = flags & 8 != 0;
        entries.push(entry(
            name,
            (!deferred).then(|| zip_size(uncompressed)).flatten(),
            (!deferred).then(|| zip_size(compressed)).flatten(),
            flags & 1 != 0,
        ));
        // Sizes in a trailing data descriptor (or ZIP64) leave the next header unknown.
        if deferred || compressed == u32::MAX {
            break;
        }
        let Some(next) = usize::try_from(compressed)
            .ok()
            .and_then(|c| pos.checked_add(30 + name_len + usize::from(extra_len) + c))
        else {
            break;
        };
        pos = next;
    }
    (!entries.is_empty()).then_some(entries)
}

fn tar_number(field: &[u8]) -> Option<u64> {
    if field.first().is_some_and(|b| b & 0x80 != 0) {
        // GNU base-256 encoding.
        let mut value = u64::from(field.first()? & 0x7F);
        for &byte in field.get(1..)? {
            value = value.checked_mul(256)?.checked_add(u64::from(byte))?;
        }
        return Some(value);
    }
    let text = std::str::from_utf8(field).ok()?;
    let text = text.trim_matches(|c: char| c == '\0' || c == ' ');
    if text.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(text, 8).ok()
}

fn tar_checksum_ok(header: &[u8]) -> bool {
    let Some(stored) = header.get(148..156).and_then(tar_number) else {
        return false;
    };
    let computed: u64 = header
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            if (148..156).contains(&i) {
                32
            } else {
                u64::from(b)
            }
        })
        .sum();
    stored == computed
}

fn c_string(field: &[u8]) -> &[u8] {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    field.get(..end).unwrap_or_default()
}

fn inspect_tar(b: &[u8]) -> Option<Vec<InspectedArchiveEntry>> {
    let mut pos = 0usize;
    let mut long_name: Option<Vec<u8>> = None;
    let mut entries = Vec::new();
    while entries.len() < MAX_ARCHIVE_ENTRIES {
        let Some(header) = slice(b, pos, 512) else {
            break;
        };
        if header.iter().all(|&c| c == 0) {
            break;
        }
        if !tar_checksum_ok(header) {
            break;
        }
        let Some(size) = header.get(124..136).and_then(tar_number) else {
            break;
        };
        let Ok(size_usize) = usize::try_from(size) else {
            break;
        };
        let data = pos + 512;
        match header.get(156).copied().unwrap_or(b'0') {
            b'L' => match slice(b, data, size_usize) {
                Some(name) => long_name = Some(c_string(name).to_vec()),
                None => break,
            },
            // PAX and GNU long-link metadata records describe the next header.
            b'x' | b'g' | b'K' => {}
            _ => {
                let name = long_name.take().unwrap_or_else(|| {
                    let name = c_string(header.get(0..100).unwrap_or_default());
                    let prefix = c_string(header.get(345..500).unwrap_or_default());
                    if prefix.is_empty() {
                        name.to_vec()
                    } else {
                        [prefix, b"/", name].concat()
                    }
                });
                entries.push(entry(&name, Some(size), None, false));
            }
        }
        let Some(next) = size_usize
            .div_ceil(512)
            .checked_mul(512)
            .and_then(|padded| data.checked_add(padded))
        else {
            break;
        };
        pos = next;
    }
    (!entries.is_empty()).then_some(entries)
}

fn vint(b: &[u8], pos: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in 0..10 {
        let byte = *b.get(*pos)?;
        *pos += 1;
        value |= u64::from(byte & 0x7F) << (7 * shift);
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn rar5_extra_has_encryption(b: &[u8], start: usize, end: usize) -> bool {
    let mut pos = start;
    while pos < end {
        let Some(size) = vint(b, &mut pos).and_then(|s| usize::try_from(s).ok()) else {
            return false;
        };
        let record = pos;
        let Some(kind) = vint(b, &mut pos) else {
            return false;
        };
        if kind == 1 {
            return true;
        }
        match record.checked_add(size) {
            Some(next) if next > record => pos = next,
            _ => return false,
        }
    }
    false
}

/// Returns `(entries, headers_encrypted, parsed_any_block)`.
fn inspect_rar5(b: &[u8]) -> (Vec<InspectedArchiveEntry>, bool, bool) {
    let mut pos = RAR5_SIGNATURE.len();
    let mut entries = Vec::new();
    let mut parsed = false;
    while entries.len() < MAX_ARCHIVE_ENTRIES {
        let mut p = pos + 4; // header CRC32
        let Some(size) = vint(b, &mut p).filter(|s| (1..=MAX_RAR5_HEADER_BYTES).contains(s)) else {
            break;
        };
        let Some(end) = usize::try_from(size).ok().and_then(|s| p.checked_add(s)) else {
            break;
        };
        if end > b.len() {
            break;
        }
        let (Some(kind), Some(flags)) = (vint(b, &mut p), vint(b, &mut p)) else {
            break;
        };
        let extra = if flags & 1 != 0 {
            vint(b, &mut p)
        } else {
            Some(0)
        };
        let data = if flags & 2 != 0 {
            vint(b, &mut p)
        } else {
            Some(0)
        };
        let (Some(extra), Some(data)) = (extra, data) else {
            break;
        };
        parsed = true;
        match kind {
            2 => {
                let file_flags = vint(b, &mut p).unwrap_or(0);
                let unpacked = vint(b, &mut p);
                let _attributes = vint(b, &mut p);
                if file_flags & 0x02 != 0 {
                    p += 4;
                }
                if file_flags & 0x04 != 0 {
                    p += 4;
                }
                let _compression = vint(b, &mut p);
                let _host_os = vint(b, &mut p);
                let name = vint(b, &mut p)
                    .and_then(|len| usize::try_from(len).ok())
                    .and_then(|len| slice(b, p, len))
                    .filter(|_| p <= end);
                let Some(name) = name else {
                    break;
                };
                let extra_start = usize::try_from(extra)
                    .ok()
                    .and_then(|e| end.checked_sub(e))
                    .unwrap_or(end);
                entries.push(entry(
                    name,
                    unpacked.filter(|_| file_flags & 0x08 == 0),
                    Some(data),
                    rar5_extra_has_encryption(b, extra_start, end),
                ));
            }
            // Archive encryption header: every following header is encrypted.
            4 => return (entries, true, parsed),
            5 => break,
            _ => {}
        }
        // Everything after the data lies outside of what was fetched, or the size is made up.
        let next = usize::try_from(data).ok().and_then(|d| end.checked_add(d));
        let Some(next) = next.filter(|&next| next < b.len()) else {
            break;
        };
        pos = next;
    }
    (entries, false, parsed)
}

/// Returns `(entries, headers_encrypted, parsed_any_block)`.
fn inspect_rar4(b: &[u8]) -> (Vec<InspectedArchiveEntry>, bool, bool) {
    let mut pos = RAR4_SIGNATURE.len();
    let mut entries = Vec::new();
    let mut parsed = false;
    while entries.len() < MAX_ARCHIVE_ENTRIES {
        let (Some(&kind), Some(flags), Some(head_size)) =
            (b.get(pos + 2), le_u16(b, pos + 3), le_u16(b, pos + 5))
        else {
            break;
        };
        let head_size = usize::from(head_size);
        if head_size < 7 || pos.checked_add(head_size).is_none_or(|end| end > b.len()) {
            break;
        }
        let add_size = if flags & 0x8000 != 0 {
            match le_u32(b, pos + 7) {
                Some(v) => u64::from(v),
                None => break,
            }
        } else {
            0
        };
        parsed = true;
        match kind {
            0x73 if flags & 0x0080 != 0 => return (entries, true, parsed),
            0x74 => {
                let (Some(pack), Some(unpacked), Some(name_size)) =
                    (le_u32(b, pos + 7), le_u32(b, pos + 11), le_u16(b, pos + 26))
                else {
                    break;
                };
                let (mut pack, mut unpacked) = (u64::from(pack), u64::from(unpacked));
                let mut name_at = pos + 32;
                if flags & 0x0100 != 0 {
                    let (Some(high_pack), Some(high_unpacked)) =
                        (le_u32(b, pos + 32), le_u32(b, pos + 36))
                    else {
                        break;
                    };
                    pack |= u64::from(high_pack) << 32;
                    unpacked |= u64::from(high_unpacked) << 32;
                    name_at = pos + 40;
                }
                let Some(name) = slice(b, name_at, usize::from(name_size)) else {
                    break;
                };
                // Unicode names store an ASCII fallback, a NUL, then the encoded form.
                let name = if flags & 0x0200 != 0 {
                    c_string(name)
                } else {
                    name
                };
                let unknown_size = unpacked == u64::from(u32::MAX) && flags & 0x0100 == 0;
                entries.push(entry(
                    name,
                    (!unknown_size).then_some(unpacked),
                    Some(pack),
                    flags & 0x0004 != 0,
                ));
            }
            0x7B => break,
            _ => {}
        }
        let Some(next) = usize::try_from(add_size)
            .ok()
            .and_then(|a| pos.checked_add(head_size)?.checked_add(a))
        else {
            break;
        };
        pos = next;
    }
    (entries, false, parsed)
}

fn inspect_7z(b: &[u8]) -> Option<Vec<InspectedArchiveEntry>> {
    let offset = le_u64(b, 12)?;
    let size = le_u64(b, 20)?;
    let total = offset.checked_add(size)?.checked_add(32)?;
    Some(vec![InspectedArchiveEntry {
        member_path: SEVEN_Z_CONTAINER_ENTRY.into(),
        uncompressed_bytes: None,
        compressed_bytes: Some(total),
        encrypted: false,
    }])
}

fn inspection(
    format: &str,
    entries: Vec<InspectedArchiveEntry>,
    headers_encrypted: bool,
) -> ArchiveInspection {
    ArchiveInspection {
        format: format.into(),
        encrypted: headers_encrypted || entries.iter().any(|e| e.encrypted),
        entries,
    }
}

/// Lists archive members from header metadata only.
pub fn inspect_archive_bytes(bytes: &[u8]) -> Result<ArchiveInspection, ContractError> {
    if bytes.starts_with(RAR5_SIGNATURE) {
        let (entries, encrypted, parsed) = inspect_rar5(bytes);
        return if parsed && (encrypted || !entries.is_empty()) {
            Ok(inspection("rar5", entries, encrypted))
        } else {
            Err(unsupported())
        };
    }
    if bytes.starts_with(RAR4_SIGNATURE) {
        let (entries, encrypted, parsed) = inspect_rar4(bytes);
        return if parsed && (encrypted || !entries.is_empty()) {
            Ok(inspection("rar4", entries, encrypted))
        } else {
            Err(unsupported())
        };
    }
    if bytes.starts_with(SEVEN_Z_SIGNATURE) {
        return inspect_7z(bytes)
            .map(|entries| inspection("7z", entries, false))
            .ok_or_else(unsupported);
    }
    if bytes.starts_with(b"PK") {
        return zip_central_directory(bytes)
            .or_else(|| zip_local_headers(bytes))
            .map(|entries| inspection("zip", entries, false))
            .ok_or_else(unsupported);
    }
    if bytes.get(257..262) == Some(&b"ustar"[..]) {
        return inspect_tar(bytes)
            .map(|entries| inspection("tar", entries, false))
            .ok_or_else(unsupported);
    }
    Err(unsupported())
}

fn now_utc() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn stored_size(v: Option<u64>) -> Option<i64> {
    v.and_then(|v| i64::try_from(v).ok())
}

fn list_entries(conn: &Connection, file_id: FileId) -> Result<Vec<ArchiveEntryRow>, ContractError> {
    let mut stmt = conn
        .prepare(
            "SELECT entry_id,file_id,format,member_path,uncompressed_bytes,compressed_bytes,encrypted,observed_at_utc
             FROM archive_entries WHERE file_id=?1 ORDER BY member_path,entry_id",
        )
        .map_err(persistence)?;
    let rows = stmt
        .query_map([file_id.get()], |r| {
            Ok(ArchiveEntryRow {
                entry_id: r.get(0)?,
                file_id: FileId(r.get(1)?),
                format: r.get(2)?,
                member_path: r.get(3)?,
                uncompressed_bytes: r
                    .get::<_, Option<i64>>(4)?
                    .and_then(|v| u64::try_from(v).ok()),
                compressed_bytes: r
                    .get::<_, Option<i64>>(5)?
                    .and_then(|v| u64::try_from(v).ok()),
                encrypted: r.get::<_, i64>(6)? == 1,
                observed_at_utc: r.get(7)?,
            })
        })
        .map_err(persistence)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(persistence)?;
    Ok(rows)
}

/// Replaces the stored member listing for `file_id` with `inspection` and advances
/// `catalog_revision`.
pub fn record_archive_entries(
    catalog: &SqliteCatalog,
    file_id: FileId,
    inspection: &ArchiveInspection,
) -> Result<Vec<ArchiveEntryRow>, ContractError> {
    if inspection.entries.len() > MAX_ARCHIVE_ENTRIES {
        return Err(ContractError::InvalidQuery(format!(
            "archive listing exceeds {MAX_ARCHIVE_ENTRIES} entries"
        )));
    }
    let mut handle = catalog.lock()?;
    let tx = handle
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(persistence)?;
    let exists: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM files WHERE file_id=?1)",
            [file_id.get()],
            |r| r.get(0),
        )
        .map_err(persistence)?;
    if !exists {
        return Err(ContractError::InvalidQuery(format!(
            "unknown file_id {file_id}"
        )));
    }
    tx.execute(
        "DELETE FROM archive_entries WHERE file_id=?1",
        [file_id.get()],
    )
    .map_err(persistence)?;
    let observed = now_utc();
    {
        let mut insert = tx
            .prepare(
                "INSERT INTO archive_entries(file_id,format,member_path,uncompressed_bytes,compressed_bytes,encrypted,observed_at_utc)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)
                 ON CONFLICT(file_id,member_path) DO UPDATE SET
                   format=excluded.format,
                   uncompressed_bytes=excluded.uncompressed_bytes,
                   compressed_bytes=excluded.compressed_bytes,
                   encrypted=excluded.encrypted,
                   observed_at_utc=excluded.observed_at_utc",
            )
            .map_err(persistence)?;
        for e in &inspection.entries {
            insert
                .execute(params![
                    file_id.get(),
                    inspection.format,
                    member_name(e.member_path.as_bytes()),
                    stored_size(e.uncompressed_bytes),
                    stored_size(e.compressed_bytes),
                    i64::from(e.encrypted),
                    observed
                ])
                .map_err(persistence)?;
        }
    }
    bump_catalog_revision(&tx)?;
    let rows = list_entries(&tx, file_id)?;
    tx.commit().map_err(persistence)?;
    Ok(rows)
}

pub fn list_archive_entries(
    catalog: &SqliteCatalog,
    file_id: FileId,
) -> Result<Vec<ArchiveEntryRow>, ContractError> {
    let handle = catalog.checkout_reader()?;
    list_entries(&handle, file_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_support::{count, unique_temp_dir};

    fn row(path: &str) -> ArchiveEntryRow {
        ArchiveEntryRow {
            entry_id: 1,
            file_id: FileId(1),
            format: "zip".into(),
            member_path: path.into(),
            uncompressed_bytes: None,
            compressed_bytes: None,
            encrypted: false,
            observed_at_utc: 0,
        }
    }

    #[test]
    fn unsafe_paths_are_reported_without_configured_extensions() {
        let unsafe_paths = [
            "../outside.txt",
            r"..\outside.jpg",
            "/etc/passwd",
            r"\rooted.txt",
            r"C:\evil.txt",
            "d:relative.txt",
            r"folder/..\nested.txt",
            "file\0name.txt",
        ];
        let mut entries = unsafe_paths.map(row).to_vec();
        entries.extend(["../outside.txt", "folder/file..txt", "1:ok.txt"].map(row));
        assert_eq!(dangerous_entries(&entries, &[]), unsafe_paths);
    }

    #[test]
    fn dangerous_extensions_can_be_embedded_or_final() {
        let entries = [
            "invoice.exe.pdf",
            "invoice.pdf.exe",
            "readme.BAT.txt",
            "folder/release.v1.2.jpg",
            "folder.exe.pdf/safe.txt",
            ".exe.pdf",
        ]
        .map(row);
        assert_eq!(
            dangerous_entries(&entries, &[".EXE".into(), "bat".into()]),
            ["invoice.exe.pdf", "invoice.pdf.exe", "readme.BAT.txt"]
        );
    }

    #[test]
    fn dangerous_paths_preserve_order_and_stop_at_fifty() {
        let entries = [
            "dir/a.ExE",
            r"folder\test.BAT",
            ".exe",
            "dir.exe/a",
            r"a\.hide.exe/",
            "dir/a.ExE",
            "safe.txt",
            "x.",
        ]
        .map(row);
        assert!(dangerous_entries(&entries, &[]).is_empty());
        let exts = [".EXE".into(), "bat".into()];
        assert_eq!(
            dangerous_entries(&entries, &exts),
            ["dir/a.ExE", r"folder\test.BAT", r"a\.hide.exe/"]
        );
        let many: Vec<_> = (0..60).map(|n| row(&format!("{n}.exe"))).collect();
        let reported = dangerous_entries(&many, &exts);
        assert_eq!(reported.len(), 50);
        assert_eq!(reported[49], "49.exe");
    }

    fn zip(members: &[(&str, u16, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, flags, data) in members {
            let offset = out.len() as u32;
            let size = (data.len() as u32).to_le_bytes();
            let name_len = (name.len() as u16).to_le_bytes();
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&flags.to_le_bytes());
            out.extend_from_slice(&[0; 10]); // method, time, date, crc
            out.extend_from_slice(&size);
            out.extend_from_slice(&size);
            out.extend_from_slice(&name_len);
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);

            central.extend_from_slice(b"PK\x01\x02");
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&flags.to_le_bytes());
            central.extend_from_slice(&[0; 10]); // method, time, date, crc
            central.extend_from_slice(&size);
            central.extend_from_slice(&size);
            central.extend_from_slice(&name_len);
            central.extend_from_slice(&[0; 12]); // extra, comment, disk, attrs
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_offset = out.len() as u32;
        let n = (members.len() as u16).to_le_bytes();
        out.extend_from_slice(&central);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&n);
        out.extend_from_slice(&n);
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&[0; 2]);
        out
    }

    fn tar(members: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, data) in members {
            let mut header = [0u8; 512];
            header[..name.len()].copy_from_slice(name.as_bytes());
            header[100..108].copy_from_slice(b"0000644\0");
            header[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
            header[136..148].copy_from_slice(b"00000000000\0");
            header[148..156].copy_from_slice(b"        ");
            header[156] = b'0';
            header[257..263].copy_from_slice(b"ustar\0");
            header[263..265].copy_from_slice(b"00");
            let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
            header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
            out.extend_from_slice(&header);
            out.extend_from_slice(data);
            out.resize(out.len().div_ceil(512) * 512, 0);
        }
        out.extend_from_slice(&[0; 1024]);
        out
    }

    fn v(mut n: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = (n & 0x7F) as u8;
            n >>= 7;
            if n == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }

    fn rar5_block(body: &[u8]) -> Vec<u8> {
        let mut out = vec![0; 4];
        out.extend(v(body.len() as u64));
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn a_rar5_block_with_an_absurd_size_ends_the_listing() {
        // The data size makes the next position run past what an integer holds.
        for size in [u64::MAX, u64::MAX - 40, 1 << 62] {
            let mut bytes = RAR5_SIGNATURE.to_vec();
            let mut body = vec![2, 0x02];
            body.extend(v(size));
            body.extend([0, 0, 0, 0, 0, 1, b'a']);
            bytes.extend(rar5_block(&body));
            bytes.extend(rar5_block(&[5, 0, 0]));
            let _ = inspect_archive_bytes(&bytes);
        }
    }

    fn rar5(members: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = RAR5_SIGNATURE.to_vec();
        out.extend(rar5_block(&[1, 0, 0]));
        for (name, data, encrypted) in members {
            let extra: Vec<u8> = if *encrypted { vec![3, 1, 0, 0] } else { vec![] };
            let mut body = vec![2];
            let flags = 0x02 | if extra.is_empty() { 0 } else { 0x01 };
            body.extend(v(flags));
            if !extra.is_empty() {
                body.extend(v(extra.len() as u64));
            }
            body.extend(v(data.len() as u64));
            body.extend(v(0)); // file flags
            body.extend(v(1234)); // unpacked size
            body.extend(v(0)); // attributes
            body.extend(v(0)); // compression
            body.extend(v(0)); // host OS
            body.extend(v(name.len() as u64));
            body.extend_from_slice(name.as_bytes());
            body.extend_from_slice(&extra);
            out.extend(rar5_block(&body));
            out.extend_from_slice(data);
        }
        out.extend(rar5_block(&[5, 0, 0]));
        out
    }

    fn rar4_encrypted_member() -> Vec<u8> {
        let mut out = RAR4_SIGNATURE.to_vec();
        out.extend_from_slice(&[0, 0, 0x73, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0]);
        let name = b"secret.bin";
        let data = [9u8; 5];
        out.extend_from_slice(&[0, 0, 0x74]);
        out.extend_from_slice(&(0x8000u16 | 0x0004).to_le_bytes());
        out.extend_from_slice(&((32 + name.len()) as u16).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&77u32.to_le_bytes());
        out.extend_from_slice(&[0; 11]); // host OS, CRC, time, version, method
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&[0; 4]); // attributes
        out.extend_from_slice(name);
        out.extend_from_slice(&data);
        out.extend_from_slice(&[0, 0, 0x7B, 0, 0, 7, 0]);
        out
    }

    #[test]
    fn inspects_zip_tar_rar_and_7z_headers() {
        let plain =
            inspect_archive_bytes(&zip(&[("a.txt", 0, b"hello"), ("dir/b.jpg", 0, b"jpg")]))
                .unwrap();
        assert_eq!(plain.format, "zip");
        assert!(!plain.encrypted);
        assert_eq!(plain.entries.len(), 2);
        assert_eq!(plain.entries[1].member_path, "dir/b.jpg");
        assert_eq!(plain.entries[0].uncompressed_bytes, Some(5));

        let locked = inspect_archive_bytes(&zip(&[("secret.txt", 1, b"xx")])).unwrap();
        assert!(locked.encrypted && locked.entries[0].encrypted);

        // A truncated prefix without the central directory still lists local headers.
        let full = zip(&[("a.txt", 0, b"hello"), ("c.txt", 0, b"abc")]);
        let prefix = inspect_archive_bytes(&full[..60]).unwrap();
        assert_eq!(prefix.entries.len(), 1);

        let t = inspect_archive_bytes(&tar(&[("x/one.txt", b"12345"), ("two.bin", &[7; 600])]))
            .unwrap();
        assert_eq!(t.format, "tar");
        assert_eq!(t.entries[0].member_path, "x/one.txt");
        assert_eq!(t.entries[1].uncompressed_bytes, Some(600));

        let r = inspect_archive_bytes(&rar5(&[
            ("movie.mkv", b"data", false),
            ("pw.txt", b"zz", true),
        ]))
        .unwrap();
        assert_eq!(r.format, "rar5");
        assert_eq!(r.entries.len(), 2);
        assert_eq!(r.entries[0].member_path, "movie.mkv");
        assert_eq!(r.entries[0].uncompressed_bytes, Some(1234));
        assert_eq!(r.entries[0].compressed_bytes, Some(4));
        assert!(!r.entries[0].encrypted && r.entries[1].encrypted && r.encrypted);

        let r4 = inspect_archive_bytes(&rar4_encrypted_member()).unwrap();
        assert_eq!(r4.format, "rar4");
        assert_eq!(r4.entries[0].member_path, "secret.bin");
        assert_eq!(r4.entries[0].uncompressed_bytes, Some(77));
        assert!(r4.encrypted);

        let mut seven = SEVEN_Z_SIGNATURE.to_vec();
        seven.extend_from_slice(&[0, 4, 0, 0, 0, 0]);
        seven.extend_from_slice(&10u64.to_le_bytes());
        seven.extend_from_slice(&5u64.to_le_bytes());
        seven.extend_from_slice(&[0; 4]);
        let s = inspect_archive_bytes(&seven).unwrap();
        assert_eq!(s.format, "7z");
        assert_eq!(s.entries[0].compressed_bytes, Some(47));

        for bad in [
            &b"plain text, not an archive"[..],
            &seven[..20],
            RAR5_SIGNATURE,
            b"PK\x03",
        ] {
            assert!(matches!(
                inspect_archive_bytes(bad),
                Err(ContractError::InvalidQuery(_))
            ));
        }
    }

    #[test]
    fn records_and_replaces_archive_entries() {
        let dir = unique_temp_dir("archives");
        let catalog = SqliteCatalog::open(&dir.join("catalog")).unwrap();
        catalog
            .lock()
            .unwrap()
            .conn
            .execute(
                "INSERT INTO files(file_id,content_type,completeness,availability,created_revision)
                 VALUES(1,'archives','unknown','unknown',1)",
                [],
            )
            .unwrap();
        let inspection =
            inspect_archive_bytes(&zip(&[("a.txt", 0, b"hello"), ("b.txt", 1, b"x")])).unwrap();
        let rows = record_archive_entries(&catalog, FileId(1), &inspection).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].member_path, "a.txt");
        assert!(rows[1].encrypted);
        assert_eq!(list_archive_entries(&catalog, FileId(1)).unwrap(), rows);

        let rar = inspect_archive_bytes(&rar5(&[("only.mkv", b"d", false)])).unwrap();
        let rows = record_archive_entries(&catalog, FileId(1), &rar).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].format, "rar5");
        assert_eq!(count(&catalog, "SELECT count(*) FROM archive_entries"), 1);
        assert!(matches!(
            record_archive_entries(&catalog, FileId(99), &rar),
            Err(ContractError::InvalidQuery(_))
        ));
        let _ = std::fs::remove_dir_all(dir);
    }
}
