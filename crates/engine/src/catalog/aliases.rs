//! Persistent per-level manual group combining (aliases).
//!
//! Users can combine two or more groupings at the same level (e.g. `sender`,
//! `subject_pattern`, `group_name`) into one canonical group. Aliases persist
//! across views and restarts in `group_aliases` with a monotonic
//! `alias_generation` tracked in `group_alias_meta`.
//!
//! Semantics:
//! - Base normalization (e.g. `senders::key`) runs BEFORE alias lookup.
//! - Forward lookup maps `member_key -> (canonical_key, display_label)`.
//! - Reverse lookup maps `canonical_key -> Vec<member_key>` so candidate
//!   planners and narrowing queries expand the complete equivalence class.
//! - Raw search/hide/block predicates remain literal on raw values.
//! - Chains are flattened on write and cycles are rejected.

use super::{SqliteCatalog, repository::persistence};
use bindiggity_contracts::ContractError;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

/// One persisted alias mapping returned to the UI and API.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupAliasEntry {
    pub group_key: String,
    pub member_key: String,
    pub canonical_key: String,
    pub display_label: Option<String>,
    pub created_at_utc: i64,
}

/// Summary of one combined canonical group and all members folded into it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CombinedGroup {
    pub group_key: String,
    pub canonical_key: String,
    pub display_label: Option<String>,
    pub members: Vec<String>,
    pub created_at_utc: i64,
}

/// Immutable, generation-stamped alias map captured inside a read transaction.
#[derive(Clone, Debug, Default)]
pub struct AliasMap {
    generation: i64,
    /// `group_key -> (member_key -> canonical_key)`
    forward: HashMap<String, HashMap<String, String>>,
    /// `group_key -> (canonical_key -> sorted distinct member_keys including canonical_key)`
    reverse: HashMap<String, HashMap<String, Vec<String>>>,
    /// `group_key -> (canonical_key -> explicit display_label)`
    labels: HashMap<String, HashMap<String, String>>,
}

impl AliasMap {
    pub fn generation(&self) -> i64 {
        self.generation
    }

    pub fn is_empty(&self) -> bool {
        self.forward.is_empty()
    }

    /// Loads the current alias generation and all mappings from the given transaction/connection.
    pub fn load(db: &Connection) -> Result<Self, ContractError> {
        let generation: i64 = db
            .prepare_cached("SELECT alias_generation FROM group_alias_meta WHERE id = 1")
            .and_then(|mut q| q.query_row([], |r| r.get(0)).optional())
            .map_err(persistence)?
            .unwrap_or(0);
        let mut forward: HashMap<String, HashMap<String, String>> = HashMap::new();
        let mut reverse_sets: HashMap<String, HashMap<String, BTreeSet<String>>> = HashMap::new();
        let mut labels: HashMap<String, HashMap<String, String>> = HashMap::new();

        let mut stmt = db
            .prepare_cached(
                "SELECT group_key, member_key, canonical_key, display_label FROM group_aliases",
            )
            .map_err(persistence)?;
        let mut rows = stmt.query([]).map_err(persistence)?;
        while let Some(row) = rows.next().map_err(persistence)? {
            let group_key: String = row.get(0).map_err(persistence)?;
            let member_key: String = row.get(1).map_err(persistence)?;
            let canonical_key: String = row.get(2).map_err(persistence)?;
            let display_label: Option<String> = row.get(3).map_err(persistence)?;
            if member_key != canonical_key {
                forward
                    .entry(group_key.clone())
                    .or_default()
                    .insert(member_key.clone(), canonical_key.clone());
                let members = reverse_sets
                    .entry(group_key.clone())
                    .or_default()
                    .entry(canonical_key.clone())
                    .or_default();
                members.insert(canonical_key.clone());
                members.insert(member_key);
            }
            if let Some(label) = display_label.filter(|l| !l.trim().is_empty()) {
                labels
                    .entry(group_key)
                    .or_default()
                    .entry(canonical_key)
                    .or_insert(label);
            }
        }
        let reverse = reverse_sets
            .into_iter()
            .map(|(gk, map)| {
                let inner = map
                    .into_iter()
                    .map(|(canon, set)| (canon, set.into_iter().collect()))
                    .collect();
                (gk, inner)
            })
            .collect();
        Ok(Self {
            generation,
            forward,
            reverse,
            labels,
        })
    }

