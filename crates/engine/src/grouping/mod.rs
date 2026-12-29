//! Deterministic grouping from direct, shared evidence. Each accepted set
//! comes from one bounded block. Members never bridge two evidence keys.

mod set_number;
mod subject;
mod volume_gaps;
pub use set_number::set_number;
pub use volume_gaps::{
    CollapsedArchive, ParsedVolumePart, VolumeGap, VolumeGapReport, collapse_archive_parts,
    detect_volume_gaps, parse_volume_part,
};

pub use subject::{file_pattern, shared_names, subject_pattern, subject_start, subject_title};

use bindiggity_contracts::FileId;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default)]
pub struct Evidence {
    pub collection_id: Option<String>,
    pub filename: Option<String>,
    pub subject: Option<String>,
    pub sender: Option<String>,
}

/// The order is the precedence used when a file supports several profiles.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum GroupKey {
    Collection(String),
    /// One poster's title, from subjects that also name the file.
    SenderTitle(String, String),
    /// A numbered filename and a subject title with a count. Both match, so any sender will do.
    StemAndSubject(String, String),
    /// One poster's numbered filenames.
    SenderStem(String, String),
    /// Volumes of an archive, whose posters can use another sender for each, and numbered
    /// filenames without a sender.
    NumberedStem(String),
    Subject(String),
    SenderFilename(String, String),
}

fn encode_pair(tag: &str, a: &str, b: &str) -> String {
    let pair = serde_json::to_string(&(a, b)).unwrap_or_default();
    format!("{tag}:{pair}")
}

impl GroupKey {
    /// Serializes this grouping key into a canonical prefix-tagged ledger string.
    pub fn encode(&self) -> String {
        match self {
            Self::Collection(id) => format!("collection:{id}"),
            Self::SenderTitle(sender, title) => encode_pair("sender_title", sender, title),
            Self::StemAndSubject(stem, title) => encode_pair("stem_subject", stem, title),
            Self::SenderStem(sender, stem) => encode_pair("sender_stem", sender, stem),
            Self::NumberedStem(stem) => format!("numbered_stem:{stem}"),
            Self::Subject(subj) => format!("subject:{subj}"),
            Self::SenderFilename(sender, fname) => encode_pair("sender_filename", sender, fname),
        }
    }

    /// Parses a canonical ledger string back into a [`GroupKey`].
    pub fn decode(raw: &str) -> Option<Self> {
        let (tag, rest) = raw.split_once(':')?;
        let pair = |make: fn(String, String) -> Self| {
            let (a, b) = serde_json::from_str(rest).ok()?;
            Some(make(a, b))
        };
        match tag {
            "collection" => Some(Self::Collection(rest.to_owned())),
            "sender_title" => pair(Self::SenderTitle),
            "stem_subject" => pair(Self::StemAndSubject),
            "sender_stem" => pair(Self::SenderStem),
            "numbered_stem" => Some(Self::NumberedStem(rest.to_owned())),
            "subject" => Some(Self::Subject(rest.to_owned())),
            "sender_filename" => pair(Self::SenderFilename),
            _ => None,
        }
    }

    /// Whether a set with the key `old`, from earlier rules, can go on under this key.
    pub(crate) fn succeeds(&self, old: &Self) -> bool {
        match (self, old) {
            (Self::SenderStem(_, new) | Self::StemAndSubject(new, _), Self::NumberedStem(old)) => {
                new == old
            }
            _ => std::mem::discriminant(self) == std::mem::discriminant(old),
        }
    }

    /// Returns a human-readable default set title derived from the grouping key.
    pub fn display_title(&self) -> String {
        match self {
            Self::Collection(id) => id.clone(),
            Self::NumberedStem(stem)
            | Self::SenderStem(_, stem)
            | Self::StemAndSubject(stem, _) => stem.clone(),
            Self::Subject(title) | Self::SenderTitle(_, title) => {
                title.split('/').next().unwrap_or(title).to_owned()
            }
            Self::SenderFilename(_, fname) => fname.clone(),
        }
    }
}

