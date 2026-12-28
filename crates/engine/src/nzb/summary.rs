//! What the start of an NZB says about it. Most NZB files fit into one article, but a large one is
//! only known up to where its first article ends, so nothing here needs the end.

use super::{attr, attributes, decode_document, unescape_xml};
use crate::grouping::subject_title;
use crate::jobs::crawl::parse_binary_subject;
use crate::unscramble::names::{clean_name, is_scrambled, stem};
use quick_xml::{Reader, events::Event};
use std::borrow::Cow;

/// The name of the first element comes after a declaration, a DOCTYPE and maybe a comment.
const MAX_BEFORE_ROOT: usize = 4096;
/// Enough to see what the files have in common.
const SUBJECTS: usize = 60;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct NzbSummary {
    /// From the NZB's own head, or else what the files that it lists are called.
    pub title: Option<String>,
    pub category: Option<String>,
    pub has_password: bool,
    /// How many files it lists, and their size. `None` when its end was not there to read.
    pub files: Option<u64>,
    pub bytes: Option<u64>,
}

/// Whether this is the start of an NZB document, whatever it is called.
pub fn is_nzb(start: &[u8]) -> bool {
    let text = decode_start(&start[..start.len().min(MAX_BEFORE_ROOT)]);
    let text = text.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
    let lower = text.to_ascii_lowercase();
    lower.starts_with('<')
        && lower.match_indices("<nzb").any(|(at, name)| {
            (lower[at + name.len()..].chars().next())
                .is_some_and(|next| next.is_whitespace() || next == '>')
        })
}

