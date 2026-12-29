//! Block-relative membership masks, density-adaptive candidate intersection,
//! and budgeted branch block-presence directories for fast expansion over 1M–40M files.
//!
//! All offsets are block-relative `Part::id` values in `0..8192` (never content-type
//! Part row indices, which can shift across insertions/deletions/reclassifications).
//! every directory/mask carries explicit coverage/completeness semantics and fails
//! open (missing or evicted = scan normally).
#![allow(dead_code)]

use std::collections::HashMap;

/// Production block width (`1 << 13 = 8,192`), matching `super::BLOCK`.
pub(super) const MASK_WORDS: usize = 128; // 128 * 64 = 8,192 bits = 1,024 bytes
/// Crossover between sparse `Vec<u16>` (2 bytes each) and 1,024-byte dense bitmap.
pub(super) const SPARSE_CROSSOVER: usize = 512;

/// Compact set of block-relative IDs within one `8,192`-ID block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum BlockMask {
    Sparse(Vec<u16>),
    Dense(Box<[u64; MASK_WORDS]>),
}

impl BlockMask {
    /// Builds a mask from sorted, deduplicated block-relative offsets in `0..8192`.
    pub fn from_sorted_offsets(offsets: Vec<u16>) -> Self {
        if offsets.len() <= SPARSE_CROSSOVER {
            Self::Sparse(offsets)
        } else {
            let mut bits = Box::new([0u64; MASK_WORDS]);
            for off in offsets {
                let idx = off as usize;
                bits[idx / 64] |= 1u64 << (idx % 64);
            }
            Self::Dense(bits)
        }
    }

    pub fn held_bytes(&self) -> usize {
        match self {
            Self::Sparse(v) => v.capacity() * size_of::<u16>(),
            Self::Dense(_) => MASK_WORDS * size_of::<u64>(),
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::Sparse(v) => v.is_empty(),
            Self::Dense(bits) => bits.iter().all(|&w| w == 0),
        }
    }

    #[inline]
    pub fn contains(&self, offset: u16) -> bool {
        match self {
            Self::Sparse(v) => v.binary_search(&offset).is_ok(),
            Self::Dense(bits) => {
                let idx = offset as usize;
                (bits[idx / 64] & (1u64 << (idx % 64))) != 0
            }
        }
    }
}

/// Density-adaptive intersection between strictly ascending packed `Part` block-relative
/// IDs and a sorted slice of candidate global file IDs falling in `[block_base, block_base + block_len)`.
///
/// Chooses:
/// - **Binary / galloping search** when candidates are sparse relative to `part_len`
/// - **Monotonic merge** when candidates are moderately dense
/// - **Direct check** avoiding full `0..part_len` allocation in every case
pub(super) fn intersect_sorted_candidates(
    block_base: i64,
    part_len: usize,
    mut id_at: impl FnMut(usize) -> i64,
    candidates: &[i64],
) -> Vec<u32> {
    if part_len == 0 || candidates.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(candidates.len().min(part_len));
    // Sparse: binary search / galloping into packed IDs (`~13` probes vs up to 8,192 scan).
    if candidates.len().saturating_mul(12) < part_len {
        let mut lo = 0usize;
        for &cand in candidates {
            let target = cand - block_base;
            if target < 0 {
                continue;
            }
            // Galloping forward from `lo` preserves O(k log(n/k)) worst case.
            let mut step = 1usize;
            let mut hi = lo;
            while hi < part_len && id_at(hi) < target {
                lo = hi + 1;
                hi = lo.saturating_add(step);
                step = step.saturating_mul(2);
            }
            let mut left = lo;
            let mut right = hi.min(part_len);
            while left < right {
                let mid = left + (right - left) / 2;
                let v = id_at(mid);
                if v < target {
                    left = mid + 1;
                } else {
                    right = mid;
                }
            }
            if left < part_len && id_at(left) == target {
                out.push(left as u32);
                lo = left + 1;
            } else {
                lo = left;
            }
        }
        return out;
    }

    // Moderate/dense: single monotonic two-pointer merge.
    let (mut p, mut c) = (0usize, 0usize);
    while p < part_len && c < candidates.len() {
        let pid = id_at(p);
        let cid = candidates[c] - block_base;
        match pid.cmp(&cid) {
            std::cmp::Ordering::Less => p += 1,
            std::cmp::Ordering::Greater => c += 1,
            std::cmp::Ordering::Equal => {
                out.push(p as u32);
                p += 1;
                c += 1;
            }
        }
    }
    out
}

/// Compact block-presence directory for a single bucket inside a catalog with `total_blocks`.
/// Dynamically promotes sparse `Vec<u32>` to a packed bitmap when smaller, and abandons
/// directories covering >75% of the block universe (where skipping saves too little).
#[derive(Clone, Debug)]
pub(super) enum BlockPresence {
    Singleton(u32),
    Sparse(Vec<u32>),
    Bitmap(Vec<u64>),
    /// Covers too many blocks; treat as "must scan normally".
    Abandoned,
}