    /// Returns whether this grouping key has any alias mappings at all.
    #[inline]
    pub fn has_aliases_for(&self, group_key: &str) -> bool {
        self.forward.get(group_key).is_some_and(|m| !m.is_empty())
    }

    /// Canonicalizes an already-base-normalized value for `group_key`.
    #[inline]
    pub fn canonical<'a>(&'a self, group_key: &str, normalized_value: &'a str) -> &'a str {
        self.forward
            .get(group_key)
            .and_then(|map| map.get(normalized_value))
            .map(String::as_str)
            .unwrap_or(normalized_value)
    }

    /// Returns the explicit display label for a canonical group, if configured.
    #[inline]
    pub fn label(&self, group_key: &str, canonical_key: &str) -> Option<&str> {
        self.labels
            .get(group_key)
            .and_then(|map| map.get(canonical_key))
            .map(String::as_str)
    }

    /// Returns the complete equivalence class (canonical key + all combined member keys)
    /// for a canonical or member value. Always includes at least the canonical key itself.
    pub fn equivalence_class(&self, group_key: &str, value: &str) -> Vec<String> {
        let canon = self.canonical(group_key, value);
        if let Some(members) = self.reverse.get(group_key).and_then(|m| m.get(canon)) {
            return members.clone();
        }
        vec![canon.to_owned()]
    }

    /// Whether `canonical_key` represents 2+ combined members for `group_key`.
    pub fn is_combined(&self, group_key: &str, value: &str) -> bool {
        let canon = self.canonical(group_key, value);
        self.reverse
            .get(group_key)
            .and_then(|m| m.get(canon))
            .is_some_and(|members| members.len() > 1)
    }
}

/// Normalizes a raw grouping member key for storage and lookup.
pub fn normalize_alias_key(group_key: &str, raw: &str) -> String {
    let trimmed = raw.trim();
    if group_key == "sender" {
        super::senders::key(trimmed)
    } else {
        trimmed.to_owned()
    }
}

/// Supported grouping keys for persistent manual combining.
pub fn is_combinable_group_key(group_key: &str) -> bool {
    matches!(
        group_key,
        "group_name"
            | "content_type"
            | "extension"
            | "sender"
            | "subject_pattern"
            | "subject_start"
            | "file_pattern"
            | "set_number"
            | "set_tag"
            | "aspect_ratio"
            | "video_codec"
            | "audio_codec"
    )
}

pub fn read_alias_generation(db: &Connection) -> Result<i64, ContractError> {
    db.prepare_cached("SELECT alias_generation FROM group_alias_meta WHERE id = 1")
        .and_then(|mut q| q.query_row([], |r| r.get(0)).optional())
        .map_err(persistence)
        .map(|v| v.unwrap_or(0))
}

fn bump_generation(tx: &Connection) -> Result<i64, ContractError> {
    tx.execute(
        "INSERT INTO group_alias_meta(id, alias_generation) VALUES(1, 1)
         ON CONFLICT(id) DO UPDATE SET alias_generation = alias_generation + 1",
        [],
    )
    .map_err(persistence)?;
    read_alias_generation(tx)
}

/// Resolves the canonical key following existing aliases while detecting cycles.
fn resolve_root(tx: &Connection, group_key: &str, start: &str) -> Result<String, ContractError> {
    let mut current = start.to_owned();
    let mut seen = BTreeSet::new();
    seen.insert(current.clone());
    for _ in 0..64 {
        let next: Option<String> = tx
            .prepare_cached(
                "SELECT canonical_key FROM group_aliases WHERE group_key = ?1 AND member_key = ?2",
            )
            .and_then(|mut q| {
                q.query_row([group_key, current.as_str()], |r| r.get(0))
                    .optional()
            })
            .map_err(persistence)?;
        match next {
            Some(canon) if canon != current => {
                if !seen.insert(canon.clone()) {
                    return Err(ContractError::InvalidQuery(
                        "alias cycle detected; uncombine the conflicting alias first".into(),
                    ));
                }
                current = canon;
            }
            _ => return Ok(current),
        }
    }
    Err(ContractError::InvalidQuery(
        "alias chain exceeded maximum depth".into(),
    ))
}