/// A cut in the middle of a character does not make the text one of another encoding.
fn decode_start(bytes: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Err(err) if err.error_len().is_none() && err.valid_up_to() > 0 => {
            decode_document(&bytes[..err.valid_up_to()])
        }
        _ => decode_document(bytes),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Meta {
    Title,
    Category,
    Password,
}

fn meta_of(name: &str) -> Option<Meta> {
    match name.trim().to_ascii_lowercase().as_str() {
        "title" | "name" => Some(Meta::Title),
        "category" => Some(Meta::Category),
        "password" => Some(Meta::Password),
        _ => None,
    }
}

/// The text that most of `names` agree on. One name of many says nothing about all of them.
fn agreed(names: impl Iterator<Item = String>, files: usize) -> Option<String> {
    let mut votes: Vec<(String, usize)> = Vec::new();
    for name in names {
        match votes.iter_mut().find(|(known, _)| *known == name) {
            Some((_, count)) => *count += 1,
            None => votes.push((name, 1)),
        }
    }
    // The first of several with as many votes.
    let (name, count) = votes.into_iter().rev().max_by_key(|(_, count)| *count)?;
    (count > 1 || files == 1).then_some(name)
}

fn title_of(subjects: &[String]) -> Option<String> {
    let names: Vec<_> = subjects
        .iter()
        .map(|subject| (subject, parse_binary_subject(subject).filename))
        .collect();
    let telling = |name: &str| clean_name(name).filter(|name| !is_scrambled(name));
    let from_files = (names.iter()).filter_map(|(_, file)| telling(stem(file.as_deref()?)));
    agreed(from_files, subjects.len()).or_else(|| {
        let from_subjects = names.iter().filter_map(|(subject, file)| {
            telling(&subject_title(
                Some(&subject.to_lowercase()),
                file.as_deref(),
            )?)
        });
        agreed(from_subjects, subjects.len())
    })
}

/// Reads as much as there is. `whole` tells whether that is all of the document.
pub fn summarize(bytes: &[u8], whole: bool) -> NzbSummary {
    let document = decode_start(bytes);
    let mut reader = Reader::from_str(&document);
    reader.config_mut().allow_dangling_amp = true;
    let mut found = NzbSummary::default();
    let mut subjects = Vec::new();
    let (mut files, mut size, mut ended) = (0u64, 0u64, false);
    let mut meta: Option<(Meta, String)> = None;
    // What follows a fault is not read, and what came before it still counts.
    while let Ok(event) = reader.read_event() {
        match event {
            Event::Start(e) | Event::Empty(e) => {
                meta = None;
                let attrs = attributes(&e).unwrap_or_default();
                match e.local_name().as_ref() {
                    "meta" if files == 0 => {
                        meta = attr(&attrs, b"type")
                            .and_then(meta_of)
                            .map(|kind| (kind, String::new()));
                    }
                    "file" => {
                        files += 1;
                        if let Some(subject) = attr(&attrs, b"subject")
                            && subjects.len() < SUBJECTS
                        {
                            subjects.push(subject.trim().to_owned());
                        }
                    }
                    "segment" => {
                        let bytes = attr(&attrs, b"bytes").and_then(|n| n.trim().parse().ok());
                        size = size.saturating_add(bytes.unwrap_or(0));
                    }
                    _ => {}
                }
            }
            Event::Text(t) => {
                if let Some((_, text)) = &mut meta {
                    text.push_str(&unescape_xml(t.as_ref()).unwrap_or_default());
                }
            }
            Event::GeneralRef(name) => {
                if let Some((_, text)) = &mut meta {
                    text.push_str(&unescape_xml(&format!("&{};", &*name)).unwrap_or_default());
                }
            }
            Event::CData(t) => {
                if let Some((_, text)) = &mut meta {
                    text.push_str(t.as_ref());
                }
            }
            Event::End(e) => {
                if let Some((kind, text)) = meta.take() {
                    match kind {
                        Meta::Password => found.has_password |= !text.trim().is_empty(),
                        Meta::Title if found.title.is_none() => found.title = clean_name(&text),
                        Meta::Category if found.category.is_none() => {
                            found.category = clean_name(&text);
                        }
                        _ => {}
                    }
                }
                ended |= e.local_name().as_ref() == "nzb";
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if found.title.as_deref().is_none_or(is_scrambled) {
        found.title = title_of(&subjects);
    }
    if whole && ended {
        (found.files, found.bytes) = (Some(files), (size > 0).then_some(size));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nzb(head: &str, subjects: &[&str]) -> String {
        let files: String = subjects
            .iter()
            .map(|subject| {
                format!(
                    "<file poster=\"a\" date=\"1\" subject=\"{}\"><groups><group>alt.test</group></groups>\
                     <segments><segment bytes=\"1000\" number=\"1\">a@b</segment></segments></file>",
                    subject.replace('"', "&quot;")
                )
            })
            .collect();
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE nzb PUBLIC \"-//newzBin//DTD NZB 1.1//EN\" \"x\">\n\
             <nzb xmlns=\"http://www.newzbin.com/DTD/2003/nzb\">{head}{files}</nzb>"
        )
    }

    #[test]
    fn an_nzb_is_known_by_how_it_begins() {
        assert!(is_nzb(nzb("", &[]).as_bytes()));
        assert!(is_nzb(b"\xef\xbb\xbf  <nzb>"));
        assert!(!is_nzb(b"<html><body>&lt;nzb></body>"));
        assert!(!is_nzb(b"<nzbx>"));
        assert!(!is_nzb(b"see <nzb> for this"));
        assert!(!is_nzb(b"Rar!\x1a\x07\x00"));
        assert!(!is_nzb(b""));
    }

    #[test]
    fn its_own_title_comes_first() {
        let head = "<head><meta type=\"title\">Harbour &amp; Walk</meta><meta type=\"password\">x</meta>\
                    <meta type=\"category\">Travel</meta></head>";
        let found = summarize(nzb(head, &["\"other.rar\" yEnc (1/1)"]).as_bytes(), true);
        assert_eq!(found.title.as_deref(), Some("Harbour & Walk"));
        assert_eq!(found.category.as_deref(), Some("Travel"));
        assert!(found.has_password);
        assert_eq!((found.files, found.bytes), (Some(1), Some(1000)));
    }

    #[test]
    fn else_the_files_that_it_lists_name_it() {
        let title = |subjects: &[&str]| summarize(nzb("", subjects).as_bytes(), true).title;
        assert_eq!(
            title(&[
                "[1/3] - \"harbour.walk.part1.rar\" yEnc (1/5)",
                "[2/3] - \"harbour.walk.part2.rar\" yEnc (1/5)",
                "[3/3] - \"harbour.walk.vol00+1.par2\" yEnc (1/1)",
            ])
            .as_deref(),
            Some("harbour.walk")
        );
        // Random filenames, but the subjects say what it is.
        assert_eq!(
            title(&[
                "Harbour Walk 2026 [1/2] - \"3f2a9c0b7de14f6a8b1c2d3e4f5a6b7c.rar\" yEnc (1/5)",
                "Harbour Walk 2026 [2/2] - \"9d2a9c0b7de14f6a8b1c2d3e4f5a6b7c.rar\" yEnc (1/5)",
            ])
            .as_deref(),
            Some("harbour walk 2026")
        );
        assert_eq!(
            title(&[
                "3f2a9c0b7de14f6a8b1c2d3e4f5a6b7c",
                "9d2a9c0b7de14f6a8b1c2d3e4f5a6b7c"
            ]),
            None
        );
        // Names that differ say nothing about the whole.
        assert_eq!(
            title(&["\"dawn.jpg\" yEnc (1/1)", "\"dusk.jpg\" yEnc (1/1)"]),
            None
        );
    }

    #[test]
    fn the_start_of_a_large_one_is_enough() {
        let text = nzb(
            "<head><meta type=\"name\">Köln at dawn</meta></head>",
            &["\"a.rar\" yEnc (1/1)"; 40],
        );
        let found = summarize(&text.as_bytes()[..text.len() / 2], false);
        assert_eq!(found.title.as_deref(), Some("Köln at dawn"));
        assert_eq!((found.files, found.bytes), (None, None));
        // Cut inside a character.
        let cut = text.find("ö").unwrap() + 1;
        assert!(is_nzb(&text.as_bytes()[..cut]));
        assert_eq!(summarize(&text.as_bytes()[..cut], false).title, None);
    }
}
