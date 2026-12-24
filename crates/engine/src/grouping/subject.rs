//! Reads what a subject says besides the filename, its counters and its size.

/// A subject without the parts that differ from file to file of one post.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct SubjectParts {
    /// The rest of the subject. Empty if it only named the file.
    pub title: String,
    pub names_file: bool,
    /// The last `3/12` or `3 of 12`: the file's place and the number of files. An earlier one
    /// counts something larger, such as the parts of a series.
    pub counter: Option<(String, String)>,
}

const SEPARATORS: &[char] = &[
    '-', '\u{2013}', '\u{2014}', ':', ',', ';', '.', '_', '|', '"', '\'', '/', '~', '*', '#', '+',
    '=', '&', '<', '>',
];

/// The first place where `name` stands in `text` as a name of its own.
fn find_name(text: &str, name: &str) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    text.match_indices(name).map(|(at, _)| at).find(|&at| {
        !text[..at]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
            && !text[at + name.len()..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric)
    })
}

/// Length, index and total of a counter at the start of `text`, such as `[3/12]` or `3 of 12`.
fn counter(text: &str) -> Option<(usize, &str, &str)> {
    let close = match text.as_bytes().first()? {
        b'[' => Some(']'),
        b'(' => Some(')'),
        _ => None,
    };
    let number = |from: &str| {
        let rest = from.trim_start_matches(' ');
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        (end > 0).then_some((from.len() - rest.len(), end))
    };
    let mut at = usize::from(close.is_some());
    let (skip, len) = number(&text[at..])?;
    let index = &text[at + skip..at + skip + len];
    at += skip + len;
    let gap = &text[at..];
    let word = gap.trim_start_matches(' ');
    let joint = ["/", "of "].into_iter().find(|j| {
        word.get(..j.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(j))
    })?;
    // "2of3" is no counter.
    if joint != "/" && gap.len() == word.len() {
        return None;
    }
    at += gap.len() - word.len() + joint.len();
    let (skip, len) = number(&text[at..])?;
    let total = &text[at + skip..at + skip + len];
    at += skip + len;
    let rest = &text[at..];
    if let Some(close) = close {
        let end = rest.trim_start_matches(' ');
        end.strip_prefix(close)?;
        return Some((at + rest.len() - end.len() + 1, index, total));
    }
    // Without brackets it can be a date ("12/25/2019") or a phrase ("24/7").
    let value = |digits: &str| digits.parse::<u64>().unwrap_or(u64::MAX);
    (value(index) <= value(total) && !rest.starts_with(|c: char| c == '/' || c.is_alphanumeric()))
        .then_some((at, index, total))
}

/// Whether every word is a number or a unit of size, as in `734003` or `57.6 KB`.
fn is_size(text: &str) -> bool {
    !text.contains('/')
        && text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .all(|word| {
                let unit = word.trim_start_matches(|c: char| c.is_ascii_digit());
                [
                    "", "b", "k", "kb", "mb", "gb", "kib", "mib", "gib", "bytes", "yenc",
                ]
                .iter()
                .any(|known| unit.eq_ignore_ascii_case(known))
            })
}

pub(super) fn read(subject: &str, filename: Option<&str>) -> SubjectParts {
    let mut parts = SubjectParts::default();
    let mut text = subject.to_owned();
    if let Some(name) = filename.map(str::to_lowercase) {
        // Lowercase text can have another length, so then the text is searched as it is.
        let mut lower = subject.to_lowercase();
        if lower.len() != subject.len() {
            text.clone_from(&lower);
        }
        while let Some(at) = find_name(&lower, &name) {
            let end = at + name.len();
            // What follows the name is often only its size.
            let after = if is_size(&lower[end..]) {
                lower.len()
            } else {
                end
            };
            if !text.is_char_boundary(at) || !text.is_char_boundary(after) {
                text.clone_from(&lower);
            }
            for text in [&mut text, &mut lower] {
                text.replace_range(at..after, " ");
            }
            parts.names_file = true;
        }
    }
    let mut kept = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(next) = rest.chars().next() {
        let starts = !next.is_ascii_digit()
            || !kept.ends_with(|c: char| c.is_alphanumeric() || c == '/' || c == '-');
        if starts && let Some((length, index, total)) = counter(rest) {
            parts.counter = Some((index.to_owned(), total.to_owned()));
            kept.push(' ');
            rest = &rest[length..];
        } else {
            kept.push(next);
            rest = &rest[next.len_utf8()..];
        }
    }
    let words: Vec<_> = kept
        .split_whitespace()
        .filter(|word| !word.eq_ignore_ascii_case("yenc") && !matches!(*word, "\"\"" | "[]" | "()"))
        .collect();
    let title = words.join(" ");
    let title = title.trim_matches(|c: char| c.is_whitespace() || SEPARATORS.contains(&c));
    if title.contains(char::is_alphanumeric) {
        parts.title = title.to_owned();
    }
    parts
}

