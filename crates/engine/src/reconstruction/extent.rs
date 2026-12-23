use super::{DecodeError, Part, Result, file_crc32_matches};
use std::{
    collections::{BTreeMap, HashMap},
    io::Write,
    ops::Range,
};

pub type VariantId = usize;

#[derive(Debug)]
pub struct Extent {
    pub variant_id: VariantId,
    pub range_start: u64,
    pub range_end: u64,
    pub blake3_hex: String,
    pub crc32_valid: bool,
}

#[derive(Default)]
struct Variant {
    // Non-overlapping byte runs; aliases and partial overlaps share these bytes.
    runs: BTreeMap<u64, Vec<u8>>,
    messages: HashMap<String, Extent>,
    covered: u64,
    file_crc: Option<u32>,
}

impl Variant {
    fn identical(&self, id: &str, range: &Range<u64>, hash: &str) -> bool {
        self.messages.get(id).is_some_and(|e| {
            e.range_start == range.start && e.range_end == range.end && e.blake3_hex == hash
        })
    }

    /// Return uncovered ranges, or None if any intersecting bytes disagree.
    fn gaps(&self, range: &Range<u64>, data: &[u8]) -> Option<Vec<Range<u64>>> {
        let mut gaps = Vec::new();
        let mut pos = range.start;
        let first = self
            .runs
            .range(..=pos)
            .next_back()
            .map_or(pos, |(&key, _)| key);
        for (&start, bytes) in self.runs.range(first..range.end) {
            let end = start + bytes.len() as u64;
            if end <= pos {
                continue;
            }
            if pos < start {
                gaps.push(pos..start);
            }
            let overlap = pos.max(start)..range.end.min(end);
            if slice(data, range.start, &overlap) != slice(bytes, start, &overlap) {
                return None;
            }
            pos = overlap.end;
        }
        if pos < range.end {
            gaps.push(pos..range.end);
        }
        Some(gaps)
    }
}

fn slice<'a>(bytes: &'a [u8], base: u64, range: &Range<u64>) -> &'a [u8] {
    &bytes[(range.start - base) as usize..(range.end - base) as usize]
}

pub struct ExtentMap {
    expected_size: u64,
    variants: Vec<Variant>,
}

impl ExtentMap {
    pub fn new(expected_size: u64) -> Self {
        Self {
            expected_size,
            variants: vec![Variant::default()],
        }
    }

    /// Start with variant 0. A conflict creates an isolated branch containing
    /// only the new evidence. Callers can direct later fills to the returned ID.
    pub fn insert(
        &mut self,
        target: VariantId,
        message_id: &str,
        part: &Part,
        bytes: &[u8],
    ) -> Result<VariantId> {
        let range = &part.range;
        if part.file_size != self.expected_size
            || range.end > self.expected_size
            || range.end.checked_sub(range.start) != Some(bytes.len() as u64)
            || (bytes.is_empty() && self.expected_size != 0)
        {
            return Err(DecodeError::Bounds);
        }
        if message_id.is_empty() {
            return Err(DecodeError::Format);
        }
        if part
            .part_crc32
            .is_some_and(|crc| crc32fast::hash(bytes) != crc)
        {
            return Err(DecodeError::Checksum);
        }
        let hash = blake3::hash(bytes).to_hex().to_string();
        let v = self.variants.get(target).ok_or(DecodeError::Variant)?;
        let compatible_crc =
            |v: &Variant| v.file_crc.zip(part.file_crc32).is_none_or(|(a, b)| a == b);
        let same_message = |v: &Variant| v.identical(message_id, range, &hash);
        let compatible =
            compatible_crc(v) && (!v.messages.contains_key(message_id) || same_message(v));
        let gaps = compatible.then(|| v.gaps(range, bytes)).flatten();
        let (id, gaps) = if let Some(gaps) = gaps {
            (target, gaps)
        } else if let Some(id) = self
            .variants
            .iter()
            .position(|v| compatible_crc(v) && same_message(v))
        {
            (id, Vec::new())
        } else {
            (
                self.variants.len(),
                std::iter::once(range.clone()).collect(),
            )
        };
        let mut fresh = Variant::default();
        let v = self.variants.get_mut(id).unwrap_or(&mut fresh);
        let crc = part.file_crc32.or(v.file_crc);
        let mut covered = v.covered;
        for gap in &gaps {
            covered += gap.end - gap.start;
            v.runs
                .insert(gap.start, slice(bytes, range.start, gap).to_vec());
        }
        if covered == self.expected_size
            && let Some(expected) = crc
        {
            let mut digest = crc32fast::Hasher::new();
            for bytes in v.runs.values() {
                digest.update(bytes);
            }
            if !file_crc32_matches(expected, digest.finalize()) {
                for gap in gaps {
                    v.runs.remove(&gap.start);
                }
                return Err(DecodeError::Checksum);
            }
        }
        v.covered = covered;
        v.file_crc = crc;
        let info = v
            .messages
            .entry(message_id.to_owned())
            .or_insert_with(|| Extent {
                variant_id: id,
                range_start: range.start,
                range_end: range.end,
                blake3_hex: hash,
                crc32_valid: false,
            });
        info.crc32_valid |= part.part_crc32.is_some();
        if id == self.variants.len() {
            self.variants.push(fresh);
        }
        Ok(id)
    }

