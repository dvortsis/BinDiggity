//! Memory-budgeted exact high-cardinality aggregation with deterministic sorted-run spill.
//!
//! Replaces the `MAX_DISTINCT = 1_000_000` mid-scan singleton pruning bug (`L4` / `B4`),
//! which could silently lose or undercount keys that appeared once before pruning and
//! again afterward.
//!
//! Design:
//! - Accumulates `(canonical_key, Tally)` in memory up to `memory_limit_bytes`.
//! - When the byte threshold is reached, sorts the accumulated entries by canonical key
//!   and flushes an opaque run file to [`ScratchSpace`] (on the approved private/catalog
//!   volume, reserving space fail-closed before writing).
//! - Merges all flushed runs + remaining in-memory entries via a deterministic k-way
//!   `BinaryHeap` merge so every repeated key across any run boundary is summed exactly.
//! - Supports bounded top-K extraction or full exact iteration without holding unbounded
//!   duplicate maps in memory.

use super::{
    repository::persistence,
    resources::{ScratchFile, ScratchReservation, ScratchSpace},
};
use bindiggity_contracts::ContractError;
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BinaryHeap, HashMap},
    io::{BufReader, BufWriter, Read, Write},
    sync::Arc,
};

/// Default in-memory accumulator ceiling before spilling a sorted run.
pub const DEFAULT_TALLY_MEMORY_BYTES: usize = 64 << 20;

/// Exact tally payload serialized into sorted spill runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExactEntry {
    pub files: u64,
    pub bytes: u64,
    pub estimated: u64,
    pub unknown_sizes: u64,
    pub latest: Option<i64>,
    /// Deterministic best sender display label observed for this canonical key (if any).
    pub label: Option<String>,
}

impl ExactEntry {
    pub fn merge(&mut self, other: &Self) {
        self.files = self.files.saturating_add(other.files);
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.estimated = self.estimated.saturating_add(other.estimated);
        self.unknown_sizes = self.unknown_sizes.saturating_add(other.unknown_sizes);
        self.latest = self.latest.max(other.latest);
        if let Some(cand) = &other.label {
            match &self.label {
                None => self.label = Some(cand.clone()),
                Some(old) if cand < old => self.label = Some(cand.clone()),
                _ => {}
            }
        }
    }

    fn approx_bytes(&self, key: &str) -> usize {
        size_of::<Self>() + key.len() + self.label.as_ref().map_or(0, String::len) + 64 // map node & overhead estimate
    }
}

/// Canonical aggregation key distinguishing NULL, set IDs, and text values unambiguously.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TallyKey {
    Null,
    Set(i64),
    Text(String),
}

impl TallyKey {
    fn tag(&self) -> u8 {
        match self {
            Self::Null => 0,
            Self::Set(_) => 1,
            Self::Text(_) => 2,
        }
    }

    fn approx_len(&self) -> usize {
        match self {
            Self::Null => 1,
            Self::Set(_) => 9,
            Self::Text(s) => 5 + s.len(),
        }
    }
}

fn write_opt_str(w: &mut impl Write, s: Option<&str>) -> std::io::Result<()> {
    match s {
        None => w.write_all(&[0]),
        Some(s) => {
            w.write_all(&[1])?;
            let bytes = s.as_bytes();
            w.write_all(&(bytes.len() as u32).to_le_bytes())?;
            w.write_all(bytes)
        }
    }
}

