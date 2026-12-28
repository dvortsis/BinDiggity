//! Columns of a block: numbers in as few bytes as they need, and texts that are stored once.

use std::collections::HashMap;

/// Reads what [`Writer`] wrote. Every read can fail, because the bytes come from a file.
pub(super) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let (now, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(now)
    }

    pub fn u8(&mut self) -> Option<u8> {
        Some(self.bytes(1)?[0])
    }

    pub fn count(&mut self) -> Option<usize> {
        Some(u32::from_le_bytes(self.bytes(4)?.try_into().ok()?) as usize)
    }

    pub fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.bytes(8)?.try_into().ok()?))
    }
}

#[derive(Default)]
pub(super) struct Writer(pub Vec<u8>);

impl Writer {
    pub fn u8(&mut self, value: u8) {
        self.0.push(value);
    }

    /// A block has a few thousand files, and SQLite keeps no row over 1 GB.
    pub fn count(&mut self, value: usize) {
        self.0.extend_from_slice(&(value as u32).to_le_bytes());
    }

    pub fn i64(&mut self, value: i64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }
}

/// Numbers, some of which can be absent.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Ints {
    len: usize,
    /// Bytes for each number, or 0 when all are the same.
    width: usize,
    /// The number of all with width 0. Otherwise the smallest one, which has the code 1. The
    /// code 0 stands for an absent number.
    base: Option<i64>,
    data: Vec<u8>,
}

/// No block has as many files.
const MOST: usize = 1 << 20;
/// One byte tells whether the number is there, and the other eight are the number.
const WIDEST: usize = 9;

impl Ints {
    pub fn new(values: &[Option<i64>]) -> Self {
        let len = values.len();
        let first = values.first().copied().flatten();
        if values.iter().all(|v| *v == first) {
            return Self {
                len,
                base: first,
                ..Self::default()
            };
        }
        let known = || values.iter().flatten().copied();
        let least = known().min().unwrap_or(0);
        let most = known().max().unwrap_or(0);
        let width = match most.abs_diff(least).checked_add(1) {
            Some(..=0xff) => 1,
            Some(..=0xffff) => 2,
            Some(..=0xffff_ffff) => 4,
            Some(_) => 8,
            None => WIDEST,
        };
        let mut data = Vec::with_capacity(len * width);
        for value in values {
            if width == WIDEST {
                data.push(u8::from(value.is_some()));
                data.extend_from_slice(&value.unwrap_or(0).to_le_bytes());
            } else {
                let code = value.map_or(0, |v| v.abs_diff(least) + 1);
                data.extend_from_slice(&code.to_le_bytes()[..width]);
            }
        }
        Self {
            len,
            width,
            base: Some(least),
            data,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn get(&self, at: usize) -> Option<i64> {
        debug_assert!(at < self.len);
        let from = at * self.width;
        let code = match self.width {
            0 => return self.base,
            1 => u64::from(self.data[from]),
            2 => u64::from(u16::from_le_bytes([self.data[from], self.data[from + 1]])),
            WIDEST => {
                let bytes = self.data[from + 1..from + WIDEST].try_into().ok()?;
                return (self.data[from] != 0).then_some(i64::from_le_bytes(bytes));
            }
            width => {
                let mut bytes = [0; 8];
                bytes[..width].copy_from_slice(&self.data[from..from + width]);
                u64::from_le_bytes(bytes)
            }
        };
        let least = self.base.unwrap_or(0);
        code.checked_sub(1)
            .map(|above| least.wrapping_add_unsigned(above))
    }

    pub fn iter(&self) -> impl Iterator<Item = Option<i64>> + '_ {
        (0..self.len).map(|at| self.get(at))
    }

    pub fn write(&self, out: &mut Writer) {
        out.count(self.len);
        out.u8(self.width as u8);
        out.u8(u8::from(self.base.is_some()));
        out.i64(self.base.unwrap_or(0));
        out.0.extend_from_slice(&self.data);
    }

    pub fn read(from: &mut Reader<'_>) -> Option<Self> {
        let len = from.count()?;
        let width = usize::from(from.u8()?);
        let known = from.u8()? != 0;
        let base = from.i64()?;
        if len > MOST || !matches!(width, 0 | 1 | 2 | 4 | 8 | WIDEST) {
            return None;
        }
        Some(Self {
            len,
            width,
            base: known.then_some(base),
            data: from.bytes(len.checked_mul(width)?)?.to_vec(),
        })
    }

    pub fn held_bytes(&self) -> usize {
        self.data.len()
    }
}

/// A text for each file, or none. The same text is held once.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Texts {
    /// The place of each file's text in `ends`.
    pub index: Ints,
    /// Where each text ends in `all`.
    ends: Vec<u32>,
    all: String,
}

