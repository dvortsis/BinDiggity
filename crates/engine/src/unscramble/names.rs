//! Tells random names from names that say something, and makes a name from what was found.

use super::contents::{Format, Volume};
use crate::jobs::crawl::split_archive;

/// Longer than any useful title, and short enough for every file system.
const MAX_NAME_CHARS: usize = 180;
/// A random name shorter than this can't be told from an abbreviation.
const SHORTEST_RANDOM: usize = 10;

/// A name from a post, fit for a list and for a file system. The post comes from a stranger, so it
/// may hold a path, control characters or marks that turn the direction of the text.
pub fn clean_name(name: &str) -> Option<String> {
    let leaf = name.trim().trim_end_matches(['/', '\\']);
    let leaf = leaf.rsplit(['/', '\\']).next().unwrap_or(leaf);
    let unfit = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
    };
    let name: String = leaf
        .chars()
        .map(|c| if "<>:\"|?*".contains(c) { ' ' } else { c })
        .filter(|&c| !unfit(c))
        .collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = name.chars().take(MAX_NAME_CHARS).collect();
    let name = name.trim_matches(|c: char| c.is_whitespace() || c == '.');
    name.contains(char::is_alphanumeric)
        .then(|| name.to_owned())
}

/// The name without what tells the volumes of an archive or its repair files apart, and without
/// the extension: `trip` for `trip.part03.rar`, `trip.7z.001` and `trip.vol03+04.par2`.
pub(crate) fn stem(name: &str) -> &str {
    if let Some((stem, _)) = split_archive(name) {
        return stem;
    }
    let Some((base, extension)) = name.rsplit_once('.') else {
        return name;
    };
    // `Trip to Oslo. Part one` has no extension.
    if extension.is_empty() || extension.len() > 5 || extension.contains(char::is_whitespace) {
        return name;
    }
    if let Some((stem, last)) = base.rsplit_once('.') {
        let last = last.to_ascii_lowercase();
        let numbered = ["part", "vol"].iter().any(|word| {
            (last.strip_prefix(word)).is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
        });
        if numbered || last == "tar" {
            return stem;
        }
    }
    base
}

/// How much of the text looks like words: runs of letters that can be spoken.
fn letters_in_words(text: &str) -> usize {
    let is_vowel = |c: char| "aeiouyAEIOUY".contains(c);
    let mut words = 0;
    let mut run: Vec<char> = Vec::new();
    let mut end_run = |run: &mut Vec<char>| {
        let mut consonants = 0;
        let mut most = 0;
        for &c in run.iter() {
            consonants = if is_vowel(c) { 0 } else { consonants + 1 };
            most = most.max(consonants);
        }
        if run.len() >= 3 && most < 5 && run.iter().any(|&c| is_vowel(c)) {
            words += run.len();
        }
        run.clear();
    };
    for c in text.chars() {
        let begins_word = c.is_uppercase() && run.last().is_some_and(|last| last.is_lowercase());
        let ends_capitals =
            c.is_lowercase() && run.len() > 1 && run.iter().all(|c| c.is_uppercase());
        if !c.is_alphabetic() || begins_word || ends_capitals {
            end_run(&mut run);
        }
        if c.is_alphabetic() {
            run.push(c);
        }
    }
    end_run(&mut run);
    words
}

/// Whether a name says nothing, because a program made it up to hide what was posted. In doubt it
/// is not, so that a name that somebody chose stays.
pub fn is_scrambled(name: &str) -> bool {
    let stem = stem(name.trim()).trim_matches(|c: char| "[](){}<>\"' ".contains(c));
    if !stem.contains(char::is_alphanumeric) {
        return true;
    }
    // Other scripts have no random names here, and other rules for words.
    if !stem.is_ascii() {
        return false;
    }
    let joined: String = stem.chars().filter(|c| !"-_".contains(*c)).collect();
    let is_hex = |text: &str| text.bytes().all(|b| b.is_ascii_hexdigit());
    // Checksums, and IDs such as 6f1c0c1e-2b3a-4c5d-8e9f-001122334455.
    if joined.len() >= 24 && is_hex(&joined) {
        return true;
    }
    if stem.len() < SHORTEST_RANDOM || !stem.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    // Dates and numbers of posts.
    if stem.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    letters_in_words(stem) * 5 < stem.len() * 2
}

/// The random name that the files of one post share. `None` for a name that says something, and
/// for one that is nothing but an ending, such as `.part01.rar`: any post can have that.
pub(crate) fn random_stem(name: &str) -> Option<&str> {
    let stem = stem(name);
    (is_scrambled(name) && stem.contains(char::is_alphanumeric)).then_some(stem)
}

/// Whether the name of an NZB leaves open what it is for: a random one, or only numbers and
/// letters without a word, such as `104.nzb`. Its title is better than that.
pub(crate) fn is_empty_nzb_name(name: &str) -> bool {
    let stem = stem(name.trim());
    is_scrambled(name) || stem.is_ascii() && letters_in_words(stem) == 0
}