fn read_opt_str(r: &mut impl Read) -> std::io::Result<Option<String>> {
    let mut tag = [0u8; 1];
    r.read_exact(&mut tag)?;
    if tag[0] == 0 {
        return Ok(None);
    }
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    let s = String::from_utf8(buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok(Some(s))
}

fn write_record(w: &mut impl Write, key: &TallyKey, e: &ExactEntry) -> std::io::Result<()> {
    w.write_all(&[key.tag()])?;
    match key {
        TallyKey::Null => {}
        TallyKey::Set(id) => w.write_all(&id.to_le_bytes())?,
        TallyKey::Text(s) => {
            let bytes = s.as_bytes();
            w.write_all(&(bytes.len() as u32).to_le_bytes())?;
            w.write_all(bytes)?;
        }
    }
    w.write_all(&e.files.to_le_bytes())?;
    w.write_all(&e.bytes.to_le_bytes())?;
    w.write_all(&e.estimated.to_le_bytes())?;
    w.write_all(&e.unknown_sizes.to_le_bytes())?;
    match e.latest {
        None => w.write_all(&[0])?,
        Some(ts) => {
            w.write_all(&[1])?;
            w.write_all(&ts.to_le_bytes())?;
        }
    }
    write_opt_str(w, e.label.as_deref())
}

fn read_record(r: &mut impl Read) -> std::io::Result<Option<(TallyKey, ExactEntry)>> {
    let mut tag = [0u8; 1];
    match r.read_exact(&mut tag) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let key = match tag[0] {
        0 => TallyKey::Null,
        1 => {
            let mut b = [0u8; 8];
            r.read_exact(&mut b)?;
            TallyKey::Set(i64::from_le_bytes(b))
        }
        2 => {
            let mut len_buf = [0u8; 4];
            r.read_exact(&mut len_buf)?;
            let len = u32::from_le_bytes(len_buf) as usize;
            let mut buf = vec![0u8; len];
            r.read_exact(&mut buf)?;
            let s = String::from_utf8(buf)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            TallyKey::Text(s)
        }
        other => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("invalid spill key tag {other}"),
            ));
        }
    };
    let mut u64_buf = [0u8; 8];
    let mut read_u64 = |r: &mut dyn Read| -> std::io::Result<u64> {
        r.read_exact(&mut u64_buf)?;
        Ok(u64::from_le_bytes(u64_buf))
    };
    let files = read_u64(r)?;
    let bytes = read_u64(r)?;
    let estimated = read_u64(r)?;
    let unknown_sizes = read_u64(r)?;
    let mut has_latest = [0u8; 1];
    r.read_exact(&mut has_latest)?;
    let latest = if has_latest[0] == 1 {
        let mut ts = [0u8; 8];
        r.read_exact(&mut ts)?;
        Some(i64::from_le_bytes(ts))
    } else {
        None
    };
    let label = read_opt_str(r)?;
    Ok(Some((
        key,
        ExactEntry {
            files,
            bytes,
            estimated,
            unknown_sizes,
            latest,
            label,
        },
    )))
}

struct HeapItem {
    key: TallyKey,
    entry: ExactEntry,
    source: usize,
}

impl PartialEq for HeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.source == other.source
    }
}
impl Eq for HeapItem {}
impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        // Reverse ordering so BinaryHeap behaves as a min-heap over TallyKey.
        other
            .key
            .cmp(&self.key)
            .then_with(|| other.source.cmp(&self.source))
    }
}

/// Exact accumulator that spills sorted runs to contained scratch storage when its
/// byte budget is exceeded. Never discards singletons before final merge.
pub struct ExactTally {
    map: HashMap<TallyKey, ExactEntry>,
    mem_bytes: usize,
    mem_limit: usize,
    scratch: Option<Arc<ScratchSpace>>,
    runs: Vec<(ScratchFile, ScratchReservation)>,
}

impl ExactTally {
    pub fn new(mem_limit: usize, scratch: Option<Arc<ScratchSpace>>) -> Self {
        Self {
            map: HashMap::new(),
            mem_bytes: 0,
            mem_limit: mem_limit.max(1024),
            scratch,
            runs: Vec::new(),
        }
    }