    pub fn extent(&self, id: VariantId, message_id: &str) -> Option<&Extent> {
        self.variants.get(id)?.messages.get(message_id)
    }

    pub fn is_variant_complete(&self, id: VariantId) -> bool {
        self.variants
            .get(id)
            .is_some_and(|v| !v.messages.is_empty() && v.covered == self.expected_size)
    }

    pub fn is_structurally_complete(&self) -> bool {
        (0..self.variants.len())
            .filter(|&id| self.is_variant_complete(id))
            .take(2)
            .count()
            == 1
    }

    pub fn write_variant(&self, id: VariantId, mut output: impl Write) -> Result<()> {
        if !self.is_variant_complete(id) {
            return Err(DecodeError::Bounds);
        }
        for bytes in self.variants[id].runs.values() {
            output.write_all(bytes)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: u64 = 100;

    fn file() -> Vec<u8> {
        (0..SIZE as u8).map(|b| b.wrapping_mul(37)).collect()
    }

    fn part(range: Range<u64>, bytes: &[u8], file_crc32: Option<u32>) -> Part {
        Part {
            file_size: SIZE,
            range,
            name: b"file.bin".to_vec(),
            part_crc32: Some(crc32fast::hash(bytes)),
            file_crc32,
        }
    }

    fn fill(map: &mut ExtentMap, target: VariantId, id: &str, data: &[u8], range: Range<u64>) {
        let bytes = &data[range.start as usize..range.end as usize];
        map.insert(target, id, &part(range, bytes, None), bytes)
            .unwrap();
    }

    fn written(map: &ExtentMap, id: VariantId) -> Vec<u8> {
        let mut out = Vec::new();
        map.write_variant(id, &mut out).unwrap();
        out
    }

    #[test]
    fn out_of_order_parts_fill_one_variant_gap_free() {
        let data = file();
        let mut map = ExtentMap::new(SIZE);
        fill(&mut map, 0, "<b@x>", &data, 50..100);
        assert!(!map.is_structurally_complete());
        assert!(matches!(
            map.write_variant(0, Vec::new()),
            Err(DecodeError::Bounds)
        ));

        fill(&mut map, 0, "<a@x>", &data, 0..50);
        assert!(map.is_structurally_complete());
        assert_eq!(written(&map, 0), data);

        let extent = map.extent(0, "<b@x>").unwrap();
        assert_eq!((extent.range_start, extent.range_end), (50, 100));
        assert_eq!(extent.variant_id, 0);
        assert!(extent.crc32_valid);
        assert_eq!(
            extent.blake3_hex,
            blake3::hash(&data[50..]).to_hex().to_string()
        );
    }

    #[test]
    fn interior_gap_is_not_structurally_complete() {
        let data = file();
        let mut map = ExtentMap::new(SIZE);
        fill(&mut map, 0, "<a@x>", &data, 0..40);
        fill(&mut map, 0, "<c@x>", &data, 60..100);
        assert!(!map.is_variant_complete(0));
        assert!(!map.is_structurally_complete());
        fill(&mut map, 0, "<b@x>", &data, 40..60);
        assert!(map.is_structurally_complete());
    }

    #[test]
    fn conflicting_payloads_for_one_message_id_are_isolated_variants() {
        let data = file();
        let mut alt = data.clone();
        alt[10] ^= 0xff;
        let mut map = ExtentMap::new(SIZE);

        fill(&mut map, 0, "<a@x>", &data, 0..50);
        let alt_part = part(0..50, &alt[..50], None);
        assert_eq!(map.insert(0, "<a@x>", &alt_part, &alt[..50]).unwrap(), 1);
        // Replays land on the variant that already holds that exact evidence.
        assert_eq!(map.insert(0, "<a@x>", &alt_part, &alt[..50]).unwrap(), 1);
        let original_part = part(0..50, &data[..50], None);
        assert_eq!(
            map.insert(1, "<a@x>", &original_part, &data[..50]).unwrap(),
            0
        );
        assert_eq!(map.variants.len(), 2);

        let original = map.extent(0, "<a@x>").unwrap();
        let conflict = map.extent(1, "<a@x>").unwrap();
        assert_eq!(
            original.blake3_hex,
            blake3::hash(&data[..50]).to_hex().to_string()
        );
        assert_eq!(
            conflict.blake3_hex,
            blake3::hash(&alt[..50]).to_hex().to_string()
        );
        assert_eq!(conflict.variant_id, 1);
        // The conflicting branch holds only its own evidence.
        assert!(map.variants[1].messages.len() == 1 && map.variants[1].covered == 50);
        assert!(!map.is_structurally_complete());

        fill(&mut map, 0, "<b@x>", &data, 50..100);
        assert!(map.is_variant_complete(0));
        assert!(!map.is_variant_complete(1));
        assert!(map.is_structurally_complete());
        assert_eq!(written(&map, 0), data);

        // Two independently complete variants are ambiguous, not complete.
        fill(&mut map, 1, "<b@x>", &data, 50..100);
        assert!(map.is_variant_complete(1));
        assert!(!map.is_structurally_complete());
        assert_eq!(written(&map, 1), alt);
        assert_eq!(written(&map, 0), data);
    }

    #[test]
    fn overlapping_disagreement_from_another_message_is_isolated() {
        let data = file();
        let mut alt = data.clone();
        alt[45] ^= 0x01;
        let mut map = ExtentMap::new(SIZE);
        fill(&mut map, 0, "<a@x>", &data, 0..60);
        let conflict = part(40..100, &alt[40..], None);
        assert_eq!(map.insert(0, "<b@x>", &conflict, &alt[40..]).unwrap(), 1);
        assert!(map.extent(0, "<b@x>").is_none());
        assert_eq!(map.variants[1].covered, 60);

        fill(&mut map, 0, "<c@x>", &data, 40..100);
        assert!(map.is_structurally_complete());
        assert_eq!(written(&map, 0), data);
    }

    #[test]
    fn agreeing_overlaps_and_aliases_count_coverage_once() {
        let data = file();
        let mut map = ExtentMap::new(SIZE);
        fill(&mut map, 0, "<a@x>", &data, 0..60);
        fill(&mut map, 0, "<alias@x>", &data, 20..60);
        assert_eq!(map.variants[0].covered, 60);
        fill(&mut map, 0, "<b@x>", &data, 40..100);
        assert_eq!(map.variants[0].covered, SIZE);
        assert_eq!(map.variants.len(), 1);
        assert!(map.is_structurally_complete());
        assert_eq!(written(&map, 0), data);
    }

    #[test]
    fn identical_replay_is_idempotent() {
        let data = file();
        let mut map = ExtentMap::new(SIZE);
        fill(&mut map, 0, "<a@x>", &data, 0..50);
        fill(&mut map, 0, "<a@x>", &data, 0..50);
        assert_eq!(map.variants.len(), 1);
        assert_eq!(map.variants[0].covered, 50);
        assert_eq!(map.variants[0].messages.len(), 1);
    }

    #[test]
    fn part_crc_mismatch_is_rejected_without_recording_evidence() {
        let data = file();
        let mut map = ExtentMap::new(SIZE);
        let mut bad = part(0..50, &data[..50], None);
        bad.part_crc32 = bad.part_crc32.map(|crc| crc ^ 1);
        assert!(matches!(
            map.insert(0, "<a@x>", &bad, &data[..50]),
            Err(DecodeError::Checksum)
        ));
        assert!(map.variants[0].messages.is_empty());
        assert_eq!(map.variants[0].covered, 0);
    }

    #[test]
    fn file_crc_is_verified_over_the_assembled_variant() {
        let data = file();
        let crc = crc32fast::hash(&data);
        let insert = |map: &mut ExtentMap, id: &str, range: Range<u64>, file_crc| {
            let bytes = &data[range.start as usize..range.end as usize];
            map.insert(0, id, &part(range, bytes, Some(file_crc)), bytes)
        };

        let mut map = ExtentMap::new(SIZE);
        insert(&mut map, "<a@x>", 0..50, crc).unwrap();
        insert(&mut map, "<b@x>", 50..100, crc).unwrap();
        assert!(map.is_structurally_complete());

        let mut map = ExtentMap::new(SIZE);
        insert(&mut map, "<a@x>", 0..50, crc ^ 1).unwrap();
        assert!(matches!(
            insert(&mut map, "<b@x>", 50..100, crc ^ 1),
            Err(DecodeError::Checksum)
        ));
        assert!(!map.is_structurally_complete());
        assert_eq!(map.variants[0].covered, 50);
        assert!(map.extent(0, "<b@x>").is_none());

        // Every bit flipped is the same checksum without its final inversion.
        let mut flipped = ExtentMap::new(SIZE);
        insert(&mut flipped, "<a@x>", 0..50, !crc).unwrap();
        insert(&mut flipped, "<b@x>", 50..100, !crc).unwrap();
        assert!(flipped.is_structurally_complete());

        // Evidence declaring a different whole-file CRC never merges.
        assert_eq!(insert(&mut map, "<b@x>", 50..100, crc).unwrap(), 1);
        assert!(!map.is_structurally_complete());
    }

    #[test]
    fn bounds_and_identity_are_enforced() {
        let data = file();
        let mut map = ExtentMap::new(SIZE);
        let bytes = &data[..50];

        let mut wrong_size = part(0..50, bytes, None);
        wrong_size.file_size = SIZE + 1;
        assert!(matches!(
            map.insert(0, "<a@x>", &wrong_size, bytes),
            Err(DecodeError::Bounds)
        ));

        let past_end = part(60..110, bytes, None);
        assert!(matches!(
            map.insert(0, "<a@x>", &past_end, bytes),
            Err(DecodeError::Bounds)
        ));

        let short = part(0..51, bytes, None);
        assert!(matches!(
            map.insert(0, "<a@x>", &short, bytes),
            Err(DecodeError::Bounds)
        ));

        let ok = part(0..50, bytes, None);
        assert!(matches!(
            map.insert(0, "", &ok, bytes),
            Err(DecodeError::Format)
        ));
        assert!(matches!(
            map.insert(5, "<a@x>", &ok, bytes),
            Err(DecodeError::Variant)
        ));
        assert!(map.extent(5, "<a@x>").is_none());
        assert!(!map.is_variant_complete(5));
        assert!(matches!(
            map.write_variant(5, Vec::new()),
            Err(DecodeError::Bounds)
        ));
    }
}
