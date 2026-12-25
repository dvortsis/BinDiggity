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
pub(super) fn is_size(text: &str) -> bool {
    !text.contains('/')
        && text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .all(|word| {
                let unit = word.trim_start_matches(|c: char| c.is_ascii_digit());
                [
                    "", "b", "k", "kb", "mb", "gb", "kib", "mib", "gib", "byte", "bytes", "kbyte",
                    "kbytes", "mbyte", "mbytes", "gbyte", "gbytes", "yenc",
                ]
                .iter()
                .any(|known| unit.eq_ignore_ascii_case(known))
            })
}

/// Stands for the filename while the rest of the subject is read.
const NAME: char = '\u{1}';

/// Drops a word that only introduces the counter after it, as in `trip - file 03 of 12`.
/// Returns whether the word was "file", so that a filename is likely to follow.
fn drop_counter_word(kept: &mut String, bracketed: bool) -> bool {
    let text = kept.trim_end();
    let start = text.rfind(|c: char| !c.is_alphanumeric()).map_or(0, |at| {
        at + text[at..].chars().next().map_or(0, char::len_utf8)
    });
    let is = |known: &&str| text[start..].eq_ignore_ascii_case(known);
    let names_file = is(&"file");
    let introduces = names_file
        || (!bracketed
            && [
                "files", "image", "img", "photo", "pic", "picture", "part", "no", "nr",
            ]
            .iter()
            .any(is));
    if introduces && text[..start].contains(char::is_alphanumeric) {
        kept.truncate(start);
        return names_file;
    }
    false
}

/// The title of a post whose filenames start with it: `artist - album` in `artist - album - 01.jpg`.
fn title_in_name(filename: &str) -> Option<SubjectParts> {
    let stem = filename.rsplit_once('.').map_or(filename, |(stem, _)| stem);
    let (title, rest) = stem.rsplit_once(" - ")?;
    let parts = read(title, None);
    (!parts.title.is_empty() && !rest.trim().is_empty()).then_some(parts)
}

pub(super) fn read(subject: &str, filename: Option<&str>) -> SubjectParts {
    let mut parts = read_outside_name(subject, filename);
    if parts.title.is_empty()
        && parts.names_file
        && let Some(named) = filename.and_then(|name| title_in_name(&name.to_lowercase()))
    {
        parts.title = named.title;
        parts.counter = parts.counter.or(named.counter);
    }
    parts
}

/// Like `read`, but never takes the title out of the filename.
fn read_outside_name(subject: &str, filename: Option<&str>) -> SubjectParts {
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
            if !text.is_char_boundary(at) || !text.is_char_boundary(end) {
                text.clone_from(&lower);
            }
            for text in [&mut text, &mut lower] {
                text.replace_range(at..end, NAME.encode_utf8(&mut [0; 4]));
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
            let name_follows = drop_counter_word(&mut kept, !next.is_ascii_digit());
            kept.push(' ');
            rest = &rest[length..];
            // `trip - file 3 of 5 - on the beach.jpg`: without quotes only the last word of the
            // filename is known, but all of it stands here.
            if name_follows
                && rest.starts_with(" - ")
                && let Some(at) = rest.find(NAME)
            {
                rest = &rest[at..];
            }
        } else {
            kept.push(next);
            rest = &rest[next.len_utf8()..];
        }
    }
    // What follows the name is often only its size.
    if let Some((before, after)) = kept.rsplit_once(NAME)
        && is_size(after)
    {
        kept.truncate(before.len());
    }
    let words: Vec<_> = kept
        .split(|c: char| c.is_whitespace() || c == NAME)
        .filter(|word| {
            !word.eq_ignore_ascii_case("yenc")
                && !matches!(*word, "" | "\"\"" | "[]" | "()" | "[" | "]" | "(" | ")")
        })
        .collect();
    let title = words.join(" ");
    let title = title.trim_matches(|c: char| c.is_whitespace() || SEPARATORS.contains(&c));
    if title.contains(char::is_alphanumeric) {
        parts.title = title.to_owned();
    }
    parts
}

/// The subject without "Re:" and the like, which replies put before it.
fn without_reply_prefix(mut title: &str) -> &str {
    while let Some((prefix, rest)) = title.split_once(':')
        && ["re", "aw", "sv", "antw", "fw", "fwd"]
            .iter()
            .any(|known| prefix.trim().eq_ignore_ascii_case(known))
    {
        title = rest.trim_start();
    }
    title
}

/// The title without a sequence number at its start or end: `beach trip` in `beach trip part 03`
/// and in `03 - beach trip`, and `show s01` in `show s01e05`.
fn without_number(title: &str) -> &str {
    let filler = |c: char| c.is_whitespace() || "()[]{}".contains(c) || SEPARATORS.contains(&c);
    let end = title.trim_end_matches(filler);
    let mut root = end.trim_end_matches(|c: char| c.is_ascii_digit());
    if root.len() < end.len() {
        let word = root
            .rfind(filler)
            .map_or(root, |at| root[at..].trim_start_matches(filler));
        let season = word
            .strip_prefix(['s', 'S'])
            .and_then(|w| w.strip_suffix(['e', 'E']))
            .is_some_and(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit()));
        if season {
            root = &root[..root.len() - 1];
        } else {
            root = root.trim_end_matches(filler);
            let counts = |word: &str| {
                [
                    "part", "pt", "vol", "volume", "no", "nr", "disc", "cd", "file", "page",
                ]
                .iter()
                .any(|known| word.eq_ignore_ascii_case(known))
            };
            if let Some((before, last)) = root.rsplit_once(filler)
                && counts(last)
            {
                root = before;
            }
        }
        return root.trim_matches(filler);
    }
    let start = title.trim_start_matches(filler);
    let rest = start.trim_start_matches(|c: char| c.is_ascii_digit());
    if rest.len() < start.len() && rest.starts_with(filler) {
        return rest.trim_matches(filler);
    }
    title
}

