//! Archive passwords that came with a post: in an NZB, its file name, a subject or a text file.
//!
//! They are clues for the person who opens the archive elsewhere. Nothing here opens an archive,
//! so no password is ever called right. Values must not reach a log or an error message.

use crate::catalog::SqliteCatalog;
use crate::jobs::crawl::split_archive;
use crate::policies::persistence;
use bindiggity_contracts::{ContractError, FileId};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

pub const MAX_PASSWORD_CHARS: usize = 256;
/// More candidates than this in one text are noise, not passwords.
const MAX_FOUND: usize = 8;
/// Text files read for one search, and how much of each.
pub const MAX_TEXT_FILES: usize = 3;
pub const MAX_TEXT_BYTES: usize = 64 * 1024;
/// Files of one post have nearby IDs, whether a crawl or an NZB brought them.
const NEARBY_IDS: i64 = 2_000;
/// Files of the same set that share what is known about one of them.
const MAX_SET_FILES: i64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasswordSource {
    Nzb,
    NzbName,
    Subject,
    TextFile,
    User,
}

impl PasswordSource {
    fn name(self) -> &'static str {
        match self {
            Self::Nzb => "nzb",
            Self::NzbName => "nzb_name",
            Self::Subject => "subject",
            Self::TextFile => "text_file",
            Self::User => "user",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchivePassword {
    /// `None` for one that is read from the subject each time and not stored.
    pub password_id: Option<i64>,
    pub value: String,
    pub source: PasswordSource,
    pub source_name: Option<String>,
}

// Written by hand so that a debug print cannot leak the value.
impl std::fmt::Debug for ArchivePassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArchivePassword")
            .field("password_id", &self.password_id)
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePasswords {
    pub passwords: Vec<ArchivePassword>,
    /// A listed member of the archive, or of another archive in its set, is encrypted.
    pub encrypted: bool,
}

/// A text file that was posted together with an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextFile {
    pub file_id: FileId,
    pub name: String,
}

/// The password as it may be stored, or `None` when it cannot be one.
pub fn clean(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()
        && value.chars().count() <= MAX_PASSWORD_CHARS
        && !value.chars().any(char::is_control))
    .then(|| value.to_owned())
}

/// The password in a name such as `release{{password}}.nzb`, a convention of NZB sites.
pub fn from_nzb_name(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let stem = name[..lower.strip_suffix(".nzb").unwrap_or(&lower).len()].trim_end();
    // A browser that saves the file twice adds " (1)".
    let stem = stem
        .strip_suffix(')')
        .and_then(|s| s.rsplit_once(" ("))
        .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .map_or(stem, |(s, _)| s);
    let (_, value) = stem.strip_suffix("}}")?.split_once("{{")?;
    clean(value)
}

/// Words that follow "password:" without being one.
const NOT_A_PASSWORD: [&str; 16] = [
    "no",
    "none",
    "not",
    "n/a",
    "na",
    "nil",
    "nope",
    "without",
    "yes",
    "see",
    "in",
    "inside",
    "is",
    "yenc",
    "required",
    "protected",
];

fn value_after_separator(rest: &str) -> Option<&str> {
    let rest = rest.trim_start_matches([' ', '\t']);
    if let Some(quote) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        return rest[1..].split_once(quote).map(|(value, _)| value);
    }
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '"')
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

/// Reads `password: x`, `pw=x` and the like, starting right after the keyword.
fn after_keyword(before: &str, rest: &str) -> Option<String> {
    // A text file often lines its values up with dots: "Password.......: x".
    let rest = rest.trim_start_matches([' ', '\t', '.']);
    let value = value_after_separator(rest.strip_prefix([':', '='])?)?;
    // "[pw: x]" and "(pw: x)": the bracket belongs to the sentence.
    let closing = match before.trim_end().chars().next_back() {
        Some('[') => Some(']'),
        Some('(') => Some(')'),
        Some('{') => Some('}'),
        Some('<') => Some('>'),
        _ => None,
    };
    let value = closing
        .and_then(|c| value.split_once(c))
        .map_or(value, |(value, _)| value);
    let bare = value.trim_matches(|c: char| !c.is_alphanumeric());
    if NOT_A_PASSWORD.iter().any(|w| bare.eq_ignore_ascii_case(w)) {
        return None;
    }
    clean(value)
}

