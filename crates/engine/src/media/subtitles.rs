//! Subtitle files posted beside a video, and WebVTT text (`MRC-020`).

use crate::catalog::SqliteCatalog;
use bindiggity_contracts::{ContractError, FileId};
use rusqlite::OptionalExtension;
use std::fmt::Write;

/// Larger files are not subtitles.
pub const MAX_SUBTITLE_FILE_BYTES: u64 = 2 * 1024 * 1024;
const EXTENSIONS: [&str; 4] = ["srt", "ass", "ssa", "vtt"];
/// A poster sends the files of one upload shortly after each other. The search follows the
/// newsgroup's date index and looks at this many posts at most in each direction, so that it stays
/// fast in the largest newsgroups.
const POSTED_WITHIN_SECS: i64 = 6 * 60 * 60;
const MAX_POSTS_READ: i64 = 5_000;
const MAX_NEWSGROUPS: i64 = 8;
const MAX_FOUND: usize = 20;
const MAX_TAG_CHARS: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubtitleFile {
    pub file_id: FileId,
    pub name: String,
    pub language: Option<String>,
    pub forced: bool,
}

/// Untrusted text from a container or a file name, short enough for a menu.
pub fn clean_tag(text: &str) -> Option<String> {
    let text: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        // Direction marks could make one entry look like another.
        .filter(|c| !c.is_control() && !matches!(c, '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(MAX_TAG_CHARS)
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// A language code such as `en`, `eng` or `pt-BR`. "Undetermined" is none.
pub fn clean_language(code: &str) -> Option<String> {
    let mut parts = code.split('-');
    let main = parts.next()?;
    let valid = (2..=3).contains(&main.len())
        && main.bytes().all(|b| b.is_ascii_alphabetic())
        && code.len() <= 16
        && parts.all(|part| {
            (2..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
        });
    (valid && !main.eq_ignore_ascii_case("und")).then(|| code.to_owned())
}

/// Reads `movie.en.forced.srt` for the video `movie.mkv`. `None` when it is not a subtitle of it.
fn beside(video: &str, name: &str) -> Option<(Option<String>, bool)> {
    let stem = video.rsplit_once('.').map_or(video, |(stem, _)| stem);
    if stem.is_empty() || !name.get(..stem.len())?.eq_ignore_ascii_case(stem) {
        return None;
    }
    let mut marks = name[stem.len()..].strip_prefix('.')?.split('.');
    let extension = marks.next_back()?;
    if !EXTENSIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(extension))
    {
        return None;
    }
    let marks: Vec<_> = marks.collect();
    let forced = marks.iter().any(|mark| mark.eq_ignore_ascii_case("forced"));
    let language = marks
        .iter()
        // Marks for the hard of hearing, not languages.
        .filter(|mark| !mark.eq_ignore_ascii_case("sdh") && !mark.eq_ignore_ascii_case("cc"))
        .find_map(|mark| clean_language(mark));
    Some((language, forced))
}

impl SqliteCatalog {
    /// Subtitle files by the same sender in the same newsgroup, posted about when the video was,
    /// whose names begin with the video's name.
    pub fn subtitle_files(&self, video: FileId) -> Result<Vec<SubtitleFile>, ContractError> {
        let failed = |e: rusqlite::Error| ContractError::Persistence(e.to_string());
        self.with_reader(|db| {
            let Some((video_name, sender)) = db
                .query_row(
                    "SELECT display_filename,normalized_sender FROM files WHERE file_id=?",
                    [video.get()],
                    |r| {
                        Ok((
                            r.get::<_, Option<String>>(0)?,
                            r.get::<_, Option<String>>(1)?,
                        ))
                    },
                )
                .optional()
                .map_err(failed)?
            else {
                return Ok(Vec::new());
            };
            let Some(video_name) = video_name else {
                return Ok(Vec::new());
            };
            let mut groups = db
                .prepare_cached(
                    "SELECT group_id,post_date_utc FROM file_groups
                     WHERE file_id=? AND post_date_utc IS NOT NULL LIMIT ?",
                )
                .map_err(failed)?;
            let groups: Vec<(i64, i64)> = groups
                .query_map([video.get(), MAX_NEWSGROUPS], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .and_then(Iterator::collect)
                .map_err(failed)?;
            // 3 is `unidentified`, the kind of every file that is no picture, video or archive.
            let mut near = db
                .prepare_cached(
                    "SELECT f.file_id,f.display_filename FROM (
                         SELECT file_id FROM (SELECT file_id FROM file_groups
                             WHERE group_id=?1 AND kind=3 AND post_date_utc BETWEEN ?2-?3 AND ?2
                             ORDER BY post_date_utc DESC LIMIT ?4)
                         UNION SELECT file_id FROM (SELECT file_id FROM file_groups
                             WHERE group_id=?1 AND kind=3 AND post_date_utc BETWEEN ?2 AND ?2+?3
                             ORDER BY post_date_utc LIMIT ?4)) n
                     CROSS JOIN files f ON f.file_id=n.file_id
                     WHERE f.display_filename IS NOT NULL AND f.normalized_sender IS ?5
                       AND coalesce(f.known_bytes,0)<=?6
                     ORDER BY f.display_filename,f.file_id",
                )
                .map_err(failed)?;
            let mut found: Vec<SubtitleFile> = Vec::new();
            for (group, posted) in groups {
                let rows = near
                    .query_map(
                        rusqlite::params![
                            group,
                            posted,
                            POSTED_WITHIN_SECS,
                            MAX_POSTS_READ,
                            sender,
                            MAX_SUBTITLE_FILE_BYTES as i64
                        ],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                    )
                    .map_err(failed)?;
                for row in rows {
                    let (id, name) = row.map_err(failed)?;
                    if found.len() == MAX_FOUND {
                        return Ok(found);
                    }
                    // The same file may have been posted to several newsgroups, or twice.
                    if let Some((language, forced)) = beside(&video_name, &name)
                        && !found
                            .iter()
                            .any(|f| f.file_id.get() == id || f.name == name)
                    {
                        found.push(SubtitleFile {
                            file_id: FileId(id),
                            name,
                            language,
                            forced,
                        });
                    }
                }
            }
            Ok(found)
        })
    }
}

/// Subtitle files are UTF-8, UTF-16 with a mark, or else the usual Western encoding.
pub fn to_utf8(bytes: &[u8]) -> Vec<u8> {
    let text = if std::str::from_utf8(bytes).is_ok() {
        encoding_rs::UTF_8.decode(bytes).0
    } else {
        encoding_rs::WINDOWS_1252.decode(bytes).0
    };
    text.into_owned().into_bytes()
}

/// `hh:mm:ss.mmm`, where the hours may be absent.
fn parse_time(text: &str) -> Option<u64> {
    let (clock, ms) = text.trim().split_once('.')?;
    let mut seconds = 0u64;
    for part in clock.split(':') {
        seconds = seconds.checked_mul(60)?.checked_add(part.parse().ok()?)?;
    }
    seconds.checked_mul(1000)?.checked_add(ms.parse().ok()?)
}

/// Moves the cues of a WebVTT file so that `start_ms` becomes zero. Cues that ended are left out.
pub fn shifted(vtt: &str, start_ms: u64) -> String {
    let mut out = String::with_capacity(vtt.len());
    let clock = |ms: u64| {
        format!(
            "{:02}:{:02}:{:02}.{:03}",
            ms / 3_600_000,
            ms / 60_000 % 60,
            ms / 1000 % 60,
            ms % 1000
        )
    };
    for block in vtt.split("\n\n") {
        let block = block.trim_matches('\n');
        if block.is_empty() {
            continue;
        }
        let timing = block.lines().find_map(|line| {
            let (from, rest) = line.split_once(" --> ")?;
            let (to, settings) = match rest.split_once(' ') {
                Some((to, settings)) => (to, Some(settings)),
                None => (rest, None),
            };
            Some((line, parse_time(from)?, parse_time(to)?, settings))
        });
        let Some((line, from, to, settings)) = timing else {
            let _ = write!(out, "{block}\n\n");
            continue;
        };
        if to <= start_ms {
            continue;
        }
        let mut moved = format!(
            "{} --> {}",
            clock(from.saturating_sub(start_ms)),
            clock(to - start_ms)
        );
        if let Some(settings) = settings {
            moved.push(' ');
            moved.push_str(settings);
        }
        let _ = write!(out, "{}\n\n", block.replacen(line, &moved, 1));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::IngestRecord;
    use bindiggity_contracts::{ContentType, EpochId};

    #[test]
    fn cues_move_with_the_start_of_the_stream() {
        let vtt = "WEBVTT\n\n00:01.000 --> 00:02.000\nGone\n\n00:09.500 --> 00:12.000 line:10%\nStill here\nin two lines\n\n01:00:00.250 --> 01:00:01.000\nLate --> text\n\n";
        assert_eq!(
            shifted(vtt, 10_000),
            "WEBVTT\n\n00:00:00.000 --> 00:00:02.000 line:10%\nStill here\nin two lines\n\n00:59:50.250 --> 00:59:51.000\nLate --> text\n\n"
        );
        assert!(shifted(vtt, 0).contains("00:00:01.000 --> 00:00:02.000\nGone"));
        assert_eq!(
            shifted("WEBVTT\n\nx:y --> z\nodd", 5),
            "WEBVTT\n\nx:y --> z\nodd\n\n"
        );
    }

    #[test]
    fn names_tell_language_and_kind() {
        let read = |name| beside("Holiday.2026.mkv", name);
        assert_eq!(read("Holiday.2026.srt"), Some((None, false)));
        assert_eq!(
            read("holiday.2026.en.SRT"),
            Some((Some("en".into()), false))
        );
        assert_eq!(
            read("Holiday.2026.sdh.pt-BR.forced.ass"),
            Some((Some("pt-BR".into()), true))
        );
        for other in [
            "Holiday.2027.srt",
            "Holiday.2026.nfo",
            "Holiday.2026",
            "é",
            "srt",
        ] {
            assert_eq!(read(other), None, "{other}");
        }
    }

    #[test]
    fn tags_are_short_plain_text() {
        assert_eq!(
            clean_tag(" Full\n\u{202e}\u{7} text "),
            Some("Full  text".into())
        );
        assert_eq!(clean_tag("\u{0}\n"), None);
        assert_eq!(
            clean_tag(&"é".repeat(500)).unwrap().chars().count(),
            MAX_TAG_CHARS
        );
        assert_eq!(clean_language("eng"), Some("eng".into()));
        for bad in ["und", "", "<b>", "english", "en-"] {
            assert_eq!(clean_language(bad), None, "{bad}");
        }
    }

    #[test]
    fn text_becomes_utf8() {
        assert_eq!(to_utf8("Straße".as_bytes()), "Straße".as_bytes());
        assert_eq!(to_utf8(b"Stra\xdfe"), "Straße".as_bytes());
        assert_eq!(to_utf8(b"\xff\xfeh\0i\0"), b"hi");
        assert_eq!(to_utf8(b"\xef\xbb\xbfhi"), b"hi");
    }

    #[test]
    fn subtitle_files_of_the_same_upload_are_found() {
        let dir = std::env::temp_dir().join(format!("bindiggity_subs_{}", uuid::Uuid::new_v4()));
        let catalog = SqliteCatalog::open(&dir).unwrap();
        let (_, _, epoch) = catalog
            .ensure_provider_group_epoch("p", "news.example", 563, "alt.test")
            .unwrap();
        let hour = 3600;
        let posted = 1_700_000_000;
        let rows: Vec<_> = [
            ("trip.mkv", "a", posted, 9),
            ("trip.en.srt", "a", posted + 60, 9),
            ("trip.srt", "a", posted - 60, 9),
            ("trip.de.srt", "b", posted, 9),
            ("trip.fr.srt", "a", posted + 7 * hour, 9),
            ("trip.nl.srt", "a", posted, 3 * 1024 * 1024),
            ("other.srt", "a", posted, 9),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (name, sender, date, bytes))| {
            record(epoch, i as i64 + 1, name, sender, date, bytes)
        })
        .collect();
        catalog.ingest_batch(&rows).unwrap();
        let found: Vec<_> = catalog
            .subtitle_files(FileId(1))
            .unwrap()
            .into_iter()
            .map(|file| (file.name, file.language))
            .collect();
        assert_eq!(
            found,
            [
                ("trip.en.srt".to_owned(), Some("en".to_owned())),
                ("trip.srt".to_owned(), None)
            ]
        );
        drop(catalog);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn record(
        epoch: EpochId,
        n: i64,
        name: &str,
        sender: &str,
        date: i64,
        bytes: i64,
    ) -> IngestRecord {
        IngestRecord {
            message_id: Some(format!("<{n}@test.invalid>")),
            subject: format!("\"{name}\" yEnc (1/1)"),
            sender: Some(sender.into()),
            post_date_utc: Some(date),
            declared_bytes: Some(bytes),
            epoch_id: epoch,
            article_number: n,
            observed_at_utc: date,
            file_id: FileId(n),
            filename: Some(name.into()),
            content_type: if name.ends_with("mkv") {
                ContentType::Videos
            } else {
                ContentType::Unidentified
            },
            known_bytes: Some(bytes),
            part_number: 1,
            range_start: 0,
            range_end: bytes - 1,
        }
    }
}