/// The filename with its numbers and random parts as `#`, so that `IMG_001.jpg` gives `img_#.jpg`.
fn filename_pattern(filename: &str) -> String {
    let name = filename.to_lowercase();
    let mut pattern = String::with_capacity(name.len());
    let mut rest = name.as_str();
    while let Some(first) = rest.chars().next() {
        if !first.is_alphanumeric() {
            pattern.push(first);
            rest = &rest[first.len_utf8()..];
            continue;
        }
        let end = rest
            .find(|c: char| !c.is_alphanumeric())
            .unwrap_or(rest.len());
        let (word, next) = rest.split_at(end);
        let digits = word.bytes().any(|b| b.is_ascii_digit());
        let random = digits
            && word.bytes().all(|b| b.is_ascii_hexdigit())
            // The short middle parts belong to a UUID.
            && (word.len() >= 8 || (word.len() == 4 && pattern.ends_with("#-")));
        if random {
            pattern.push('#');
        } else {
            for c in word.chars() {
                if !c.is_ascii_digit() {
                    pattern.push(c);
                } else if !pattern.ends_with('#') {
                    pattern.push('#');
                }
            }
        }
        rest = next;
    }
    pattern
}

/// What the files of one post have in common in their subjects. Browsing groups by it.
pub fn subject_pattern(subject: Option<&str>, filename: Option<&str>) -> Option<String> {
    let title = subject.map(|s| read(s, filename).title).unwrap_or_default();
    if !title.is_empty() {
        return Some(title);
    }
    filename
        .filter(|name| !name.trim().is_empty())
        .map(filename_pattern)
        .or_else(|| {
            subject
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(subject: &str, filename: &str) -> String {
        read(subject, Some(filename)).title
    }

    #[test]
    fn the_title_leaves_out_what_differs_between_files() {
        for (subject, filename) in [
            ("elegant ladies retro - 1a.jpg", "1a.jpg"),
            ("elegant ladies retro - 1-17.jpg", "1-17.jpg"),
            (
                "elegant ladies retro - 1_e7c26fc7-2182-4a2f-8b3e-f80b91e0ac8a_900x.jpg",
                "1_e7c26fc7-2182-4a2f-8b3e-f80b91e0ac8a_900x.jpg",
            ),
            (r#"elegant ladies retro [03/12] - "beach.jpg""#, "Beach.JPG"),
            (
                r#"[3/12] elegant ladies retro "beach.jpg" 734003"#,
                "beach.jpg",
            ),
            (
                r#"elegant ladies retro "beach.jpg" yenc 57.6 KB"#,
                "beach.jpg",
            ),
            (
                "beach.jpg - elegant ladies retro (file.jpg 3 of 12)",
                "file.jpg",
            ),
        ] {
            let read = title(subject, filename);
            assert!(read.contains("elegant ladies retro"), "{subject}: {read}");
            assert!(
                !read.contains(|c: char| c.is_ascii_digit()),
                "{subject}: {read}"
            );
        }
        assert_eq!(
            title("elegant ladies retro - 1a.jpg", "1a.jpg"),
            "elegant ladies retro"
        );
        // Text with a different length in lower case.
        assert_eq!(title("\u{130}zmir - 1a.jpg", "1a.jpg"), "i\u{307}zmir");
    }

    #[test]
    fn numbers_that_belong_to_the_title_stay() {
        assert_eq!(title(r#""a.jpg" summer 2019"#, "a.jpg"), "summer 2019");
        assert_eq!(title("open 24/7 - a.jpg", "a.jpg"), "open 24/7");
        assert_eq!(
            title("party 12/25/2019 - a.jpg", "a.jpg"),
            "party 12/25/2019"
        );
        // The name is not taken out of a longer word.
        assert_eq!(title("data.jpg album", "a.jpg"), "data.jpg album");
        assert!(!read("data.jpg album", Some("a.jpg")).names_file);
        let trip = read("trip 03 of 12 a.jpg", Some("a.jpg"));
        assert_eq!(trip.counter, Some(("03".into(), "12".into())));
        assert_eq!(trip.title, "trip");
        // The index stands after the name, and the series has a counter of its own.
        let trip = read("(1/3) trip - a.jpg [03/12]", Some("a.jpg"));
        assert_eq!(trip.counter, Some(("03".into(), "12".into())));
        assert_eq!(trip.title, "trip");
    }

    #[test]
    fn a_subject_with_only_a_filename_falls_back_to_the_name() {
        let pattern = |name: &str| subject_pattern(Some(&format!("\"{name}\" yenc")), Some(name));
        assert_eq!(pattern("IMG_001.jpg").as_deref(), Some("img_#.jpg"));
        for name in [
            "1b60e76385b39cbe865cc41e8cb63d5d.jpg",
            "123.jpg",
            "f80b91e0ac8a.jpg",
        ] {
            assert_eq!(pattern(name).as_deref(), Some("#.jpg"));
        }
        assert_eq!(
            pattern("e7c26fc7-2182-4a2f-8b3e-f80b91e0ac8a.jpg").as_deref(),
            Some("#-#-#-#-#.jpg")
        );
        assert_eq!(
            subject_pattern(Some("yEnc [1/2]"), None).as_deref(),
            Some("yEnc [1/2]")
        );
        assert_eq!(subject_pattern(None, None), None);
    }
}
