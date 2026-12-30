//! The files of one type in one block, by columns.

use super::columns::{Ints, Lists, Reader, Texts, Writer};
use crate::grouping::{file_pattern, subject_pattern, subject_start};
use crate::query::pattern::Pattern;
use bindiggity_contracts::{ContentType, ContractError};
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use std::{
    collections::HashMap,
    io::{Read, Write},
    sync::{Arc, Mutex, OnceLock},
};

/// By their number in `file_groups.kind`.
pub(super) const KINDS: [ContentType; 5] = [
    ContentType::Photos,
    ContentType::Videos,
    ContentType::Archives,
    ContentType::Unidentified,
    ContentType::Nzb,
];

/// One file as the tables have it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct FileRow {
    pub id: i64,
    pub kind: usize,
    pub date: Option<i64>,
    pub bytes: Option<i64>,
    pub sender: Option<String>,
    pub extension: Option<String>,
    pub completeness: String,
    pub availability: String,
    /// Its newsgroups. A list never has a file without one.
    pub groups: Vec<i64>,
    /// In the order of their IDs.
    pub sets: Vec<i64>,
    /// Its place in the first of these sets.
    pub ordinal: Option<i64>,
    /// About how large it is by its posts, or -1 when they don't tell. Absent while nobody has
    /// looked.
    pub posted: Option<i64>,
    pub subject: Option<String>,
    pub filename: Option<String>,
}

/// Which columns besides the first ones a part has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Columns(pub u8);

impl Columns {
    /// Date, size, sender, newsgroups, sets and so on.
    pub const FIRST: Self = Self(1);
    /// What the levels for name patterns show.
    pub const PATTERNS: Self = Self(2);
    /// Subject and filename.
    pub const NAMES: Self = Self(4);
    /// Sizes by the posts.
    pub const POSTED: Self = Self(8);
    /// Derived `set_number` column (additive, versioned independently; keeps FORMAT = 1).
    pub const SET_NUMBER: Self = Self(16);

    pub fn has(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

pub(super) struct Names {
    pub subject: Texts,
    pub filename: Texts,
}

/// `subject_pattern`, `subject_start` and `file_pattern`.
pub(super) type Patterns = [Texts; 3];

/// What a condition gives for a file. A condition on something unknown is itself unknown, as in
/// SQL, and in this order `And` is the least and `Or` the greatest of several.
pub(super) const NO: u8 = 0;
pub(super) const UNKNOWN: u8 = 1;
pub(super) const YES: u8 = 2;

/// The results of a condition on names, four in each byte.
pub(super) struct Tested(Vec<u8>);

impl Tested {
    fn new(len: usize, result: impl Fn(usize) -> u8) -> Self {
        let mut packed = vec![0; len.div_ceil(4)];
        for at in 0..len {
            packed[at / 4] |= result(at) << (at % 4 * 2);
        }
        Self(packed)
    }

    pub fn get(&self, at: usize) -> u8 {
        self.0[at / 4] >> (at % 4 * 2) & 3
    }
}

/// A condition on names, whose results are kept as long as the part.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum NameTest {
    Equals(String),
    Contains(String),
    /// As it was written.
    Matches(String),
}

/// Conditions whose results are kept.
const MOST_TESTS: usize = 24;
/// Independent version byte for persisted `SET_NUMBER` column blobs.
pub(super) const SET_NUMBER_VERSION: u8 = 1;

pub(super) struct Part {
    /// IDs less the first one of the block.
    pub ids: Ints,
    pub date: Ints,
    pub bytes: Ints,
    pub sender: Texts,
    /// Lazily computed canonical `senders::key()` for each distinct `sender` dictionary entry.
    pub sender_keys: OnceLock<Vec<String>>,
    pub extension: Texts,
    pub completeness: Texts,
    pub availability: Texts,
    pub groups: Lists<Vec<i64>>,
    pub sets: Lists<Vec<i64>>,
    pub ordinal: Ints,
    pub posted: Option<Ints>,
    pub patterns: Option<Patterns>,
    pub set_number: Option<Texts>,
    /// Lazily attached optional projections loaded independently without re-decoding `FIRST` (L22).
    pub posted_lazy: OnceLock<Ints>,
    pub patterns_lazy: OnceLock<Patterns>,
    pub set_number_lazy: OnceLock<Texts>,
    pub names: Option<Names>,
    tested: Mutex<HashMap<(bool, NameTest), Arc<Tested>>>,
    accounting: OnceLock<(i64, super::DirtyBlocks)>,
    #[cfg(test)]
    pub recounts: std::sync::atomic::AtomicUsize,
}

pub(super) const FUNCTIONS: [NamePattern; 3] = [subject_pattern, subject_start, file_pattern];

pub(super) type NamePattern = fn(Option<&str>, Option<&str>) -> Option<String>;

fn patterns<'a>(
    names: impl Iterator<Item = (Option<&'a str>, Option<&'a str>)> + Clone,
) -> Patterns {
    FUNCTIONS.map(|pattern| pattern_of(pattern, names.clone()))
}