/// Candidates in one line of text or a subject, in the order in which they appear.
fn in_line(line: &str) -> Vec<String> {
    let mut found: Vec<(usize, String)> = Vec::new();
    let mut from = 0;
    while let Some(open) = line[from..].find("{{").map(|i| from + i) {
        let Some(close) = line[open + 2..].find("}}").map(|i| open + 2 + i) else {
            break;
        };
        found.extend(clean(&line[open + 2..close]).map(|value| (open, value)));
        from = close + 2;
    }
    // ASCII lowering keeps every byte offset.
    let lower = line.to_ascii_lowercase();
    for keyword in ["password", "passwort", "passwd", "pass", "pwd", "pw"] {
        for (start, _) in lower.match_indices(keyword) {
            // Not inside another word, such as "bypass" or "compass".
            if line[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                continue;
            }
            let value = after_keyword(&line[..start], &line[start + keyword.len()..]);
            found.extend(value.map(|value| (start, value)));
        }
    }
    found.sort_by_key(|(at, _)| *at);
    found.into_iter().map(|(_, value)| value).collect()
}

/// Password candidates in a subject or a text file, without repeats.
pub fn from_text(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for value in text.lines().flat_map(in_line) {
        if !found.contains(&value) {
            found.push(value);
            if found.len() == MAX_FOUND {
                break;
            }
        }
    }
    found
}

/// Reads the text of an `.nfo` or `.txt` file: UTF-8, or else Windows-1252.
pub fn from_text_file(bytes: &[u8]) -> Vec<String> {
    let bytes = &bytes[..bytes.len().min(MAX_TEXT_BYTES)];
    // The cut can fall inside a character, which does not make the text Windows-1252.
    match std::str::from_utf8(bytes) {
        Ok(text) => from_text(text),
        Err(e) if e.error_len().is_none() => {
            from_text(&String::from_utf8_lossy(&bytes[..e.valid_up_to()]))
        }
        Err(_) => from_text(
            &encoding_rs::WINDOWS_1252
                .decode_without_bom_handling(bytes)
                .0,
        ),
    }
}

/// Stores one password for those of `files` that do not have it yet. Returns whether any did not.
pub(crate) fn store(
    conn: &Connection,
    value: &str,
    source: PasswordSource,
    source_name: Option<&str>,
    files: &[i64],
) -> Result<bool, ContractError> {
    let mut known = conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM file_passwords fp
                           JOIN archive_passwords p ON p.password_id=fp.password_id
                           WHERE fp.file_id=?1 AND p.value=?2)",
        )
        .map_err(persistence)?;
    let mut missing = Vec::new();
    for file in files {
        if !known
            .query_row(params![file, value], |r| r.get::<_, bool>(0))
            .map_err(persistence)?
        {
            missing.push(*file);
        }
    }
    if missing.is_empty() {
        return Ok(false);
    }
    // A password is never shared between posts: many posts use the same common one, and
    // removing it from one of them must not touch the others.
    let id: i64 = conn
        .query_row(
            "INSERT INTO archive_passwords(value,source,source_name,created_at_utc)
             VALUES(?1,?2,?3,unixepoch()) RETURNING password_id",
            params![value, source.name(), source_name],
            |r| r.get(0),
        )
        .map_err(persistence)?;
    let mut link = conn
        .prepare_cached("INSERT OR IGNORE INTO file_passwords(file_id,password_id) VALUES(?1,?2)")
        .map_err(persistence)?;
    for file in missing {
        link.execute([file, id]).map_err(persistence)?;
    }
    Ok(true)
}

/// The name that the volumes of one archive share, and how they are numbered: `part` for
/// `name.part01.rar`, `7z` or `zip` for `name.7z.001`, and `old` for `name.rar`, `name.r00` or
/// `name.zip`, `name.z01`.
fn volume_stem(name: &str) -> Option<(&str, &'static str)> {
    if let Some(split) = split_archive(name) {
        return Some(split);
    }
    let (base, extension) = name.rsplit_once('.')?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let extension = extension.to_ascii_lowercase();
    if extension == "rar"
        && let Some((stem, part)) = base.rsplit_once('.')
        && part
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("part"))
        && digits(&part[4..])
    {
        return Some((stem, "part"));
    }
    let numbered =
        extension.len() == 3 && extension.starts_with(['r', 's', 'z']) && digits(&extension[1..]);
    (extension == "rar" || extension == "zip" || numbered).then_some((base, "old"))
}