#[derive(Debug, Default)]
pub struct PreviousGroup {
    /// Previous display order, including manually arranged members.
    pub members: Vec<FileId>,
    pub membership_locked: bool,
    /// The user worked with this set, so its members stay in it. It can still grow.
    pub kept: bool,
    pub sequence_locked: bool,
    pub rejected: BTreeSet<FileId>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct GroupingResult {
    pub groups: BTreeMap<GroupKey, Vec<FileId>>,
    /// Full observed frequency of each deferred block.
    pub deferred: BTreeMap<GroupKey, usize>,
}

fn numbered(stem: &str) -> Option<(&str, &str)> {
    let prefix = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    (prefix.len() < stem.len()).then(|| (prefix, &stem[prefix.len()..]))
}

/// Whether this is a volume such as `name.part03.rar`. The other forms, such as `name.r03`,
/// have no number in the stem.
fn is_volume(filename: &str) -> bool {
    let name = filename.to_ascii_lowercase();
    name.strip_suffix(".rar")
        .and_then(numbered)
        .is_some_and(|(prefix, _)| prefix.ends_with(".part"))
}

fn stem(filename: &str) -> &str {
    filename.rsplit_once('.').map_or(filename, |(s, _)| s)
}

pub(crate) fn normalized(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Words that cameras, programs and websites give to any file.
fn generic(word: &str) -> bool {
    matches!(
        word,
        "img"
            | "image"
            | "images"
            | "photo"
            | "photos"
            | "pic"
            | "pics"
            | "picture"
            | "pictures"
            | "dsc"
            | "dscn"
            | "scan"
            | "file"
            | "part"
            | "set"
            | "series"
            | "video"
            | "archive"
            | "unknown"
            | "untitled"
            | "collection"
            | "post"
            | "yenc"
            | "maxresdefault"
            | "sddefault"
            | "hqdefault"
            | "mqdefault"
            | "unnamed"
            | "download"
            | "screenshot"
    )
}

fn distinctive(key: &str) -> bool {
    key.split_whitespace()
        .any(|word| word.chars().filter(|c| c.is_alphabetic()).count() >= 3 && !generic(word))
}

/// Whether one poster's files with this title belong together. A short name such as "f 104"
/// is enough with a number in it, or when the subject also counts the files.
fn distinctive_title(title: &str, counted: bool) -> bool {
    let short_name = |word: &str| {
        word.starts_with(char::is_alphabetic)
            && !generic(word)
            && !matches!(
                word,
                "re" | "aw" | "sv" | "antw" | "fw" | "fwd" | "no" | "nr"
            )
    };
    distinctive(title)
        || (title.split_whitespace().any(short_name)
            && !subject::is_size(title)
            && (counted || title.contains(|c: char| c.is_ascii_digit())))
}

/// Recognize a title followed by an explicit [index/total] or (index/total).
fn subject_sequence(subject: &str) -> Option<(String, &str)> {
    let subject = subject.trim();
    let (body, open) = subject
        .strip_suffix(']')
        .map(|s| (s, '['))
        .or_else(|| subject.strip_suffix(')').map(|s| (s, '(')))?;
    let (title, pair) = body.rsplit_once(open)?;
    let (index, total) = pair.split_once('/')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    let title = normalized(title);
    (digits(index) && digits(total) && distinctive(&title))
        .then(|| (format!("{title}/{}", total.trim_start_matches('0')), index))
}

/// Every key that a file supports, strongest first.
pub fn keys(e: &Evidence) -> Vec<GroupKey> {
    // Explicit IDs are opaque and case-sensitive. Contradictory IDs can
    // never be reconciled through a lower-confidence profile.
    if let Some(id) = e.collection_id.as_deref().filter(|s| !s.trim().is_empty()) {
        return vec![GroupKey::Collection(id.to_owned())];
    }
    let mut keys = Vec::new();
    let sender = e.sender.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let (Some(filename), Some(subject), Some(sender)) = (&e.filename, &e.subject, sender) {
        let read = subject::read(subject, Some(filename));
        let title = normalized(&read.title);
        if read.names_file && distinctive_title(&title, read.counter.is_some()) {
            // Posts with the same title and another number of files are different posts.
            let title = match read.counter {
                Some((_, total)) => format!("{title}/{}", total.trim_start_matches('0')),
                None => title,
            };
            keys.push(GroupKey::SenderTitle(sender.to_lowercase(), title));
        }
    }
    let counted = e.subject.as_deref().and_then(subject_sequence);
    if let Some(filename) = &e.filename {
        let stem = stem(filename);
        let prefix = numbered(stem).map_or(stem, |(p, _)| p);
        let key = normalized(prefix);
        if distinctive(&key) {
            if prefix.len() < stem.len() {
                if let Some((title, _)) = &counted {
                    keys.push(GroupKey::StemAndSubject(key.clone(), title.clone()));
                }
                keys.push(match sender.filter(|_| !is_volume(filename)) {
                    Some(sender) => GroupKey::SenderStem(sender.to_lowercase(), key),
                    None => GroupKey::NumberedStem(key),
                });
            }
            if let Some(sender) = sender {
                keys.push(GroupKey::SenderFilename(
                    sender.to_lowercase(),
                    filename.to_lowercase(),
                ));
            }
        }
    }
    if let Some((title, _)) = counted {
        keys.push(GroupKey::Subject(title));
    }
    keys
}

fn sequence<'a>(e: &'a Evidence, key: &GroupKey) -> Option<&'a str> {
    let from_subject = || {
        e.subject
            .as_deref()
            .and_then(subject_sequence)
            .map(|(_, n)| n)
    };
    if matches!(key, GroupKey::Subject(_)) {
        return from_subject();
    }
    e.filename
        .as_deref()
        .and_then(|s| numbered(stem(s)))
        .map(|(_, n)| n)
        .or_else(from_subject)
}