impl BlockPresence {
    /// Dynamic crossover computed from the actual block universe size.
    pub fn bitmap_crossover(total_blocks: usize) -> usize {
        let bitmap_bytes = total_blocks.div_ceil(64) * 8;
        bitmap_bytes / size_of::<u32>()
    }

    pub fn held_bytes(&self) -> usize {
        match self {
            Self::Singleton(_) | Self::Abandoned => 0,
            Self::Sparse(v) => v.capacity() * size_of::<u32>(),
            Self::Bitmap(words) => words.capacity() * size_of::<u64>(),
        }
    }

    pub fn may_contain(&self, block: u32) -> bool {
        match self {
            Self::Singleton(b) => *b == block,
            Self::Sparse(v) => v.binary_search(&block).is_ok(),
            Self::Bitmap(words) => {
                let idx = block as usize;
                words
                    .get(idx / 64)
                    .is_some_and(|w| (w & (1u64 << (idx % 64))) != 0)
            }
            Self::Abandoned => true,
        }
    }

    pub fn from_blocks(mut blocks: Vec<u32>, total_blocks: usize) -> Self {
        blocks.sort_unstable();
        blocks.dedup();
        if blocks.len() == 1 {
            return Self::Singleton(blocks[0]);
        }
        if total_blocks >= 16 && blocks.len() * 4 > total_blocks * 3 {
            return Self::Abandoned;
        }
        if blocks.len() <= Self::bitmap_crossover(total_blocks) {
            Self::Sparse(blocks)
        } else {
            let mut words = vec![0u64; total_blocks.div_ceil(64)];
            for b in blocks {
                let idx = b as usize;
                if let Some(w) = words.get_mut(idx / 64) {
                    *w |= 1u64 << (idx % 64);
                }
            }
            Self::Bitmap(words)
        }
    }
}

/// Budgeted cache of block-presence directories for one generation.
#[derive(Debug, Default)]
pub(super) struct BranchDirectory {
    entries: HashMap<String, BlockPresence>,
    bytes: usize,
    limit_bytes: usize,
}

impl BranchDirectory {
    pub fn new(limit_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            limit_bytes,
        }
    }

    pub fn insert(&mut self, key: String, presence: BlockPresence) {
        if matches!(presence, BlockPresence::Abandoned) {
            return;
        }
        let cost = key.len() + presence.held_bytes() + 64;
        if self.bytes.saturating_add(cost) > self.limit_bytes {
            return;
        }
        self.bytes += cost;
        self.entries.insert(key, presence);
    }

    pub fn get(&self, key: &str) -> Option<&BlockPresence> {
        self.entries.get(key)
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_and_dense_masks_round_trip() {
        let sparse = BlockMask::from_sorted_offsets(vec![1, 42, 8191]);
        assert!(matches!(sparse, BlockMask::Sparse(_)));
        assert!(sparse.contains(42));
        assert!(!sparse.contains(43));

        let dense_vec: Vec<u16> = (0..600).collect();
        let dense = BlockMask::from_sorted_offsets(dense_vec);
        assert!(matches!(dense, BlockMask::Dense(_)));
        assert_eq!(dense.held_bytes(), 1024);
        assert!(dense.contains(0));
        assert!(dense.contains(599));
        assert!(!dense.contains(600));
    }

    #[test]
    fn adaptive_intersection_matches_naive_across_densities() {
        let part_ids: Vec<i64> = (0..1024).map(|i| i * 3 + 1).collect();
        for step in [1usize, 3, 17, 100, 400] {
            let candidates: Vec<i64> = (0..1024).step_by(step).map(|i| i * 3 + 1).collect();
            let got = intersect_sorted_candidates(0, part_ids.len(), |i| part_ids[i], &candidates);
            let want: Vec<u32> = (0..1024).step_by(step).map(|i| i as u32).collect();
            assert_eq!(got, want, "step={step}");
        }
    }

    #[test]
    fn block_presence_promotes_and_abandons_dynamically() {
        assert!(matches!(
            BlockPresence::from_blocks(vec![7], 4883),
            BlockPresence::Singleton(7)
        ));
        let sparse = BlockPresence::from_blocks(vec![1, 10, 50], 4883);
        assert!(matches!(sparse, BlockPresence::Sparse(_)));
        assert!(sparse.may_contain(10));
        assert!(!sparse.may_contain(11));

        let mid: Vec<u32> = (0..1000).collect();
        let bitmap = BlockPresence::from_blocks(mid, 4883);
        assert!(matches!(bitmap, BlockPresence::Bitmap(_)));
        assert!(bitmap.may_contain(999));
        assert!(!bitmap.may_contain(1000));

        let dense: Vec<u32> = (0..4000).collect();
        assert!(matches!(
            BlockPresence::from_blocks(dense, 4883),
            BlockPresence::Abandoned
        ));
    }
}