/// The other volumes of an archive that the same sender posted. A set holds them too, but only
/// once the grouping has run.
fn volumes_of(conn: &Connection, file: FileId) -> Result<Vec<i64>, ContractError> {
    let known: Option<(String, String)> = conn
        .prepare_cached(
            "SELECT display_filename,normalized_sender FROM files WHERE file_id=?1
               AND content_type='archives' AND display_filename IS NOT NULL
               AND normalized_sender<>''",
        )
        .and_then(|mut q| {
            q.query_row([file.get()], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
        })
        .map_err(persistence)?;
    let Some((name, sender)) = known else {
        return Ok(Vec::new());
    };
    let Some(volume) = volume_stem(&name).filter(|(stem, _)| !stem.is_empty()) else {
        return Ok(Vec::new());
    };
    // `/` is the character after `.`, so this reads the names that begin with the stem and a dot.
    let mut stmt = conn
        .prepare_cached(
            "SELECT file_id,display_filename FROM files INDEXED BY idx_files_browse_name
             WHERE content_type='archives' AND content_type<>'unidentified'
               AND display_filename>?1||'.' AND display_filename<?1||'/'
               AND normalized_sender=?2 LIMIT ?3",
        )
        .map_err(persistence)?;
    let rows = stmt
        .query_map(params![volume.0, sender, MAX_SET_FILES], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
        .map_err(persistence)?;
    Ok(rows
        .into_iter()
        .filter(|(_, other)| volume_stem(other) == Some(volume))
        .map(|(id, _)| id)
        .collect())
}

/// The file, the other files of its sets and the other volumes of its archive.
fn with_its_set(conn: &Connection, file: FileId) -> Result<Vec<i64>, ContractError> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM files WHERE file_id=?1)",
            [file.get()],
            |r| r.get(0),
        )
        .map_err(persistence)?;
    if !exists {
        return Err(ContractError::InvalidQuery(format!(
            "unknown file_id {file}"
        )));
    }
    let mut stmt = conn
        .prepare_cached(
            "SELECT ?1 UNION SELECT m.file_id FROM set_members t
             JOIN set_members m ON m.set_id=t.set_id WHERE t.file_id=?1 LIMIT ?2",
        )
        .map_err(persistence)?;
    let mut files = stmt
        .query_map([file.get(), MAX_SET_FILES], |r| r.get(0))
        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
        .map_err(persistence)?;
    files.extend(volumes_of(conn, file)?);
    files.sort_unstable();
    files.dedup();
    Ok(files)
}

pub(crate) fn first_subject(
    conn: &Connection,
    file: FileId,
) -> Result<Option<String>, ContractError> {
    conn.prepare_cached(
        "SELECT a.raw_subject FROM file_segments s JOIN articles a ON a.article_id=s.article_id
         WHERE s.file_id=?1 ORDER BY s.part_number,s.variant_id LIMIT 1",
    )
    .and_then(|mut q| q.query_row([file.get()], |r| r.get(0)).optional())
    .map_err(persistence)
}