impl SqliteCatalog {
    /// Returns the cached or freshly loaded generation-bound [`AliasMap`].
    pub fn alias_map(&self) -> Result<Arc<AliasMap>, ContractError> {
        let reader = self.checkout_reader()?;
        let map = AliasMap::load(&reader)?;
        Ok(Arc::new(map))
    }

    pub fn alias_generation(&self) -> Result<i64, ContractError> {
        let reader = self.checkout_reader()?;
        read_alias_generation(&reader)
    }

    fn resolve_alias_key(
        &self,
        tx: &Connection,
        group_key: &str,
        raw: &str,
    ) -> Result<String, ContractError> {
        let trimmed = raw.trim();
        if group_key != "sender" || trimmed.is_empty() {
            return Ok(trimmed.to_owned());
        }
        let existing: bool = tx
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM group_aliases
                  WHERE group_key = 'sender' AND (canonical_key = ?1 OR member_key = ?1))",
            )
            .and_then(|mut q| q.query_row([trimmed], |r| r.get(0)))
            .map_err(persistence)?;
        if existing || self.sender_dict.has_canonical_key(tx, trimmed)? {
            return Ok(trimmed.to_owned());
        }
        Ok(super::senders::key(trimmed))
    }

    /// Combines two or more grouping keys at `group_key` into one canonical group.
    /// Chains are flattened so all existing members of any referenced group move under
    /// the resolved canonical key, and cycles are rejected.
    pub fn combine_groups(
        &self,
        group_key: &str,
        members: &[String],
        canonical_key: Option<&str>,
        display_label: Option<&str>,
    ) -> Result<(CombinedGroup, i64), ContractError> {
        if !is_combinable_group_key(group_key) {
            return Err(ContractError::InvalidQuery(format!(
                "grouping level '{group_key}' cannot be combined manually"
            )));
        }
        let label = display_label.map(str::trim);
        if label == Some("") {
            return Err(ContractError::InvalidQuery(
                "display label cannot be blank".into(),
            ));
        }
        let label = label.map(str::to_owned);

        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;

        let mut normalized_members: BTreeSet<String> = BTreeSet::new();
        for member in members {
            let norm = self.resolve_alias_key(&tx, group_key, member)?;
            if norm.is_empty() {
                return Err(ContractError::InvalidQuery(
                    "group members cannot be blank".into(),
                ));
            }
            normalized_members.insert(norm);
        }
        if normalized_members.len() < 2 {
            return Err(ContractError::InvalidQuery(
                "select at least two distinct groupings to combine".into(),
            ));
        }

        let chosen_canon = match canonical_key {
            Some(raw) => {
                let key = self.resolve_alias_key(&tx, group_key, raw)?;
                if key.is_empty() || !normalized_members.contains(&key) {
                    return Err(ContractError::InvalidQuery(
                        "canonical key must be a nonblank member of the group".into(),
                    ));
                }
                key
            }
            None => normalized_members
                .first()
                .expect("at least two members")
                .clone(),
        };

        // Check existing roots to prevent cycles and flatten existing groups cleanly.
        let root_canon = resolve_root(&tx, group_key, &chosen_canon)?;
        // Collect all members already pointing at any member's current canonical group.
        let mut roots_to_merge: BTreeSet<String> = BTreeSet::new();
        for m in &normalized_members {
            let r = resolve_root(&tx, group_key, m)?;
            roots_to_merge.insert(r);
        }
        // Reject if caller explicitly picked a canonical key that would point inside its own
        // child set without flattening cleanly (defensive; root_canon is guaranteed outside cycles).
        let target_canon = if roots_to_merge.contains(&chosen_canon) && chosen_canon != root_canon {
            chosen_canon.clone()
        } else {
            root_canon
        };

        let mut all_members: BTreeSet<String> = normalized_members.clone();
        all_members.insert(target_canon.clone());
        for old_root in &roots_to_merge {
            all_members.insert(old_root.clone());
            let mut stmt = tx
                .prepare_cached(
                    "SELECT member_key FROM group_aliases WHERE group_key = ?1 AND canonical_key = ?2",
                )
                .map_err(persistence)?;
            let existing: Vec<String> = stmt
                .query_map([group_key, old_root.as_str()], |r| r.get(0))
                .map_err(persistence)?
                .collect::<rusqlite::Result<_>>()
                .map_err(persistence)?;
            all_members.extend(existing);
        }

        // Remove stale entries for members being re-pointed so no chains remain.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        {
            let mut del = tx
                .prepare_cached(
                    "DELETE FROM group_aliases WHERE group_key = ?1 AND member_key = ?2",
                )
                .map_err(persistence)?;
            for m in &all_members {
                del.execute([group_key, m.as_str()]).map_err(persistence)?;
            }
        }
        {
            let mut ins = tx
                .prepare_cached(
                    "INSERT INTO group_aliases(group_key, member_key, canonical_key, display_label, created_at_utc)
                     VALUES(?1, ?2, ?3, ?4, ?5)",
                )
                .map_err(persistence)?;
            for m in &all_members {
                if m == &target_canon {
                    continue;
                }
                ins.execute(params![group_key, m, target_canon, label, now])
                    .map_err(persistence)?;
            }
        }
        let generation = bump_generation(&tx)?;
        tx.commit().map_err(persistence)?;
        self.aggregates.edited();
        Ok((
            CombinedGroup {
                group_key: group_key.to_owned(),
                canonical_key: target_canon,
                display_label: label,
                members: all_members.into_iter().collect(),
                created_at_utc: now,
            },
            generation,
        ))
    }

    /// Removes one member from its combined group (or all members of a canonical group
    /// when `member_key` is `None`). Returns `(removed_rows, new_alias_generation)`.
    pub fn uncombine_group(
        &self,
        group_key: &str,
        member_key: Option<&str>,
        canonical_key: Option<&str>,
    ) -> Result<(usize, i64), ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let removed = match (member_key, canonical_key) {
            (Some(member), _) => {
                let norm = self.resolve_alias_key(&tx, group_key, member)?;
                let mut count = tx
                    .execute(
                        "DELETE FROM group_aliases WHERE group_key = ?1 AND member_key = ?2",
                        params![group_key, norm],
                    )
                    .map_err(persistence)?;
                // If the user uncombines the canonical key itself, promote the next member
                // or dissolve the group if only one remains.
                if count == 0 {
                    let mut stmt = tx
                        .prepare_cached(
                            "SELECT member_key, display_label, created_at_utc FROM group_aliases
                             WHERE group_key = ?1 AND canonical_key = ?2 ORDER BY member_key",
                        )
                        .map_err(persistence)?;
                    let rest: Vec<(String, Option<String>, i64)> = stmt
                        .query_map([group_key, norm.as_str()], |r| {
                            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                        })
                        .map_err(persistence)?
                        .collect::<rusqlite::Result<_>>()
                        .map_err(persistence)?;
                    if !rest.is_empty() {
                        count = tx
                            .execute(
                                "DELETE FROM group_aliases WHERE group_key = ?1 AND canonical_key = ?2",
                                params![group_key, norm],
                            )
                            .map_err(persistence)?;
                        if rest.len() >= 2 {
                            let new_canon = &rest[0].0;
                            let mut ins = tx
                                .prepare_cached(
                                    "INSERT INTO group_aliases(group_key, member_key, canonical_key, display_label, created_at_utc)
                                     VALUES(?1, ?2, ?3, ?4, ?5)",
                                )
                                .map_err(persistence)?;
                            for (m, label, ts) in &rest[1..] {
                                ins.execute(params![group_key, m, new_canon, label, ts])
                                    .map_err(persistence)?;
                            }
                        }
                    }
                }
                count
            }
            (None, Some(canon)) => {
                let norm = self.resolve_alias_key(&tx, group_key, canon)?;
                tx.execute(
                    "DELETE FROM group_aliases WHERE group_key = ?1 AND canonical_key = ?2",
                    params![group_key, norm],
                )
                .map_err(persistence)?
            }
            (None, None) => {
                return Err(ContractError::InvalidQuery(
                    "specify member_key or canonical_key to uncombine".into(),
                ));
            }
        };
        let generation = if removed > 0 {
            bump_generation(&tx)?
        } else {
            read_alias_generation(&tx)?
        };
        tx.commit().map_err(persistence)?;
        if removed > 0 {
            self.aggregates.edited();
        }
        Ok((removed, generation))
    }

    /// Lists all combined groups, optionally filtered to a single grouping level.
    pub fn list_group_aliases(
        &self,
        group_key: Option<&str>,
    ) -> Result<(i64, Vec<CombinedGroup>), ContractError> {
        let reader = self.checkout_reader()?;
        let generation = read_alias_generation(&reader)?;
        let mut grouped: BTreeMap<(String, String), CombinedGroup> = BTreeMap::new();
        let sql = match group_key {
            Some(_) => {
                "SELECT group_key, member_key, canonical_key, display_label, created_at_utc
                 FROM group_aliases WHERE group_key = ?1 ORDER BY group_key, canonical_key, member_key"
            }
            None => {
                "SELECT group_key, member_key, canonical_key, display_label, created_at_utc
                 FROM group_aliases ORDER BY group_key, canonical_key, member_key"
            }
        };
        let mut stmt = reader.prepare_cached(sql).map_err(persistence)?;
        let rows: Vec<GroupAliasEntry> = match group_key {
            Some(gk) => stmt
                .query_map([gk], |r| {
                    Ok(GroupAliasEntry {
                        group_key: r.get(0)?,
                        member_key: r.get(1)?,
                        canonical_key: r.get(2)?,
                        display_label: r.get(3)?,
                        created_at_utc: r.get(4)?,
                    })
                })
                .map_err(persistence)?
                .collect::<rusqlite::Result<_>>()
                .map_err(persistence)?,
            None => stmt
                .query_map([], |r| {
                    Ok(GroupAliasEntry {
                        group_key: r.get(0)?,
                        member_key: r.get(1)?,
                        canonical_key: r.get(2)?,
                        display_label: r.get(3)?,
                        created_at_utc: r.get(4)?,
                    })
                })
                .map_err(persistence)?
                .collect::<rusqlite::Result<_>>()
                .map_err(persistence)?,
        };
        for entry in rows {
            let key = (entry.group_key.clone(), entry.canonical_key.clone());
            let group = grouped.entry(key).or_insert_with(|| CombinedGroup {
                group_key: entry.group_key,
                canonical_key: entry.canonical_key.clone(),
                display_label: entry.display_label,
                members: vec![entry.canonical_key],
                created_at_utc: entry.created_at_utc,
            });
            if !group.members.contains(&entry.member_key) {
                group.members.push(entry.member_key);
            }
            group.created_at_utc = group.created_at_utc.min(entry.created_at_utc);
        }
        Ok((generation, grouped.into_values().collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::unique_temp_dir;
    use super::*;

    #[test]
    fn combine_validates_members_canonical_key_and_label_before_writing() {
        let dir = unique_temp_dir("group_alias_validation");
        let cat = SqliteCatalog::open(&dir).unwrap();
        let invalid = |members: &[&str], canonical, label| {
            let members: Vec<_> = members.iter().map(|s| s.to_string()).collect();
            assert!(
                matches!(
                    cat.combine_groups("sender", &members, canonical, label),
                    Err(ContractError::InvalidQuery(_))
                ),
                "accepted {members:?}, {canonical:?}, {label:?}"
            );
        };
        let alice = "alice@example.com";
        let bob = "bob@example.com";
        let alternate = "<ALICE@example.com>";
        for blank in ["", " \t "] {
            invalid(&[alice, bob], None, Some(blank));
            invalid(&[alice, bob, blank], None, None);
            invalid(&[alice, bob], Some(blank), None);
        }
        invalid(&[], None, None);
        invalid(&[alice], Some(bob), None);
        invalid(&[alice, alternate], None, None);
        invalid(&[alice, bob], Some("other@example.com"), None);
        assert_eq!(cat.alias_generation().unwrap(), 0);
        assert!(cat.alias_map().unwrap().is_empty());

        // Repeated spellings are harmless when two distinct members remain.
        let (group, _) = cat
            .combine_groups(
                "sender",
                &[alice.into(), alternate.into(), bob.into()],
                Some(alternate),
                Some(" Team "),
            )
            .unwrap();
        assert_eq!(group.members.len(), 2);
        assert_eq!(group.canonical_key, alice);
        assert_eq!(group.display_label.as_deref(), Some("Team"));
        drop(cat);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_bare_mailbox_alias_does_not_combine_named_posters() {
        let dir = unique_temp_dir("legacy_sender_alias");
        let cat = SqliteCatalog::open(&dir).unwrap();
        cat.combine_groups(
            "sender",
            &["shared@x.com".into(), "other@x.com".into()],
            Some("other@x.com"),
            None,
        )
        .unwrap();
        let map = cat.alias_map().unwrap();
        assert_eq!(map.canonical("sender", "shared@x.com"), "other@x.com");
        for raw in ["Alice <shared@x.com>", "Bob <shared@x.com>"] {
            let key = normalize_alias_key("sender", raw);
            assert_eq!(map.canonical("sender", &key), raw.to_lowercase());
            assert!(!map.is_combined("sender", &key));
        }
        drop(cat);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn combine_flatten_uncombine_and_reverse_expansion() {
        let dir = unique_temp_dir("group_aliases");
        let cat = SqliteCatalog::open(&dir).unwrap();
        assert_eq!(cat.alias_generation().unwrap(), 0);

        let (combined, g1) = cat
            .combine_groups(
                "sender",
                &[
                    "Alice <alice@example.com>".into(),
                    "alice2@example.com (Alice Alt)".into(),
                ],
                Some("Alice <alice@example.com>"),
                Some("Alice"),
            )
            .unwrap();
        assert_eq!(g1, 1);
        assert_eq!(combined.members.len(), 2);

        // Merge a third spelling under a different raw alias — should flatten into one group.
        let (merged, g2) = cat
            .combine_groups(
                "sender",
                &[
                    "alice2@example.com (Alice Alt)".into(),
                    "Bob <bob@example.com>".into(),
                ],
                Some("alice2@example.com (Alice Alt)"),
                Some("Alice & Bob"),
            )
            .unwrap();
        assert_eq!(g2, 2);
        assert_eq!(merged.members.len(), 3);

        let map = cat.alias_map().unwrap();
        assert_eq!(map.generation(), 2);
        let key_alice = super::super::senders::key("Alice <alice@example.com>");
        let key_alice_a = super::super::senders::key("alice2@example.com (Alice Alt)");
        let key_bob = super::super::senders::key("Bob <bob@example.com>");
        assert_eq!(
            map.canonical("sender", &key_alice_a),
            map.canonical("sender", &key_bob)
        );
        assert_eq!(
            map.equivalence_class("sender", &key_bob).len(),
            3,
            "reverse lookup must return full equivalence class"
        );
        assert_eq!(map.label("sender", &key_alice), Some("Alice & Bob"));

        // Uncombine one member.
        let (removed, g3) = cat.uncombine_group("sender", Some(&key_bob), None).unwrap();
        assert_eq!(removed, 1);
        assert_eq!(g3, 3);
        let map = cat.alias_map().unwrap();
        assert_eq!(map.equivalence_class("sender", &key_alice).len(), 2);
        assert!(!map.is_combined("sender", &key_bob));

        // Uncombine remaining canonical group.
        let (removed, g4) = cat
            .uncombine_group("sender", None, Some(&key_alice))
            .unwrap();
        assert_eq!(removed, 1);
        assert_eq!(g4, 4);
        assert!(cat.alias_map().unwrap().is_empty());

        drop(cat);
        let _ = std::fs::remove_dir_all(dir);
    }
}