fn pattern_of<'a>(
    pattern: NamePattern,
    names: impl Iterator<Item = (Option<&'a str>, Option<&'a str>)>,
) -> Texts {
    let found: Vec<Option<String>> = names
        .map(|(subject, filename)| pattern(subject, filename))
        .collect();
    Texts::new(found.iter().map(Option::as_deref))
}

impl Names {
    /// Also supports derived patterns that have no persisted column.
    pub fn pattern(&self, pattern: NamePattern, each: impl Iterator<Item = usize>) -> Texts {
        let each = each.map(|at| (self.subject.get(at), self.filename.get(at)));
        pattern_of(pattern, each)
    }

    /// What a condition on the subject or else on the filename gives for each file.
    pub fn tested(&self, subject: bool, test: &NameTest) -> Result<Tested, ContractError> {
        let column = if subject {
            &self.subject
        } else {
            &self.filename
        };
        let pattern = match test {
            NameTest::Matches(text) => Some(Pattern::parse(text)?),
            _ => None,
        };
        let results: Vec<u8> = (0..column.count())
            .map(|place| {
                let text = column.text(place);
                let yes = match (test, &pattern) {
                    (NameTest::Equals(value), _) => text == value,
                    (NameTest::Contains(value), _) => text.contains(value.as_str()),
                    (_, Some(pattern)) => pattern.matches(text),
                    _ => false,
                };
                if yes { YES } else { NO }
            })
            .collect();
        Ok(Tested::new(column.index.len(), |at| {
            column.place(at).map_or(UNKNOWN, |place| results[place])
        }))
    }
}

impl Part {
    /// `rows` are in the order of their IDs, and `first` is the first ID of the block.
    pub fn new(first: i64, rows: &[&FileRow], columns: Columns) -> Self {
        fn ints(rows: &[&FileRow], of: impl Fn(&FileRow) -> Option<i64>) -> Ints {
            Ints::new(&rows.iter().map(|row| of(row)).collect::<Vec<_>>())
        }
        let names = || (rows.iter()).map(|row| (row.subject.as_deref(), row.filename.as_deref()));
        Self {
            ids: ints(rows, |row| Some(row.id - first)),
            date: ints(rows, |row| row.date),
            bytes: ints(rows, |row| row.bytes),
            sender: Texts::new(rows.iter().map(|row| row.sender.as_deref())),
            sender_keys: OnceLock::new(),
            extension: Texts::new(rows.iter().map(|row| row.extension.as_deref())),
            completeness: Texts::new(rows.iter().map(|row| Some(&*row.completeness))),
            availability: Texts::new(rows.iter().map(|row| Some(&*row.availability))),
            groups: Lists::new(rows.iter().map(|row| &row.groups)),
            sets: Lists::new(rows.iter().map(|row| &row.sets)),
            ordinal: ints(rows, |row| row.ordinal),
            posted: columns
                .has(Columns::POSTED)
                .then(|| ints(rows, |row| row.posted.filter(|_| row.bytes.is_none()))),
            patterns: columns.has(Columns::PATTERNS).then(|| patterns(names())),
            set_number: columns
                .has(Columns::SET_NUMBER)
                .then(|| pattern_of(crate::grouping::set_number, names())),
            posted_lazy: OnceLock::new(),
            patterns_lazy: OnceLock::new(),
            set_number_lazy: OnceLock::new(),
            names: columns.has(Columns::NAMES).then(|| Names {
                subject: Texts::new(names().map(|(subject, _)| subject)),
                filename: Texts::new(names().map(|(_, filename)| filename)),
            }),
            tested: Mutex::default(),
            accounting: OnceLock::new(),
            #[cfg(test)]
            recounts: Default::default(),
        }
    }