/// Where a better name comes from, the surest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameSource {
    /// Repair files of the same post list this very file by its checksum.
    Repair,
    /// The post itself carries another name than its subject.
    Post,
    /// The title in the NZB, or the names of what the archive holds.
    Contents,
    /// Only the ending was missing.
    Ending,
}

impl NameSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Repair => "repair",
            Self::Post => "post",
            Self::Contents => "contents",
            Self::Ending => "ending",
        }
    }
}

/// What is known about one file when a name is looked for.
#[derive(Clone, Copy, Debug, Default)]
pub struct Clues<'a> {
    /// The name in the subject.
    pub posted: Option<&'a str>,
    /// The name in the body of the post.
    pub in_post: Option<&'a str>,
    /// What the contents say it is about, without an extension.
    pub title: Option<&'a str>,
    /// The name that a repair file gives for exactly these contents.
    pub proven: Option<&'a str>,
    pub volume: Volume,
}

fn has_ending(name: &str, format: Format) -> bool {
    let lower = name.to_ascii_lowercase();
    let old_volume = |first: char| {
        lower.rsplit_once('.').is_some_and(|(_, e)| {
            e.len() == 3 && e.starts_with(first) && e[1..].bytes().all(|b| b.is_ascii_digit())
        })
    };
    match format {
        Format::Rar => lower.ends_with(".rar") || old_volume('r') || old_volume('s'),
        Format::Zip => {
            lower.ends_with(".zip") || old_volume('z') || split_archive(&lower).is_some()
        }
        Format::SevenZip => lower.ends_with(".7z") || split_archive(&lower).is_some(),
        Format::Gzip => [".gz", ".tgz"].iter().any(|e| lower.ends_with(e)),
        _ => lower.ends_with(&format!(".{}", format.extension().unwrap_or_default())),
    }
}

fn with_ending(name: &str, format: Format) -> String {
    match format.extension() {
        Some(extension) if !has_ending(name, format) => format!("{name}.{extension}"),
        _ => name.to_owned(),
    }
}