fn compare_numbers(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => {
            // Compare without an integer conversion or a maximum digit count.
            let (x, y) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
            x.len()
                .cmp(&y.len())
                .then_with(|| x.cmp(y))
                .then_with(|| a.len().cmp(&b.len()))
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Compares names the way people number them: "1-5" comes before "1-17".
fn compare_names(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        let split = |s: &str, digits: bool| {
            s.find(|c: char| c.is_ascii_digit() != digits)
                .unwrap_or(s.len())
        };
        let (text_a, rest_a) = a.split_at(split(a, false));
        let (text_b, rest_b) = b.split_at(split(b, false));
        let (number_a, next_a) = rest_a.split_at(split(rest_a, true));
        let (number_b, next_b) = rest_b.split_at(split(rest_b, true));
        let order = text_a
            .cmp(text_b)
            .then_with(|| number_a.is_empty().cmp(&number_b.is_empty()).reverse())
            .then_with(|| compare_numbers(Some(number_a), Some(number_b)));
        if order != Ordering::Equal || (next_a.is_empty() && next_b.is_empty()) {
            return order;
        }
        (a, b) = (next_a, next_b);
    }
}

/// Sorts the members of a set. A sequence that the user arranged comes first, as arranged.
pub fn sort_members(
    members: &mut [FileId],
    key: &GroupKey,
    arranged: &[FileId],
    files: &BTreeMap<FileId, Evidence>,
) {
    let rank: BTreeMap<_, _> = arranged
        .iter()
        .enumerate()
        .map(|(i, &id)| (id, i))
        .collect();
    let titled = matches!(key, GroupKey::SenderTitle(..));
    let place = |id: &FileId| {
        let evidence = files.get(id);
        let name = evidence
            .and_then(|e| e.filename.as_deref())
            .filter(|_| titled)
            .unwrap_or_default()
            .to_lowercase();
        let number = if titled {
            evidence.and_then(|e| {
                let read = subject::read(e.subject.as_deref()?, e.filename.as_deref());
                read.counter.map(|(index, _)| index)
            })
        } else {
            evidence.and_then(|e| sequence(e, key)).map(str::to_owned)
        };
        (rank.get(id).copied().unwrap_or(usize::MAX), number, name)
    };
    let mut placed: Vec<_> = members.iter().map(|&id| (place(&id), id)).collect();
    placed.sort_by(
        |((rank_a, number_a, name_a), a), ((rank_b, number_b, name_b), b)| {
            rank_a
                .cmp(rank_b)
                .then_with(|| compare_numbers(number_a.as_deref(), number_b.as_deref()))
                .then_with(|| compare_names(name_a, name_b))
                .then_with(|| a.cmp(b))
        },
    );
    for (slot, (_, id)) in members.iter_mut().zip(placed) {
        *slot = id;
    }
}

#[derive(Default)]
struct Block {
    count: usize,
    ids: Vec<FileId>,
}

/// Infer sets from a snapshot. Keep the previous published membership intact
/// when its evidence block is deferred. Rejections are keyed by group so
/// they also apply if the inferred group disappears and later reappears.
pub fn group(
    files: &BTreeMap<FileId, Evidence>,
    previous: &BTreeMap<GroupKey, PreviousGroup>,
    block_cap: usize,
) -> GroupingResult {
    let mut blocks = BTreeMap::<GroupKey, Block>::new();
    for (&id, file) in files {
        for key in keys(file) {
            let block = blocks.entry(key).or_default();
            block.count += 1;
            if block.count <= block_cap {
                block.ids.push(id);
            } else if !block.ids.is_empty() {
                block.ids = Vec::new();
            }
        }
    }
    let mut result = GroupingResult::default();
    let mut assigned = BTreeSet::new();
    // Reserve manual and deferred memberships before considering weaker keys.
    for (key, old) in previous {
        let fixed = old.membership_locked || blocks.get(key).is_some_and(|b| b.count > block_cap);
        if fixed || old.kept {
            let stay: Vec<_> = old
                .members
                .iter()
                .copied()
                .filter(|id| !old.rejected.contains(id))
                .collect();
            assigned.extend(stay.iter().copied());
            result.groups.insert(key.clone(), stay);
        }
    }
    for (key, block) in blocks {
        if block.count > block_cap {
            result.deferred.insert(key, block.count);
            continue;
        }
        let old = previous.get(&key);
        if old.is_some_and(|g| g.membership_locked) {
            continue;
        }
        let mut members = block.ids;
        members
            .retain(|id| !assigned.contains(id) && !old.is_some_and(|g| g.rejected.contains(id)));
        members.extend(result.groups.get(&key).into_iter().flatten());
        if members.len() < 2 {
            continue;
        }
        let arranged = old
            .filter(|g| g.sequence_locked)
            .map_or(&[][..], |g| &g.members);
        sort_members(&mut members, &key, arranged, files);
        assigned.extend(members.iter().copied());
        result.groups.insert(key, members);
    }
    result
}

#[cfg(test)]
mod tests;