impl Texts {
    pub fn new<'a>(values: impl Iterator<Item = Option<&'a str>>) -> Self {
        let mut places: HashMap<&str, i64> = HashMap::new();
        let (mut ends, mut all) = (Vec::new(), String::new());
        let index: Vec<Option<i64>> = values
            .map(|value| {
                let value = value?;
                Some(*places.entry(value).or_insert_with(|| {
                    all.push_str(value);
                    ends.push(all.len() as u32);
                    ends.len() as i64 - 1
                }))
            })
            .collect();
        Self {
            index: Ints::new(&index),
            ends,
            all,
        }
    }

    /// How many different texts there are.
    pub fn count(&self) -> usize {
        self.ends.len()
    }

    /// One of the different texts.
    pub fn text(&self, place: usize) -> &str {
        let from = place.checked_sub(1).map_or(0, |before| self.ends[before]);
        &self.all[from as usize..self.ends[place] as usize]
    }

    pub fn place(&self, at: usize) -> Option<usize> {
        self.index.get(at).map(|place| place as usize)
    }

    pub fn get(&self, at: usize) -> Option<&str> {
        self.place(at).map(|place| self.text(place))
    }

    pub fn write(&self, out: &mut Writer) {
        self.index.write(out);
        out.count(self.ends.len());
        for end in &self.ends {
            out.count(*end as usize);
        }
        out.count(self.all.len());
        out.0.extend_from_slice(self.all.as_bytes());
    }

    pub fn read(from: &mut Reader<'_>) -> Option<Self> {
        let index = Ints::read(from)?;
        let count = from.count()?;
        let ends: Vec<u32> = from
            .bytes(count.checked_mul(4)?)?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|end| u32::from_le_bytes(*end))
            .collect();
        let len = from.count()?;
        let all = std::str::from_utf8(from.bytes(len)?).ok()?.to_owned();
        let ordered = ends.windows(2).all(|pair| pair[0] <= pair[1]);
        let inside = ends.iter().all(|&end| all.is_char_boundary(end as usize));
        let known = index
            .iter()
            .flatten()
            .all(|place| (0..count as i64).contains(&place));
        (ordered && inside && known).then_some(Self { index, ends, all })
    }

    pub fn held_bytes(&self) -> usize {
        self.index.held_bytes() + self.ends.len() * 4 + self.all.len()
    }
}

/// A list for each file. The same list is held once.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Lists<T> {
    pub index: Ints,
    pub all: Vec<T>,
}

impl<T: Clone + Eq + std::hash::Hash> Lists<T> {
    pub fn new<'a>(values: impl Iterator<Item = &'a T>) -> Self
    where
        T: 'a,
    {
        let mut places: HashMap<&T, i64> = HashMap::new();
        let mut all = Vec::new();
        let index: Vec<Option<i64>> = values
            .map(|value| {
                Some(*places.entry(value).or_insert_with(|| {
                    all.push(value.clone());
                    all.len() as i64 - 1
                }))
            })
            .collect();
        Self {
            index: Ints::new(&index),
            all,
        }
    }

    pub fn place(&self, at: usize) -> usize {
        self.index.get(at).unwrap_or(0) as usize
    }

    pub fn get(&self, at: usize) -> &T {
        &self.all[self.place(at)]
    }

    /// Whether every file has a list.
    pub fn is_sound(&self) -> bool {
        let count = self.all.len() as i64;
        (self.index.iter()).all(|place| place.is_some_and(|p| (0..count).contains(&p)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_any_size_come_back() {
        for values in [
            vec![],
            vec![None, None],
            vec![Some(7); 5],
            vec![Some(7), None, Some(7)],
            vec![Some(-3), Some(251), None],
            vec![Some(-3), Some(252)],
            vec![Some(0), Some(0xfffe), Some(0xffff), None],
            vec![Some(1_700_000_000), Some(1_800_000_000), None],
            vec![Some(-1), Some(i64::from(u32::MAX) + 5)],
            vec![Some(i64::MIN), Some(i64::MAX), None, Some(0)],
            vec![Some(i64::MIN), Some(i64::MAX - 1)],
        ] {
            let column = Ints::new(&values);
            let mut out = Writer::default();
            column.write(&mut out);
            let read = Ints::read(&mut Reader(&out.0)).unwrap();
            assert_eq!(read.iter().collect::<Vec<_>>(), values);
            assert_eq!(read, column);
            assert!(
                Ints::read(&mut Reader(&out.0[..out.0.len() - 1])).is_none() || values.is_empty()
            );
        }
    }

    #[test]
    fn texts_are_held_once() {
        let values = [Some("ä"), None, Some(""), Some("b"), Some("ä")];
        let column = Texts::new(values.into_iter());
        assert_eq!(column.count(), 3);
        let mut out = Writer::default();
        column.write(&mut out);
        let read = Texts::read(&mut Reader(&out.0)).unwrap();
        assert_eq!((0..5).map(|at| read.get(at)).collect::<Vec<_>>(), values);
        // Bytes that were damaged never reach a list.
        for at in 0..out.0.len() {
            let mut damaged = out.0.clone();
            damaged[at] ^= 0xff;
            if let Some(read) = Texts::read(&mut Reader(&damaged)) {
                assert!((0..read.index.len()).filter_map(|at| read.get(at)).count() <= 5);
            }
        }
    }
}