/// What is known for an archive: the stored passwords of its set, then those in its subject.
pub fn list(catalog: &SqliteCatalog, file: FileId) -> Result<FilePasswords, ContractError> {
    let conn = catalog.checkout_reader()?;
    let files = with_its_set(&conn, file)?;
    let mut stored = conn
        .prepare_cached(
            "SELECT p.password_id,p.value,p.source,p.source_name FROM file_passwords fp
             JOIN archive_passwords p ON p.password_id=fp.password_id WHERE fp.file_id=?1",
        )
        .map_err(persistence)?;
    let mut member = conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM archive_entries WHERE file_id=?1 AND encrypted=1)",
        )
        .map_err(persistence)?;
    let mut found = std::collections::BTreeMap::new();
    let mut encrypted = false;
    for id in files {
        let rows = stored
            .query_map([id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(persistence)?;
        for row in rows {
            let (password_id, value, source, source_name) = row.map_err(persistence)?;
            let source = match source.as_str() {
                "nzb" => PasswordSource::Nzb,
                "nzb_name" => PasswordSource::NzbName,
                "text_file" => PasswordSource::TextFile,
                _ => PasswordSource::User,
            };
            found.insert(
                password_id,
                ArchivePassword {
                    password_id: Some(password_id),
                    value,
                    source,
                    source_name,
                },
            );
        }
        encrypted = encrypted || member.query_row([id], |r| r.get(0)).map_err(persistence)?;
    }
    let mut passwords: Vec<ArchivePassword> = Vec::new();
    for password in found.into_values() {
        if !passwords.iter().any(|p| p.value == password.value) {
            passwords.push(password);
        }
    }
    for value in from_text(&first_subject(&conn, file)?.unwrap_or_default()) {
        if !passwords.iter().any(|p| p.value == value) {
            passwords.push(ArchivePassword {
                password_id: None,
                value,
                source: PasswordSource::Subject,
                source_name: None,
            });
        }
    }
    Ok(FilePasswords {
        passwords,
        encrypted,
    })
}

/// Stores passwords for an archive and the other files of its set.
pub fn add(
    catalog: &SqliteCatalog,
    file: FileId,
    values: &[String],
    source: PasswordSource,
    source_name: Option<&str>,
) -> Result<(), ContractError> {
    let mut handle = catalog.lock()?;
    let tx = handle
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(persistence)?;
    let files = with_its_set(&tx, file)?;
    for value in values {
        let value = clean(value).ok_or_else(|| {
            ContractError::InvalidQuery(format!(
                "a password has 1 to {MAX_PASSWORD_CHARS} characters on one line"
            ))
        })?;
        store(&tx, &value, source, source_name, &files)?;
    }
    tx.commit().map_err(persistence)
}

/// Removes a stored password from every file that it came with. Returns whether it was there.
pub fn remove(
    catalog: &SqliteCatalog,
    file: FileId,
    password_id: i64,
) -> Result<bool, ContractError> {
    let mut handle = catalog.lock()?;
    let tx = handle
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(persistence)?;
    let mut linked = false;
    {
        let mut stmt = tx
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM file_passwords WHERE file_id=?1 AND password_id=?2)",
            )
            .map_err(persistence)?;
        for id in with_its_set(&tx, file)? {
            linked = linked
                || stmt
                    .query_row([id, password_id], |r| r.get(0))
                    .map_err(persistence)?;
        }
    }
    if linked {
        tx.execute(
            "DELETE FROM archive_passwords WHERE password_id=?1",
            [password_id],
        )
        .map_err(persistence)?;
    }
    tx.commit().map_err(persistence)?;
    Ok(linked)
}

/// The one stored password that every file has, if there is exactly one.
pub(crate) fn shared(conn: &Connection, files: &[i64]) -> Result<Option<String>, ContractError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT DISTINCT p.value FROM file_passwords fp
             JOIN archive_passwords p ON p.password_id=fp.password_id WHERE fp.file_id=?1 LIMIT 2",
        )
        .map_err(persistence)?;
    let mut shared: Option<String> = None;
    for file in files {
        let values = stmt
            .query_map([file], |r| r.get::<_, String>(0))
            .map_err(persistence)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(persistence)?;
        let [value] = values.as_slice() else {
            return Ok(None);
        };
        if shared.get_or_insert_with(|| value.clone()) != value {
            return Ok(None);
        }
    }
    Ok(shared)
}

/// The name of a text file in a subject. The catalog does not recognise these names itself.
fn text_file_name(subject: &str) -> Option<&str> {
    let is_text = |name: &str| {
        std::path::Path::new(name).extension().is_some_and(|e| {
            ["nfo", "txt", "diz"]
                .iter()
                .any(|t| e.eq_ignore_ascii_case(t))
        })
    };
    subject
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::trim)
        .chain(subject.split_whitespace())
        .find(|name| is_text(name))
}

/// The part of a name that the files of one release have in common.
pub(crate) fn release_stem(name: &str) -> &str {
    let mut stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    if let Some((base, last)) = stem.rsplit_once('.') {
        let last = last.to_ascii_lowercase();
        let numbered = |prefix: &str| {
            last.strip_prefix(prefix)
                .is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
        };
        if numbered("part") || numbered("vol") || last == "7z" || last == "tar" {
            stem = base;
        }
    }
    stem
}