    pub fn add(
        &mut self,
        key: TallyKey,
        bytes: Option<i64>,
        posted: Option<i64>,
        date: Option<i64>,
        label: Option<&str>,
    ) -> Result<(), ContractError> {
        if let Some(entry) = self.map.get_mut(&key) {
            entry.files = entry.files.saturating_add(1);
            entry.unknown_sizes += u64::from(bytes.or(posted).is_none());
            entry.bytes = entry.bytes.saturating_add(bytes.unwrap_or(0) as u64);
            entry.estimated = entry.estimated.saturating_add(posted.unwrap_or(0) as u64);
            entry.latest = entry.latest.max(date);
            if let Some(cand) = label {
                match &entry.label {
                    None => {
                        self.mem_bytes += cand.len();
                        entry.label = Some(cand.to_owned());
                    }
                    Some(old) if cand < old.as_str() => {
                        self.mem_bytes = self.mem_bytes.saturating_sub(old.len()) + cand.len();
                        entry.label = Some(cand.to_owned());
                    }
                    _ => {}
                }
            }
        } else {
            let entry = ExactEntry {
                files: 1,
                bytes: bytes.unwrap_or(0) as u64,
                estimated: posted.unwrap_or(0) as u64,
                unknown_sizes: u64::from(bytes.or(posted).is_none()),
                latest: date,
                label: label.map(str::to_owned),
            };
            self.mem_bytes += entry.approx_bytes(match &key {
                TallyKey::Text(s) => s.as_str(),
                _ => "",
            });
            self.map.insert(key, entry);
        }
        if self.mem_bytes >= self.mem_limit && self.scratch.is_some() {
            self.flush_run()?;
        }
        Ok(())
    }

    pub fn spilled(&self) -> bool {
        !self.runs.is_empty()
    }

    /// Merges a pre-aggregated [`ExactEntry`] into this accumulator, spilling when over budget.
    pub fn merge_entry(&mut self, key: TallyKey, entry: ExactEntry) -> Result<(), ContractError> {
        if let Some(existing) = self.map.get_mut(&key) {
            existing.merge(&entry);
        } else {
            self.mem_bytes += entry.approx_bytes(match &key {
                TallyKey::Text(s) => s.as_str(),
                _ => "",
            });
            self.map.insert(key, entry);
        }
        if self.mem_bytes >= self.mem_limit && self.scratch.is_some() {
            self.flush_run()?;
        }
        Ok(())
    }

    /// Sorts the in-memory accumulator and flushes it to a contained scratch run file.
    pub fn flush_run(&mut self) -> Result<(), ContractError> {
        if self.map.is_empty() {
            return Ok(());
        }
        let Some(scratch) = &self.scratch else {
            return Err(ContractError::Persistence(
                "ResourcePressure: exact grouping exceeded memory budget without scratch storage"
                    .into(),
            ));
        };
        // Reserve disk space fail-closed (2x estimate covers run + merge headroom).
        let est_bytes: u64 = self
            .map
            .iter()
            .map(|(k, e)| {
                (k.approx_len() + 40 + e.label.as_ref().map_or(0, |s| s.len() + 5)) as u64
            })
            .sum();
        let reservation = scratch.try_reserve(est_bytes.saturating_mul(2).max(4096))?;
        let mut run = scratch.create_run_file("tally")?;
        let sorted: BTreeMap<TallyKey, ExactEntry> =
            std::mem::take(&mut self.map).into_iter().collect();
        self.mem_bytes = 0;
        {
            let mut w = BufWriter::new(run.file_mut());
            for (key, entry) in &sorted {
                write_record(&mut w, key, entry).map_err(persistence)?;
            }
            w.flush().map_err(persistence)?;
        }
        run.close_writer();
        self.runs.push((run, reservation));
        Ok(())
    }