/// The names under which this file can belong with others: what its subject says besides the
/// filename, then the same without a sequence number. If the subject only names the file, they
/// come from the filename. The spelling is kept.
pub fn shared_names(subject: Option<&str>, filename: Option<&str>, is_media: bool) -> Vec<String> {
    let title = subject
        .map(|s| read_outside_name(without_reply_prefix(s), filename).title)
        .filter(|title| !title.is_empty() && !is_size(title))
        .or_else(|| filename.and_then(title_in_name).map(|named| named.title));
    let distinctive = |name: &str| super::distinctive(&super::normalized(name));
    if let Some(title) = title {
        let root = without_number(&title);
        let root = (root != title && distinctive(root)).then(|| root.to_owned());
        return std::iter::once(title).chain(root).collect();
    }
    let Some(stem) = filename.map(crate::passwords::release_stem) else {
        return Vec::new();
    };
    let root = without_number(stem);
    // `beach 01.jpg` and `beach 01.png` are two of a series. The volumes of an archive and the
    // text file beside it have the whole name in common.
    let whole = (root == stem || !is_media).then_some(stem);
    let root = (root != stem).then_some(root);
    whole
        .into_iter()
        .chain(root)
        .filter(|name| distinctive(name))
        .map(str::to_owned)
        .collect()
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
    fn the_title_can_stand_in_the_filename() {
        let name = "Found online - Norman Rockwell - 4pwqa9p.jpg";
        let parts = read(&format!("[02/18] \"{name}\" yenc (1/1)"), Some(name));
        assert_eq!(parts.title, "found online - norman rockwell");
        // The part number is the last counter only when nothing took it out before.
        let parts = read(&format!("[02/18] \"{name}\""), Some(name));
        assert_eq!(parts.counter, Some(("02".into(), "18".into())));
        assert_eq!(title("\"beach-1.jpg\"", "beach-1.jpg"), "");
        assert_eq!(title("trip - \"a - b.jpg\"", "a - b.jpg"), "trip");
    }

    #[test]
    fn sizes_and_words_before_a_counter_are_no_title() {
        let name = "gb crewe station a signal box notice.jpg";
        for size in [
            "723.4 kbytes",
            "(1,2 MBytes)",
            "- 57.6 KB yenc",
            "734003 bytes",
        ] {
            assert_eq!(title(&format!("{name} {size}"), name), "", "{size}");
            assert_eq!(title(&format!("rail - {name} {size} [3/12]"), name), "rail");
        }
        let f104 = "f-104 - file 01 of 64 - tf-104g_2.jpg";
        assert_eq!(title(f104, "tf-104g_2.jpg"), "f-104");
        let apple = "century series f-104 - file 3 of 5 - peeling an apple 104.jpg";
        assert_eq!(title(apple, "104.jpg"), "century series f-104");
        assert_eq!(title("trip 3 of 5 - rome - a.jpg", "a.jpg"), "trip - rome");
        assert_eq!(title("trip file [1/9] a.jpg", "a.jpg"), "trip");
        assert_eq!(title("my photo [1/9] a.jpg", "a.jpg"), "my photo");
        assert_eq!(title("profile 1 of 9 a.jpg", "a.jpg"), "profile");
    }

    #[test]
    fn shared_names_keep_the_spelling_and_leave_out_the_sequence_number() {
        let names = |subject: &str, filename: &str, is_media: bool| {
            shared_names(Some(subject), Some(filename), is_media)
        };
        for (subject, filename, expected) in [
            (
                "Elegant Ladies Retro - 1a.jpg",
                "1a.jpg",
                &["Elegant Ladies Retro"][..],
            ),
            (
                r#"Trip to Rome [03/12] - "beach.jpg""#,
                "beach.jpg",
                &["Trip to Rome"],
            ),
            (
                r#"Re: Trip to Rome "beach.jpg""#,
                "beach.jpg",
                &["Trip to Rome"],
            ),
            (
                r#"Beach Trip part 03 "a.jpg""#,
                "a.jpg",
                &["Beach Trip part 03", "Beach Trip"],
            ),
            (
                r#"03 - Beach Trip "a.jpg""#,
                "a.jpg",
                &["03 - Beach Trip", "Beach Trip"],
            ),
            (
                r#"Beach Trip (3) "a.jpg""#,
                "a.jpg",
                &["Beach Trip (3)", "Beach Trip"],
            ),
            // Without the number nothing is left that could name a folder.
            (r#"F-104 "a.jpg""#, "a.jpg", &["F-104"]),
            (
                r#""Artist - Album - 01.jpg""#,
                "Artist - Album - 01.jpg",
                &["Artist - Album"],
            ),
            (r#""Beach_012.jpg""#, "Beach_012.jpg", &["Beach"]),
            (
                r#""Show S01E05.mkv" 700 MB"#,
                "Show S01E05.mkv",
                &["Show S01"],
            ),
            (r#""IMG_0012.jpg""#, "IMG_0012.jpg", &[]),
        ] {
            assert_eq!(names(subject, filename, true), expected, "{subject}");
        }
        for name in [
            "Holiday.part03.rar",
            "Holiday.r07",
            "Holiday.7z.002",
            "Holiday.vol03+04.par2",
            "Holiday.nfo",
        ] {
            assert_eq!(
                names(&format!("\"{name}\""), name, false),
                ["Holiday"],
                "{name}"
            );
        }
        assert!(shared_names(None, None, true).is_empty());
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