/// Whether two subjects announce the same release apart from the file name and the counters.
fn same_announcement(a: &str, b: &str) -> bool {
    let title = |subject: &str| -> String {
        subject
            .split('"')
            .step_by(2)
            .flat_map(str::chars)
            .filter(|c| c.is_alphabetic())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let title_a = title(a).replace("yenc", "");
    title_a.chars().count() >= 8 && title_a == title(b).replace("yenc", "")
}

/// Text files posted together with an archive, the likeliest first.
pub fn text_files(catalog: &SqliteCatalog, file: FileId) -> Result<Vec<TextFile>, ContractError> {
    let conn = catalog.checkout_reader()?;
    let (name, sender): (Option<String>, Option<String>) = conn
        .query_row(
            "SELECT display_filename,normalized_sender FROM files WHERE file_id=?1",
            [file.get()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(persistence)?
        .ok_or_else(|| ContractError::InvalidQuery(format!("unknown file_id {file}")))?;
    let subject = first_subject(&conn, file)?.unwrap_or_default();
    let stem = name.as_deref().map(|n| release_stem(n).to_lowercase());
    let mut nearby = conn
        .prepare_cached(
            "SELECT file_id FROM files WHERE file_id BETWEEN ?1-?2 AND ?1+?2 AND file_id<>?1
               AND normalized_sender IS ?3 AND content_type='unidentified'
               AND (normalized_subject LIKE '%.nfo%' OR normalized_subject LIKE '%.txt%'
                    OR normalized_subject LIKE '%.diz%')
             ORDER BY abs(file_id-?1) LIMIT 200",
        )
        .map_err(persistence)?;
    let ids = nearby
        .query_map(params![file.get(), NEARBY_IDS, sender], |r| r.get(0))
        .map_err(persistence)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(persistence)?;
    let mut by_name = Vec::new();
    let mut by_subject = Vec::new();
    for id in ids {
        let Some(file_id) = FileId::new(id) else {
            continue;
        };
        let other = first_subject(&conn, file_id)?.unwrap_or_default();
        let Some(name) = text_file_name(&other) else {
            continue;
        };
        let text_stem = release_stem(name).to_lowercase();
        let related = stem.as_deref().is_some_and(|stem| {
            stem.len().min(text_stem.len()) >= 4
                && (stem.starts_with(&text_stem) || text_stem.starts_with(stem))
        });
        let found = TextFile {
            file_id,
            name: name.to_owned(),
        };
        if related {
            by_name.push(found);
        } else if same_announcement(&subject, &other) {
            by_subject.push(found);
        }
    }
    by_name.append(&mut by_subject);
    by_name.truncate(MAX_TEXT_FILES);
    Ok(by_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_support::{count, unique_temp_dir};

    fn catalog(label: &str) -> SqliteCatalog {
        SqliteCatalog::open(&unique_temp_dir(label).join("catalog")).unwrap()
    }

    fn file(cat: &SqliteCatalog, id: i64, name: Option<&str>, subject: &str) -> FileId {
        cat.lock()
            .unwrap()
            .conn
            .execute_batch(&format!(
                "INSERT INTO files(file_id,content_type,display_filename,normalized_subject,normalized_sender,completeness,availability,created_revision)
                 VALUES({id},'{kind}',{name},lower('{subject}'),'poster','unknown','unknown',1);
                 INSERT INTO articles(article_id,message_id,raw_subject) VALUES({id},'<{id}@x>','{subject}');
                 INSERT INTO file_segments(file_id,article_id,part_number,variant_id,range_start,range_end) VALUES({id},{id},1,1,0,0);",
                kind = if name.is_some_and(|n| !n.ends_with(".nfo") && !n.ends_with(".txt")) { "archives" } else { "unidentified" },
                name = name.map_or("NULL".into(), |n| format!("'{n}'")),
            ))
            .unwrap();
        FileId::new(id).unwrap()
    }

    fn values(cat: &SqliteCatalog, id: FileId) -> Vec<(String, PasswordSource)> {
        list(cat, id)
            .unwrap()
            .passwords
            .into_iter()
            .map(|p| (p.value, p.source))
            .collect()
    }

    #[test]
    fn reads_the_password_in_an_nzb_name() {
        for (name, expected) in [
            ("Some.Release{{s3cret!}}.nzb", Some("s3cret!")),
            ("Some.Release {{two words}} (2).NZB", Some("two words")),
            ("Some.Release{{a{{b}}.nzb", Some("a{{b")),
            ("Some.Release.nzb", None),
            ("Some.Release{{}}.nzb", None),
            ("Some.Release{{open.nzb", None),
            ("{{early}}.Some.Release.nzb", None),
        ] {
            assert_eq!(from_nzb_name(name).as_deref(), expected, "{name}");
        }
    }

    #[test]
    fn reads_subject_patterns_and_ignores_look_alikes() {
        for (subject, expected) in [
            (
                r#"Release {{s3cret}} [01/20] - "a.rar" yEnc (1/9)"#,
                &["s3cret"][..],
            ),
            (
                r#"Release password: s3cret "a.rar" yEnc (1/9)"#,
                &["s3cret"],
            ),
            (r#"[pw: s3]cret] "a.rar" yEnc"#, &["s3"]),
            (r#"(PW=s3cret) "a.rar" yEnc"#, &["s3cret"]),
            (r#"pass="two words" a.rar"#, &["two words"]),
            ("Passwort: straße a.rar", &["straße"]),
            ("password:one pw:two password:one", &["one", "two"]),
            ("bypass: north compass=1 password protected a.rar", &[]),
            ("Password: none a.rar", &[]),
            ("password: see nfo a.rar", &[]),
            ("password: yEnc (1/3)", &[]),
            ("password:", &[]),
            ("The.Password.Is.Fun.2026.rar yEnc (1/3)", &[]),
            ("{{}} {{", &[]),
        ] {
            assert_eq!(from_text(subject), expected, "{subject}");
        }
        assert!(from_text(&format!("pw: {}", "x".repeat(257))).is_empty());
        let many: String = (0..50).map(|i| format!("pw: {i}\n")).collect();
        assert_eq!(from_text(&many).len(), MAX_FOUND);
    }

    #[test]
    fn reads_text_files_in_both_encodings() {
        assert_eq!(
            from_text_file("░▒▓\r\n Password.......: s3cret\r\n".as_bytes()),
            ["s3cret"]
        );
        assert_eq!(from_text_file(b"Passwort : stra\xdfe\r\n"), ["straße"]);
        let mut cut = b"pw: s3cret\n".to_vec();
        cut.resize(MAX_TEXT_BYTES - 1, b' ');
        cut.extend("ß".as_bytes());
        assert_eq!(from_text_file(&cut), ["s3cret"]);
    }

    #[test]
    fn shares_passwords_within_a_set_and_removes_them_everywhere() {
        let cat = catalog("passwords_set");
        let a = file(
            &cat,
            1,
            Some("a.part1.rar"),
            "Release pw: fromsubject a.part1.rar",
        );
        let b = file(&cat, 2, Some("a.part2.rar"), "a.part2.rar");
        let other = file(&cat, 3, Some("b.rar"), "b.rar");
        cat.lock().unwrap().conn.execute_batch(
            "INSERT INTO sets(set_id,content_type,created_revision) VALUES(1,'archives',1);
             INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,1,1,'inferred'),(1,2,2,'inferred');",
        ).unwrap();
        let typed = |id| add(&cat, id, &[" s3cret ".into()], PasswordSource::User, None);
        typed(a).unwrap();
        typed(b).unwrap();
        typed(other).unwrap();
        assert_eq!(count(&cat, "SELECT count(*) FROM archive_passwords"), 2);
        assert_eq!(
            values(&cat, a),
            [
                ("s3cret".into(), PasswordSource::User),
                ("fromsubject".into(), PasswordSource::Subject)
            ]
        );
        assert_eq!(values(&cat, b), [("s3cret".into(), PasswordSource::User)]);
        let id = list(&cat, b).unwrap().passwords[0].password_id.unwrap();
        assert!(
            !remove(&cat, other, id).unwrap(),
            "not a password of that file"
        );
        assert!(remove(&cat, b, id).unwrap());
        assert_eq!(values(&cat, a).len(), 1);
        assert_eq!(values(&cat, other).len(), 1);
        for bad in ["", "  ", "two\nlines"] {
            assert!(add(&cat, a, &[bad.into()], PasswordSource::User, None).is_err());
        }
    }

    #[test]
    fn passwords_go_with_their_files() {
        let cat = catalog("passwords_cascade");
        let a = file(&cat, 1, Some("a.rar"), "a.rar");
        file(&cat, 2, Some("b.rar"), "b.rar");
        add(&cat, a, &["one".into()], PasswordSource::User, None).unwrap();
        store(
            &cat.lock().unwrap().conn,
            "both",
            PasswordSource::Nzb,
            None,
            &[1, 2],
        )
        .unwrap();
        cat.lock()
            .unwrap()
            .conn
            .execute_batch(
                "DELETE FROM file_segments WHERE file_id=1; DELETE FROM files WHERE file_id=1;",
            )
            .unwrap();
        assert_eq!(count(&cat, "SELECT count(*) FROM archive_passwords"), 1);
    }

    #[test]
    fn a_debug_print_does_not_show_the_value() {
        let password = ArchivePassword {
            password_id: Some(1),
            value: "s3cret".into(),
            source: PasswordSource::User,
            source_name: None,
        };
        assert!(!format!("{password:?}").contains("s3cret"));
    }

    #[test]
    fn shares_passwords_between_the_volumes_of_an_ungrouped_archive() {
        let cat = catalog("passwords_volumes");
        let post = |id, name: &str| file(&cat, id, Some(name), name);
        let [first, second] = [(1, "Show.S01.part1.rar"), (2, "Show.S01.part02.RAR")]
            .map(|(id, name)| post(id, name));
        let old = [(3, "Old.rar"), (4, "Old.r00"), (5, "Old.s01")].map(|(id, name)| post(id, name));
        let split = [(30, "Cut.7z.001"), (31, "Cut.7Z.002"), (32, "Cut.7z.1000")]
            .map(|(id, name)| post(id, name));
        let zip = [(33, "Cut.zip.001"), (34, "Cut.zip.002")].map(|(id, name)| post(id, name));
        let others = [
            (40, "Cut.7z"),
            (41, "Cut.zip"),
            (42, "Cut.7z.01"),
            (43, "Cut.S02.7z.001"),
            (10, "Show.S01.rar"),
            (11, "Show.S01.part1.zip"),
            (12, "Show.S01.E02.part1.rar"),
            (13, "Show.S010.part1.rar"),
            (14, "Old.jpg.rar"),
            (15, "Old.par2"),
        ]
        .map(|(id, name)| post(id, name));
        let stranger = post(20, "Show.S01.part3.rar");
        let nameless = [
            post(21, "Show.S01.part4.rar"),
            post(22, "Show.S01.part5.rar"),
        ];
        cat.lock()
            .unwrap()
            .conn
            .execute_batch(
                "UPDATE files SET normalized_sender='someone else' WHERE file_id=20;
                 UPDATE files SET normalized_sender=NULL WHERE file_id IN (21,22);",
            )
            .unwrap();
        let find = |id, value: &str| {
            add(&cat, id, &[value.into()], PasswordSource::TextFile, None).unwrap()
        };
        find(first, "new style");
        find(old[1], "old style");
        find(split[1], "split 7z");
        find(zip[0], "split zip");
        find(nameless[0], "unknown sender");
        let has = |id, value: &str| values(&cat, id) == [(value.into(), PasswordSource::TextFile)];
        assert!(has(second, "new style"));
        assert!(old.iter().all(|&id| has(id, "old style")));
        assert!(split.iter().all(|&id| has(id, "split 7z")));
        assert!(zip.iter().all(|&id| has(id, "split zip")));
        assert!(others.iter().all(|&id| values(&cat, id).is_empty()));
        assert!(values(&cat, stranger).is_empty() && values(&cat, nameless[1]).is_empty());
        // An export of both volumes carries it, and a volume that is found later shows it too.
        let both = shared(&cat.lock().unwrap().conn, &[1, 2]).unwrap();
        assert_eq!(both.as_deref(), Some("new style"));
        assert!(has(post(6, "Show.S01.part03.rar"), "new style"));
        let id = list(&cat, second).unwrap().passwords[0]
            .password_id
            .unwrap();
        assert!(remove(&cat, second, id).unwrap());
        assert!(values(&cat, first).is_empty());
    }

    #[test]
    fn finds_text_files_of_the_same_post_only() {
        let cat = catalog("passwords_text_files");
        let target = file(
            &cat,
            100,
            Some("My.Show.part01.rar"),
            r#"My Great Show [02/20] - "My.Show.part01.rar" yEnc (1/9)"#,
        );
        file(
            &cat,
            99,
            Some("readme.txt"),
            r#"My Great Show [01/20] - "readme.txt" yEnc (1/1)"#,
        );
        // Stored by a version that left such files without a name.
        file(&cat, 120, None, r#"[20/20] - "my.show.nfo" yEnc (1/1)"#);
        file(
            &cat,
            101,
            Some("other.nfo"),
            r#"Another Release Here - "other.nfo" yEnc (1/1)"#,
        );
        file(&cat, 5_000, None, r#""my.show.nfo" yEnc (1/1)"#);
        let names: Vec<_> = text_files(&cat, target)
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(names, ["my.show.nfo", "readme.txt"]);
    }
}