    /// Consumes all in-memory + spilled runs, invoking `visit` once per unique canonical key
    /// in ascending key order with its exact merged [`ExactEntry`]. Deletes run files on drop.
    pub fn finish_each(
        mut self,
        check: &mut dyn FnMut() -> Result<(), ContractError>,
        mut visit: impl FnMut(TallyKey, ExactEntry) -> Result<(), ContractError>,
    ) -> Result<(), ContractError> {
        if self.runs.is_empty() {
            let mut sorted: Vec<(TallyKey, ExactEntry)> = self.map.into_iter().collect();
            sorted.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            for (i, (k, e)) in sorted.into_iter().enumerate() {
                if i.is_multiple_of(4096) {
                    check()?;
                }
                visit(k, e)?;
            }
            return Ok(());
        }
        if !self.map.is_empty() {
            self.flush_run()?;
        }
        let mut readers: Vec<BufReader<std::fs::File>> = Vec::with_capacity(self.runs.len());
        for (run, _) in &self.runs {
            readers.push(BufReader::new(run.reopen_read()?));
        }
        let mut heap: BinaryHeap<HeapItem> = BinaryHeap::with_capacity(readers.len());
        for (idx, reader) in readers.iter_mut().enumerate() {
            if let Some((key, entry)) = read_record(reader).map_err(persistence)? {
                heap.push(HeapItem {
                    key,
                    entry,
                    source: idx,
                });
            }
        }
        let mut current: Option<(TallyKey, ExactEntry)> = None;
        // Count input records, including duplicates that never reach the visitor.
        let mut processed = 0usize;
        while let Some(item) = heap.pop() {
            if processed.is_multiple_of(4096) {
                check()?;
            }
            processed += 1;
            if let Some((key, entry)) =
                read_record(&mut readers[item.source]).map_err(persistence)?
            {
                heap.push(HeapItem {
                    key,
                    entry,
                    source: item.source,
                });
            }
            match &mut current {
                Some((ck, ce)) if *ck == item.key => ce.merge(&item.entry),
                _ => {
                    if let Some((ck, ce)) = current.replace((item.key, item.entry)) {
                        visit(ck, ce)?;
                    }
                }
            }
        }
        if let Some((ck, ce)) = current {
            visit(ck, ce)?;
        }
        // Explicitly drop runs before returning so scratch files and reservations clear at once.
        drop(readers);
        drop(self.runs);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::unique_temp_dir;
    use super::*;

    #[test]
    fn spilled_merge_checks_again_before_finishing_large_runs() {
        let dir = unique_temp_dir("exact_tally_cancel");
        let scratch = Arc::new(ScratchSpace::new(&dir));
        let mut tally = ExactTally::new(128 << 10, Some(scratch.clone()));
        for id in 0..8200 {
            tally
                .add(TallyKey::Set(id), None, None, None, None)
                .unwrap();
        }
        assert!(tally.spilled());
        let mut checks = 0;
        let mut visited = 0;
        let result = tally.finish_each(
            &mut || {
                checks += 1;
                if checks == 2 {
                    return Err(persistence("cancelled"));
                }
                Ok(())
            },
            |_, _| {
                visited += 1;
                Ok(())
            },
        );
        assert!(result.is_err());
        assert!((1..=4096).contains(&visited));
        assert_eq!(scratch.reserved_bytes(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn repeat_straddling_across_multiple_spill_runs_stays_exact() {
        let dir = unique_temp_dir("exact_tally_spill");
        let scratch = Arc::new(ScratchSpace::new(&dir));
        // Tiny memory ceiling forces dozens of sorted run flushes.
        let mut tally = ExactTally::new(1024, Some(scratch.clone()));
        // Key "target" appears first, in the middle, and last across runs.
        tally
            .add(
                TallyKey::Text("target".into()),
                Some(100),
                None,
                Some(10),
                Some("Z"),
            )
            .unwrap();
        for i in 0..200 {
            tally
                .add(
                    TallyKey::Text(format!("unique-{i:04}-padding-to-force-spill")),
                    Some(1),
                    None,
                    Some(i),
                    None,
                )
                .unwrap();
        }
        tally
            .add(
                TallyKey::Text("target".into()),
                Some(250),
                None,
                Some(999),
                Some("A"),
            )
            .unwrap();
        assert!(tally.spilled(), "should have spilled multiple sorted runs");

        let mut seen_total = 0usize;
        let mut target_entry = None;
        tally
            .finish_each(&mut || Ok(()), |key, entry| {
                seen_total += 1;
                if key == TallyKey::Text("target".into()) {
                    target_entry = Some(entry);
                }
                Ok(())
            })
            .unwrap();

        assert_eq!(seen_total, 201, "no singleton may be lost");
        let target = target_entry.expect("target must survive spill merge");
        assert_eq!(target.files, 2);
        assert_eq!(target.bytes, 350);
        assert_eq!(target.latest, Some(999));
        assert_eq!(target.label.as_deref(), Some("A"));
        assert_eq!(scratch.reserved_bytes(), 0, "all reservations released");
        let _ = std::fs::remove_dir_all(dir);
    }
}
