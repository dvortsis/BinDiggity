//! Deterministic grouping from direct, shared evidence. Each accepted set
//! comes from one bounded block. Members never bridge two evidence keys.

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
    NumberedStem(String),
    Subject(String),
    SenderFilename(String, String),
}

impl GroupKey {
    /// Serializes this grouping key into a canonical prefix-tagged ledger string.
    pub fn encode(&self) -> String {
        match self {
            Self::Collection(id) => format!("collection:{id}"),
            Self::NumberedStem(stem) => format!("numbered_stem:{stem}"),
            Self::Subject(subj) => format!("subject:{subj}"),
            Self::SenderFilename(sender, fname) => {
                let pair = serde_json::to_string(&(sender, fname)).unwrap_or_default();
                format!("sender_filename:{pair}")
            }
        }
    }

    /// Parses a canonical ledger string back into a [`GroupKey`].
    pub fn decode(raw: &str) -> Option<Self> {
        if let Some(rest) = raw.strip_prefix("collection:") {
            return Some(Self::Collection(rest.to_owned()));
        }
        if let Some(rest) = raw.strip_prefix("numbered_stem:") {
            return Some(Self::NumberedStem(rest.to_owned()));
        }
        if let Some(rest) = raw.strip_prefix("subject:") {
            return Some(Self::Subject(rest.to_owned()));
        }
        if let Some(rest) = raw.strip_prefix("sender_filename:") {
            let (sender, fname): (String, String) = serde_json::from_str(rest).ok()?;
            return Some(Self::SenderFilename(sender, fname));
        }
        None
    }

    /// Returns a human-readable default set title derived from the grouping key.
    pub fn display_title(&self) -> String {
        match self {
            Self::Collection(id) => id.clone(),
            Self::NumberedStem(stem) => stem.clone(),
            Self::Subject(subj) => subj.split('/').next().unwrap_or(subj).to_owned(),
            Self::SenderFilename(_, fname) => fname.clone(),
        }
    }
}

#[derive(Debug, Default)]
pub struct PreviousGroup {
    /// Previous display order, including manually arranged members.
    pub members: Vec<FileId>,
    pub membership_locked: bool,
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

fn stem(filename: &str) -> &str {
    filename.rsplit_once('.').map_or(filename, |(s, _)| s)
}

fn normalized(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

fn distinctive(key: &str) -> bool {
    key.split_whitespace().any(|word| {
        word.chars().filter(|c| c.is_alphabetic()).count() >= 3
            && !matches!(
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
            )
    })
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

fn keys(e: &Evidence) -> Vec<GroupKey> {
    // Explicit IDs are opaque and case-sensitive. Contradictory IDs can
    // never be reconciled through a lower-confidence profile.
    if let Some(id) = e.collection_id.as_deref().filter(|s| !s.trim().is_empty()) {
        return vec![GroupKey::Collection(id.to_owned())];
    }
    let mut keys = Vec::new();
    if let Some(filename) = &e.filename {
        let stem = stem(filename);
        let prefix = numbered(stem).map_or(stem, |(p, _)| p);
        let key = normalized(prefix);
        if distinctive(&key) {
            if prefix.len() < stem.len() {
                keys.push(GroupKey::NumberedStem(key));
            }
            if let Some(sender) = e.sender.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                keys.push(GroupKey::SenderFilename(
                    sender.to_lowercase(),
                    filename.to_lowercase(),
                ));
            }
        }
    }
    if let Some((title, _)) = e.subject.as_deref().and_then(subject_sequence) {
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
        if old.membership_locked || blocks.get(key).is_some_and(|b| b.count > block_cap) {
            let kept: Vec<_> = old
                .members
                .iter()
                .copied()
                .filter(|id| !old.rejected.contains(id))
                .collect();
            assigned.extend(kept.iter().copied());
            result.groups.insert(key.clone(), kept);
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
        if members.len() < 2 {
            continue;
        }
        let locked_order: BTreeMap<_, _> = old
            .filter(|g| g.sequence_locked)
            .into_iter()
            .flat_map(|g| g.members.iter().enumerate().map(|(i, &id)| (id, i)))
            .collect();
        members.sort_by(|a, b| {
            let rank = |id: &FileId| locked_order.get(id).copied().unwrap_or(usize::MAX);
            rank(a)
                .cmp(&rank(b))
                .then_with(|| compare_numbers(sequence(&files[a], &key), sequence(&files[b], &key)))
                .then_with(|| a.cmp(b))
        });
        assigned.extend(members.iter().copied());
        result.groups.insert(key, members);
    }
    result
}

#[cfg(test)]
mod tests;