    pub fn track_growth(&self, block: i64, dirty: &super::DirtyBlocks) {
        self.accounting.get_or_init(|| (block, dirty.clone()));
    }

    pub fn changed_size(&self) {
        if let Some((block, dirty)) = self.accounting.get() {
            dirty
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(*block);
        }
    }

    /// Lazily computes and caches canonical sender identities for each distinct dictionary entry.
    pub fn sender_keys(&self) -> &[String] {
        let mut installed = false;
        let keys = self.sender_keys.get_or_init(|| {
            installed = true;
            (0..self.sender.count())
                .map(|i| crate::catalog::senders::key(self.sender.text(i)))
                .collect()
        });
        if installed {
            self.changed_size();
        }
        keys
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn posted_col(&self) -> Option<&Ints> {
        self.posted.as_ref().or_else(|| self.posted_lazy.get())
    }

    pub fn patterns_col(&self) -> Option<&Patterns> {
        self.patterns.as_ref().or_else(|| self.patterns_lazy.get())
    }

    pub fn set_number_col(&self) -> Option<&Texts> {
        self.set_number
            .as_ref()
            .or_else(|| self.set_number_lazy.get())
    }

    pub fn columns(&self) -> Columns {
        let mut columns = Columns::FIRST;
        for (there, which) in [
            (self.posted_col().is_some(), Columns::POSTED),
            (self.patterns_col().is_some(), Columns::PATTERNS),
            (self.set_number_col().is_some(), Columns::SET_NUMBER),
            (self.names.is_some(), Columns::NAMES),
        ] {
            if there {
                columns = columns.with(which);
            }
        }
        columns
    }

    /// The ID of a file less the first one of the block.
    #[inline]
    pub fn id(&self, at: usize) -> i64 {
        self.ids.get(at).unwrap_or(0)
    }

    /// The IDs of all files. `first` is the first ID of the block.
    pub fn files(&self, first: i64) -> Vec<i64> {
        self.ids.iter().flatten().map(|id| first + id).collect()
    }

    /// Everything that the columns know of one file. `kind` is that of the part.
    pub fn row(&self, first: i64, kind: usize, at: usize) -> FileRow {
        let text = |column: &Texts| column.get(at).map(str::to_owned);
        let names = self.names.as_ref();
        FileRow {
            id: first + self.id(at),
            kind,
            date: self.date.get(at),
            bytes: self.bytes.get(at),
            sender: text(&self.sender),
            extension: text(&self.extension),
            completeness: text(&self.completeness).unwrap_or_default(),
            availability: text(&self.availability).unwrap_or_default(),
            groups: self.groups.get(at).clone(),
            sets: self.sets.get(at).clone(),
            ordinal: self.ordinal.get(at),
            posted: self.posted.as_ref().and_then(|posted| posted.get(at)),
            subject: names.and_then(|names| text(&names.subject)),
            filename: names.and_then(|names| text(&names.filename)),
        }
    }

    /// Works out the patterns from the names, which must be there.
    pub fn add_patterns(&mut self) {
        if let Some(names) = &self.names {
            let each = (0..self.len()).map(|at| (names.subject.get(at), names.filename.get(at)));
            self.patterns = Some(patterns(each));
        }
    }

    /// Works out the set numbers from the names, which must be there.
    pub fn add_set_number(&mut self) {
        if let Some(names) = &self.names {
            let each = (0..self.len()).map(|at| (names.subject.get(at), names.filename.get(at)));
            self.set_number = Some(pattern_of(crate::grouping::set_number, each));
        }
    }

    /// The kept results of a condition on the subject or else on the filename.
    pub fn tested(&self, subject: bool, test: &NameTest) -> Option<Arc<Tested>> {
        let kept = self.tested.lock().unwrap_or_else(|e| e.into_inner());
        kept.get(&(subject, test.clone())).cloned()
    }

    /// Tests the names of these files, and keeps the results.
    pub fn test(
        &self,
        names: &Names,
        subject: bool,
        test: &NameTest,
    ) -> Result<Arc<Tested>, ContractError> {
        let found = Arc::new(names.tested(subject, test)?);
        let mut kept = self.tested.lock().unwrap_or_else(|e| e.into_inner());
        if kept.len() >= MOST_TESTS {
            kept.clear();
        }
        kept.insert((subject, test.clone()), found.clone());
        drop(kept);
        self.changed_size();
        Ok(found)
    }

    pub fn write_first(&self) -> Vec<u8> {
        let mut out = Writer::default();
        self.ids.write(&mut out);
        self.date.write(&mut out);
        self.bytes.write(&mut out);
        for texts in [
            &self.sender,
            &self.extension,
            &self.completeness,
            &self.availability,
        ] {
            texts.write(&mut out);
        }
        for lists in [&self.groups, &self.sets] {
            lists.index.write(&mut out);
            out.count(lists.all.len());
            for list in &lists.all {
                out.count(list.len());
                list.iter().for_each(|&id| out.i64(id));
            }
        }
        self.ordinal.write(&mut out);
        out.0
    }

    pub fn read_first(bytes: &[u8]) -> Option<Self> {
        let from = &mut Reader(bytes);
        let ids = Ints::read(from)?;
        let date = Ints::read(from)?;
        let bytes = Ints::read(from)?;
        let sender = Texts::read(from)?;
        let extension = Texts::read(from)?;
        let completeness = Texts::read(from)?;
        let availability = Texts::read(from)?;
        let mut lists = || -> Option<Lists<Vec<i64>>> {
            let index = Ints::read(from)?;
            let mut all = Vec::new();
            for _ in 0..from.count()? {
                let mut list = Vec::new();
                for _ in 0..from.count()? {
                    list.push(from.i64()?);
                }
                all.push(list);
            }
            Some(Lists { index, all })
        };
        let groups = lists()?;
        let sets = lists()?;
        let part = Self {
            ids,
            date,
            bytes,
            sender,
            sender_keys: OnceLock::new(),
            extension,
            completeness,
            availability,
            groups,
            sets,
            ordinal: Ints::read(from)?,
            posted: None,
            patterns: None,
            set_number: None,
            posted_lazy: OnceLock::new(),
            patterns_lazy: OnceLock::new(),
            set_number_lazy: OnceLock::new(),
            names: None,
            tested: Mutex::default(),
            accounting: OnceLock::new(),
            #[cfg(test)]
            recounts: Default::default(),
        };
        // Validate strictly ascending packed IDs (required for safe binary/galloping search).
        let mut prev_id: Option<i64> = None;
        for id in part.ids.iter() {
            let id = id?;
            if prev_id.is_some_and(|p| id <= p) {
                return None;
            }
            prev_id = Some(id);
        }
        let len = part.len();
        let texts = [
            &part.sender,
            &part.extension,
            &part.completeness,
            &part.availability,
        ];
        let sound = [
            &part.date,
            &part.bytes,
            &part.groups.index,
            &part.sets.index,
            &part.ordinal,
        ]
        .into_iter()
        .chain(texts.map(|t| &t.index))
        .all(|column| column.len() == len);
        (sound && part.groups.is_sound() && part.sets.is_sound() && from.0.is_empty())
            .then_some(part)
    }

    pub fn write_patterns(&self) -> Option<Vec<u8>> {
        let mut out = Writer::default();
        (self.patterns.as_ref()?.iter()).for_each(|texts| texts.write(&mut out));
        Some(out.0)
    }

    pub fn read_patterns(&mut self, bytes: &[u8]) -> Option<()> {
        let from = &mut Reader(bytes);
        let read = [Texts::read(from)?, Texts::read(from)?, Texts::read(from)?];
        let sound = read.iter().all(|texts| texts.index.len() == self.len());
        self.patterns = sound.then_some(read);
        self.patterns.is_some().then_some(())
    }

    /// Names are long and much alike, and only filters by text need them.
    pub fn write_names(&self) -> Option<Vec<u8>> {
        let names = self.names.as_ref()?;
        let mut out = Writer::default();
        names.subject.write(&mut out);
        names.filename.write(&mut out);
        let mut packed = Writer::default();
        packed.count(out.0.len());
        let mut encoder = DeflateEncoder::new(packed.0, Compression::fast());
        encoder.write_all(&out.0).ok()?;
        encoder.finish().ok()
    }

    pub fn read_names(&mut self, bytes: &[u8]) -> Option<()> {
        /// A block of names is a few MB at most, and damaged bytes must not fill the memory.
        const MOST: usize = 256 << 20;
        let mut from = Reader(bytes);
        let len = from.count()?;
        let mut unpacked = Vec::with_capacity(len.min(MOST));
        (DeflateDecoder::new(from.0).take(MOST as u64))
            .read_to_end(&mut unpacked)
            .ok()?;
        let from = &mut Reader(&unpacked);
        let (subject, filename) = (Texts::read(from)?, Texts::read(from)?);
        let sound = subject.index.len() == self.len() && filename.index.len() == self.len();
        self.names = sound.then_some(Names { subject, filename });
        self.names.is_some().then_some(())
    }

    pub fn write_set_number(&self) -> Option<Vec<u8>> {
        let mut out = Writer::default();
        out.u8(SET_NUMBER_VERSION);
        self.set_number.as_ref()?.write(&mut out);
        Some(out.0)
    }

    pub fn read_set_number(&mut self, bytes: &[u8]) -> Option<()> {
        let from = &mut Reader(bytes);
        if from.u8()? != SET_NUMBER_VERSION {
            return None;
        }
        let read = Texts::read(from)?;
        let sound = read.index.len() == self.len() && from.0.is_empty();
        self.set_number = sound.then_some(read);
        self.set_number.is_some().then_some(())
    }

    pub fn write_posted(&self) -> Option<Vec<u8>> {
        let mut out = Writer::default();
        self.posted.as_ref()?.write(&mut out);
        Some(out.0)
    }

    pub fn read_posted(&mut self, bytes: &[u8]) -> Option<()> {
        let read = Ints::read(&mut Reader(bytes))?;
        self.posted = (read.len() == self.len()).then_some(read);
        self.posted.is_some().then_some(())
    }

    pub fn held_bytes(&self) -> usize {
        #[cfg(test)]
        self.recounts
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tested = self.tested.lock().unwrap_or_else(|e| e.into_inner());
        let test_bytes = tested.capacity() * size_of::<((bool, NameTest), Arc<Tested>)>()
            + tested
                .iter()
                .map(|((_, test), result)| {
                    let (NameTest::Equals(text)
                    | NameTest::Contains(text)
                    | NameTest::Matches(text)) = test;
                    text.capacity()
                        + size_of::<Tested>()
                        + result.0.capacity()
                        + 2 * size_of::<usize>()
                })
                .sum::<usize>();
        let texts = |t: &[&Texts]| t.iter().map(|t| t.held_bytes()).sum::<usize>();
        let lists: usize = (self.groups.all.iter().chain(&self.sets.all))
            .map(|list| size_of::<Vec<i64>>() + list.len() * 8)
            .sum();
        let ints = [
            &self.ids,
            &self.date,
            &self.bytes,
            &self.groups.index,
            &self.sets.index,
            &self.ordinal,
        ];
        size_of::<Self>()
            + ints.iter().map(|i| i.held_bytes()).sum::<usize>()
            + texts(&[
                &self.sender,
                &self.extension,
                &self.completeness,
                &self.availability,
            ])
            + lists
            + self.posted_col().map_or(0, Ints::held_bytes)
            + self
                .patterns_col()
                .map_or(0, |p| texts(&[&p[0], &p[1], &p[2]]))
            + self.set_number_col().map_or(0, Texts::held_bytes)
            + self.sender_keys.get().map_or(0, |keys| {
                keys.capacity() * size_of::<String>()
                    + keys.iter().map(String::capacity).sum::<usize>()
            })
            + self
                .names
                .as_ref()
                .map_or(0, |n| texts(&[&n.subject, &n.filename]))
            + test_bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<FileRow> {
        (0..40)
            .map(|i| FileRow {
                id: 160 + i,
                kind: 2,
                date: (i % 7 != 0).then_some(1_700_000_000 + i),
                bytes: (i % 3 == 0).then_some(i * 1_000_000_000),
                sender: (i % 5 != 0).then(|| format!("poster{} <p@x>", i % 4)),
                extension: Some("rar".into()),
                completeness: "unknown".into(),
                availability: if i == 9 { "available" } else { "unknown" }.into(),
                groups: if i % 6 == 0 {
                    vec![]
                } else {
                    vec![1, i % 2 + 2]
                },
                sets: if i % 4 == 0 { vec![] } else { vec![i / 8, 90] },
                ordinal: (i % 4 != 0).then_some(i),
                posted: (i % 3 != 0).then_some(if i % 2 == 0 { -1 } else { i * 77 }),
                subject: Some(format!("harbour walk [{i}/40] yenc")),
                filename: (i % 8 != 0).then(|| format!("Harbour {i:03}.rar")),
            })
            .collect()
    }

    #[test]
    fn a_part_is_the_same_after_it_was_written() {
        let rows = rows();
        let each: Vec<&FileRow> = rows.iter().collect();
        let all = Columns(31);
        let part = Part::new(160, &each, all);
        assert_eq!(part.columns(), all);
        let mut read = Part::read_first(&part.write_first()).unwrap();
        read.read_patterns(&part.write_patterns().unwrap()).unwrap();
        read.read_set_number(&part.write_set_number().unwrap())
            .unwrap();
        read.read_names(&part.write_names().unwrap()).unwrap();
        read.read_posted(&part.write_posted().unwrap()).unwrap();
        let back: Vec<FileRow> = (0..read.len()).map(|at| read.row(160, 2, at)).collect();
        assert_eq!(back, rows);
        let patterns = read.patterns.take().unwrap();
        assert_eq!(patterns, *part.patterns.as_ref().unwrap());
        read.add_patterns();
        assert_eq!(read.patterns.as_ref(), part.patterns.as_ref());
        let set_nums = read.set_number.take().unwrap();
        assert_eq!(set_nums, *part.set_number.as_ref().unwrap());
        read.add_set_number();
        assert_eq!(read.set_number.as_ref(), part.set_number.as_ref());
    }

    #[test]
    fn damaged_bytes_give_no_part() {
        let rows = rows();
        let each: Vec<&FileRow> = rows.iter().collect();
        let bytes = Part::new(160, &each, Columns::FIRST).write_first();
        assert!(Part::read_first(&bytes[..bytes.len() - 1]).is_none());
        for at in 0..bytes.len() {
            let mut damaged = bytes.clone();
            damaged[at] ^= 0x55;
            if let Some(part) = Part::read_first(&damaged) {
                (0..part.len()).for_each(|at| drop(part.row(0, 0, at)));
            }
        }
    }

    #[test]
    fn conditions_on_names_are_tested_once() {
        let rows = rows();
        let each: Vec<&FileRow> = rows.iter().collect();
        let mut part = Part::new(160, &each, Columns::FIRST.with(Columns::NAMES));
        let names = part.names.take().unwrap();
        let test = NameTest::Matches("harbour 0?7*rar".into());
        assert!(part.tested(false, &test).is_none());
        let found = part.test(&names, false, &test).unwrap();
        assert_eq!(
            (found.get(0), found.get(7), found.get(9)),
            (UNKNOWN, YES, NO)
        );
        // 007, 017, 027 and 037.
        assert_eq!((0..40).filter(|&at| found.get(at) == YES).count(), 4);
        assert!(part.tested(false, &test).is_some());
        assert!(part.tested(true, &test).is_none());
    }
}
