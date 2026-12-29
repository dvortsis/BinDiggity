//! Gaps in the filenames visible on one page of a set.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Parsed multi-volume archive part info for one filename.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedVolumePart<'a> {
    pub base_name: &'a str,
    pub pattern: &'static str,
    /// `None` for legacy unnumbered `.rar` starter paired with `.rNN` volumes.
    pub part_number: Option<u32>,
}

/// One collapsed multi-volume archive group calling out missing parts and duplicates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollapsedArchive {
    pub base_name: String,
    pub pattern: String,
    /// Index of the representative file in the caller's input slice.
    pub representative_index: usize,
    /// Indices of all physical files collapsed into this archive (in input order).
    pub member_indices: Vec<usize>,
    pub present_count: usize,
    pub has_duplicates: bool,
    pub first_part: Option<u32>,
    pub last_part: Option<u32>,
    pub missing_parts: Vec<u32>,
    pub missing_count: usize,
    /// True when the span exceeds 2,000 positions or completeness cannot be proved.
    pub unknown_completeness: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeGap {
    pub base_name: String,
    pub pattern: String,
    pub first_part: u32,
    pub last_part: u32,
    pub present_count: usize,
    pub missing_parts: Vec<u32>,
    pub missing_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeGapReport {
    pub has_gaps: bool,
    pub gaps: Vec<VolumeGap>,
}

fn number(digits: &str) -> Option<u32> {
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn volume(name: &str) -> Option<(&str, &'static str, u32)> {
    let (base, suffix) = name.rsplit_once('.')?;
    if suffix == "rar" {
        let (base, digits) = base.rsplit_once(".part")?;
        Some((base, "part_rar", number(digits).filter(|&n| n > 0)?))
    } else if let Some(digits) = suffix.strip_prefix('r').filter(|s| s.len() == 2) {
        Some((base, "rar_r", number(digits)?))
    } else if (3..=4).contains(&suffix.len()) {
        Some((base, "split_numeric", number(suffix).filter(|&n| n > 0)?))
    } else {
        None
    }
}

/// Parses a filename as a multi-volume archive part (including legacy `.rar` starters).
pub fn parse_volume_part<'a>(name: &'a str, lower: &'a str) -> Option<ParsedVolumePart<'a>> {
    if let Some((base, pattern, part)) = volume(lower)
        && !base.is_empty()
    {
        return Some(ParsedVolumePart {
            base_name: &name[..base.len()],
            pattern,
            part_number: Some(part),
        });
    }
    if let Some((base, suffix)) = lower.rsplit_once('.')
        && suffix == "rar"
        && !base.is_empty()
        && !base.contains(".part")
    {
        return Some(ParsedVolumePart {
            base_name: &name[..base.len()],
            pattern: "rar_r",
            part_number: None,
        });
    }
    None
}

/// Collapses multi-volume archive parts within one release context (e.g. sender + set).
/// Input items are `(release_context_key, filename)`. Only groups with at least 2 physical
/// files sharing `(release_context_key, base_lower, pattern)` are collapsed. Complete
/// sequences AND incomplete sequences are collapsed, with missing observed-range parts
/// and duplicate ordinals explicitly flagged.
pub fn collapse_archive_parts(items: &[(&str, &str)]) -> Vec<CollapsedArchive> {
    struct Acc<'a> {
        base_name: &'a str,
        pattern: &'static str,
        indices: Vec<usize>,
        present: BTreeSet<u32>,
        numbered_seen: usize,
        has_legacy_starter: bool,
    }
    let mut groups: BTreeMap<(&str, String, &'static str), Acc<'_>> = BTreeMap::new();
    let lowers: Vec<String> = items
        .iter()
        .map(|(_, name)| name.to_ascii_lowercase())
        .collect();
    for (idx, ((ctx, name), lower)) in items.iter().zip(&lowers).enumerate() {
        let Some(parsed) = parse_volume_part(name, lower) else {
            continue;
        };
        let key = (*ctx, parsed.base_name.to_ascii_lowercase(), parsed.pattern);
        let acc = groups.entry(key).or_insert_with(|| Acc {
            base_name: parsed.base_name,
            pattern: parsed.pattern,
            indices: Vec::new(),
            present: BTreeSet::new(),
            numbered_seen: 0,
            has_legacy_starter: false,
        });
        acc.indices.push(idx);
        match parsed.part_number {
            Some(n) => {
                acc.numbered_seen += 1;
                acc.present.insert(n);
            }
            None => acc.has_legacy_starter = true,
        }
    }
    let mut out = Vec::new();
    for acc in groups.into_values() {
        // Require at least 2 physical files AND at least 1 numbered volume so unrelated
        // single `.rar` files are never falsely merged.
        if acc.indices.len() < 2 || acc.present.is_empty() {
            continue;
        }
        let has_duplicates = acc.numbered_seen > acc.present.len();
        let start = if acc.pattern == "rar_r" { 0 } else { 1 };
        let last = *acc.present.last().unwrap_or(&start);
        let span = last.saturating_sub(start);
        let unknown_completeness = span > 2000
            || (acc.pattern == "rar_r" && !acc.has_legacy_starter && acc.present.len() == 1);
        let (missing_parts, missing_count) = if span <= 2000 {
            let missing_count = (span as usize + 1).saturating_sub(acc.present.len());
            let missing_parts = (start..=last)
                .filter(|n| !acc.present.contains(n))
                .take(20)
                .collect();
            (missing_parts, missing_count)
        } else {
            (Vec::new(), 0)
        };
        out.push(CollapsedArchive {
            base_name: acc.base_name.to_owned(),
            pattern: acc.pattern.to_owned(),
            representative_index: acc.indices[0],
            member_indices: acc.indices,
            present_count: acc.present.len() + usize::from(acc.has_legacy_starter),
            has_duplicates,
            first_part: acc.present.first().copied(),
            last_part: acc.present.last().copied(),
            missing_parts,
            missing_count,
            unknown_completeness,
        });
    }
    out.sort_by_key(|a| a.representative_index);
    out
}

/// Require two different numbered volumes. A legacy .rar is an unnumbered
/// starter, never a substitute for .r00. Only infer gaps up to the last
/// observed number, starting at zero for .rNN and one otherwise.
pub fn detect_volume_gaps(filenames: &[&str]) -> Option<VolumeGapReport> {
    let mut sequences = BTreeMap::new();
    for name in filenames {
        let lower = name.to_ascii_lowercase();
        if let Some((base, pattern, part)) = volume(&lower)
            && !base.is_empty()
        {
            let (_, present) = sequences
                .entry((base.to_owned(), pattern))
                .or_insert_with(|| (&name[..base.len()], BTreeSet::new()));
            present.insert(part);
        }
    }
    let mut gaps = Vec::new();
    for ((_, pattern), (base, present)) in sequences {
        let start = if pattern == "rar_r" { 0 } else { 1 };
        let last = *present.last()?;
        if present.len() < 2 || last - start > 2000 {
            continue;
        }
        let missing_count = (last - start + 1) as usize - present.len();
        if missing_count == 0 {
            continue;
        }
        let missing_parts = (start..=last)
            .filter(|n| !present.contains(n))
            .take(20)
            .collect();
        gaps.push(VolumeGap {
            base_name: base.into(),
            pattern: pattern.into(),
            first_part: start,
            last_part: last,
            present_count: present.len(),
            missing_parts,
            missing_count,
        });
        if gaps.len() == 10 {
            break;
        }
    }
    (!gaps.is_empty()).then_some(VolumeGapReport {
        has_gaps: true,
        gaps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_sequences_include_leading_gaps_and_ignore_duplicates() {
        let report = detect_volume_gaps(&[
            "Movie.part01.RAR",
            "movie.PART02.rar",
            "movie.part04.rar",
            "movie.part4.rar",
            "a.rar",
            "a.R00",
            "a.r01",
            "a.r03",
            "b.r00",
            "b.r02",
            "c.r01",
            "c.r02",
            "d.7Z.001",
            "d.7z.003",
            "e.002",
            "e.003",
            "f.part02.rar",
            "f.part03.rar",
        ])
        .unwrap();
        assert!(report.has_gaps);
        let gaps = report.gaps;
        assert_eq!(gaps.len(), 7);
        assert_eq!(gaps[0].pattern, "rar_r");
        assert_eq!(gaps[0].first_part, 0);
        assert_eq!(gaps[0].missing_parts, [2]);
        assert_eq!(gaps[1].missing_parts, [1]);
        assert_eq!(gaps[2].missing_parts, [0]);
        assert_eq!(gaps[3].base_name, "d.7Z");
        assert_eq!(gaps[3].pattern, "split_numeric");
        assert_eq!(gaps[3].missing_parts, [2]);
        assert_eq!(gaps[4].missing_parts, [1]);
        assert_eq!(gaps[5].missing_parts, [1]);
        assert_eq!(
            gaps[6],
            VolumeGap {
                base_name: "Movie".into(),
                pattern: "part_rar".into(),
                first_part: 1,
                last_part: 4,
                present_count: 3,
                missing_parts: vec![3],
                missing_count: 1
            }
        );
    }

    #[test]
    fn complete_isolated_and_implausible_sequences_are_ignored() {
        assert_eq!(
            detect_volume_gaps(&[
                "a.part01.rar",
                "a.part02.rar",
                "b.rar",
                "b.r00",
                "c.r02",
                "d.002",
                "d.000",
                "d.00003",
                "e.part02.rar",
                "f.001",
                "f.002",
                "g.part01.rar",
                "g.part99999.rar",
                "h.rar",
                "i.r00",
                "j.002",
                "J.002"
            ]),
            None
        );
    }

    #[test]
    fn examples_and_sequences_are_capped_but_counts_are_exact() {
        let names: Vec<_> = (0..12)
            .flat_map(|n| [format!("{n}.001"), format!("{n}.2001")])
            .collect();
        let report =
            detect_volume_gaps(&names.iter().map(String::as_str).collect::<Vec<_>>()).unwrap();
        assert_eq!(report.gaps.len(), 10);
        assert_eq!(report.gaps[0].missing_count, 1999);
        assert_eq!(report.gaps[0].missing_parts, (2..=21).collect::<Vec<_>>());
    }

    #[test]
    fn collapse_archive_parts_handles_complete_gaps_duplicates_and_contexts() {
        let items = [
            // Complete .partNN.rar sequence in ctx A
            ("ctxA", "Show.part01.rar"),
            ("ctxA", "Show.part02.rar"),
            // Incomplete sequence in ctx B (same basename must NOT merge with ctx A!)
            ("ctxB", "Show.part01.rar"),
            ("ctxB", "Show.part03.rar"),
            ("ctxB", "Show.part03.rar"), // duplicate ordinal
            // Unrelated single .rar must not collapse
            ("ctxA", "Solo.rar"),
            // Legacy .rar + .r00 + .r02 (missing .r01)
            ("ctxC", "Film.rar"),
            ("ctxC", "Film.r00"),
            ("ctxC", "Film.r02"),
            // Span > 2000 -> unknown_completeness
            ("ctxD", "Huge.001"),
            ("ctxD", "Huge.2500"),
        ];
        let collapsed = collapse_archive_parts(&items);
        assert_eq!(collapsed.len(), 4);

        assert_eq!(collapsed[0].base_name, "Show");
        assert_eq!(collapsed[0].member_indices, vec![0, 1]);
        assert_eq!(collapsed[0].missing_count, 0);
        assert!(!collapsed[0].has_duplicates);
        assert!(!collapsed[0].unknown_completeness);

        assert_eq!(collapsed[1].member_indices, vec![2, 3, 4]);
        assert_eq!(collapsed[1].present_count, 2);
        assert_eq!(collapsed[1].missing_parts, vec![2]);
        assert_eq!(collapsed[1].missing_count, 1);
        assert!(collapsed[1].has_duplicates);

        assert_eq!(collapsed[2].base_name, "Film");
        assert_eq!(collapsed[2].member_indices, vec![6, 7, 8]);
        assert_eq!(collapsed[2].present_count, 3);
        assert_eq!(collapsed[2].missing_parts, vec![1]);
        assert_eq!(collapsed[2].missing_count, 1);

        assert_eq!(collapsed[3].base_name, "Huge");
        assert_eq!(collapsed[3].member_indices, vec![9, 10]);
        assert!(collapsed[3].unknown_completeness);
    }
}
