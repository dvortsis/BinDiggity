//! Gaps in the filenames visible on one page of a set.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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
}