/// A better name than the one in the subject, or `None` if there is none.
pub fn better_name(format: Format, clues: &Clues<'_>) -> Option<(String, NameSource)> {
    // Some files are called nothing but `.nzb`.
    let posted = (clues.posted)
        .filter(|name| stem(name.trim()).contains(char::is_alphanumeric))
        .and_then(clean_name);
    let differs = |name: &String| posted.as_ref() != Some(name);
    if let Some(name) = clues.proven.and_then(clean_name)
        && !is_scrambled(&name)
    {
        return Some((name, NameSource::Repair)).filter(|(name, _)| differs(name));
    }
    let says_nothing = |name: &str| match format {
        Format::Nzb => is_empty_nzb_name(name),
        _ => is_scrambled(name),
    };
    if let Some(name) = &posted
        && !says_nothing(name)
    {
        let name = with_ending(name, format);
        return Some((name, NameSource::Ending)).filter(|(name, _)| differs(name));
    }
    if let Some(name) = clues.in_post.and_then(clean_name)
        && !is_scrambled(&name)
    {
        return Some((with_ending(&name, format), NameSource::Post));
    }
    if let Some(title) = clues.title.and_then(clean_name)
        && !is_scrambled(&title)
        && let Some(extension) = format.extension()
    {
        if let Some(posted) = posted.as_deref().filter(|name| has_ending(name, format)) {
            // What follows a random name says which volume it is, as it does in the others.
            let name = format!("{title}{}", &posted[stem(posted).len()..]);
            return Some((name, NameSource::Contents));
        }
        let name = match clues.volume {
            Volume::Number(n) => format!("{title}.part{n:02}.{extension}"),
            Volume::Recovery(first) => format!("{title}.vol{first:03}.{extension}"),
            Volume::Whole => format!("{title}.{extension}"),
            // Its place among the others is not known, and two files must not pass for the same.
            Volume::Unknown => match posted.as_deref().map(stem) {
                Some(posted) => {
                    let posted: String = posted.chars().take(12).collect();
                    format!("{title} ({posted}).{extension}")
                }
                None => format!("{title}.{extension}"),
            },
        };
        return Some((name, NameSource::Contents));
    }
    // A random name with the right ending can at least be opened.
    let posted_name = posted.as_deref()?;
    let base = match posted_name.rsplit_once('.') {
        // A made-up ending goes. A number stays, because it tells the volumes apart.
        Some((base, ending))
            if !has_ending(posted_name, format)
                && ending.len() <= 5
                && ending.contains(|c: char| c.is_ascii_alphabetic()) =>
        {
            base
        }
        _ => posted_name,
    };
    let name = with_ending(base, format);
    Some((name, NameSource::Ending)).filter(|(name, _)| differs(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_names_are_told_from_chosen_ones() {
        for random in [
            "3f2a9c0b7de14f6a8b1c2d3e4f5a6b7c",
            "3f2a9c0b7de14f6a8b1c2d3e4f5a6b7c.part03.rar",
            "6f1c0c1e-2b3a-4c5d-8e9f-001122334455.nzb",
            "Xk29dLq0ZpT7vB1n.7z.001",
            "a8Hd93kLmQ2xZr.vol003+04.par2",
            "qzxkvbtrplkjhg",
            "[N3wq8ZtY5bKc1Rf]",
            ".nzb",
        ] {
            assert!(is_scrambled(random), "{random}");
        }
        for chosen in [
            "Harbour.Walk.2026.part01.rar",
            "harbourwalk.zip",
            "TheShowS01E02.rar",
            "HolidayPhotos2026.7z",
            "20261228161212.zip",
            "backup.rar",
            "x264-tools.7z",
            "f104.nzb",
            "Фотографии1234567.rar",
            "IMG_20261228_161212.zip",
        ] {
            assert!(!is_scrambled(chosen), "{chosen}");
        }
    }

    #[test]
    fn an_ending_alone_is_no_name_that_files_share() {
        for name in [".part01.rar", ".rar", ".vol00+01.par2", "--.part01.rar"] {
            assert!(is_scrambled(name), "{name}");
            assert_eq!(random_stem(name), None, "{name}");
        }
        assert_eq!(random_stem("Harbour Walk.part01.rar"), None);
        let random = "3f2a9c0b7de14f6a8b1c2d3e4f5a6b7c";
        assert_eq!(random_stem(&format!("{random}.part01.rar")), Some(random));
    }

    #[test]
    fn names_from_strangers_are_cleaned() {
        assert_eq!(
            clean_name("../../etc/pass\u{202e}wd.rar").as_deref(),
            Some("passwd.rar")
        );
        assert_eq!(
            clean_name(" C:\\temp\\a:  b?.zip. ").as_deref(),
            Some("a b .zip")
        );
        assert_eq!(clean_name("..."), None);
        assert_eq!(clean_name(&"é".repeat(500)).unwrap().chars().count(), 180);
    }

    #[test]
    fn the_surest_name_wins_and_a_chosen_one_stays() {
        let random = "3f2a9c0b7de14f6a8b1c2d3e4f5a6b7c";
        let mut clues = Clues {
            posted: Some(random),
            in_post: Some("Harbour Walk.part02.rar"),
            title: Some("Harbour Walk 2026"),
            proven: Some("harbour.walk.part02.rar"),
            volume: Volume::Number(2),
        };
        let name = |clues: &Clues<'_>| better_name(Format::Rar, clues).map(|(name, _)| name);
        assert_eq!(name(&clues).as_deref(), Some("harbour.walk.part02.rar"));
        clues.proven = Some(random);
        assert_eq!(name(&clues).as_deref(), Some("Harbour Walk.part02.rar"));
        clues.in_post = Some(random);
        assert_eq!(
            name(&clues).as_deref(),
            Some("Harbour Walk 2026.part02.rar")
        );
        clues.volume = Volume::Unknown;
        assert_eq!(
            name(&clues).as_deref(),
            Some("Harbour Walk 2026 (3f2a9c0b7de1).rar")
        );
        clues.title = None;
        assert_eq!(name(&clues), Some(format!("{random}.rar")));
        clues.posted = Some("chosen name.rar");
        clues.title = Some("another");
        assert_eq!(name(&clues), None);
        clues.posted = None;
        clues.title = None;
        assert_eq!(name(&clues), None);
    }

    #[test]
    fn an_nzb_with_a_number_for_a_name_is_called_by_its_title() {
        let name = |posted, title| {
            let clues = Clues {
                posted: Some(posted),
                title,
                ..Default::default()
            };
            better_name(Format::Nzb, &clues).map(|(name, _)| name)
        };
        for posted in [".nzb", "104.nzb", "f104.nzb", "20261228161212.nzb"] {
            let found = name(posted, Some("Harbour Walk"));
            assert_eq!(found.as_deref(), Some("Harbour Walk.nzb"), "{posted}");
            assert_eq!(name(posted, None), None, "{posted}");
        }
        for posted in ["harbour.nzb", "Гавань.nzb"] {
            assert_eq!(name(posted, Some("Another")), None, "{posted}");
        }
    }

    #[test]
    fn a_made_up_ending_goes_and_a_number_stays() {
        let random = "3f2a9c0b7de14f6a8b1c2d3e4f5a6b7c";
        for (ending, wanted) in [
            (".bin", ".rar"),
            (".part03.x1", ".part03.rar"),
            (".001", ".001.rar"),
        ] {
            let posted = format!("{random}{ending}");
            let clues = Clues {
                posted: Some(&posted),
                ..Default::default()
            };
            let (name, source) = better_name(Format::Rar, &clues).unwrap();
            assert_eq!(name, format!("{random}{wanted}"));
            assert_eq!(source, NameSource::Ending);
        }
    }
}
