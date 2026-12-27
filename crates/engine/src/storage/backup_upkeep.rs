//! Automatic backups: how many to keep, when the next one is due, and removal of old ones.
//!
//! Backups made by hand are only ever removed when the user asks for it. Automatic ones are
//! removed only after enough newer ones of the same kind were found intact on disk (SRL-031).

use super::directory::{Directory, OpenMode};
use super::lifecycle::{
    BACKUPS_DIR, BackupOrigin, BackupReceiptRow, MAX_TIER_A_BUNDLE_BYTES, backups_directory,
    hash_file, list_backup_receipts,
};
use super::{PrivateRootManager, persist};
use crate::catalog::SqliteCatalog;
use bindiggity_contracts::ContractError;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::sync::atomic::AtomicBool;

pub(super) const POLICY_KEY: &str = "backup_policy";
/// What happened on this machine, so it is left out of settings backups.
pub(super) const STATUS_KEY: &str = "backup_status";
const MAX_KEEP: u32 = 100;
const DAY: i64 = 86_400;
const RETRY_AFTER_FAILURE: i64 = 3_600;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupKind {
    /// Rules, searches, newsgroups and settings (`tier_a`).
    Settings,
    /// Everything in the catalog (`tier_b`).
    Full,
}

impl BackupKind {
    pub fn tier(self) -> &'static str {
        match self {
            Self::Settings => "tier_a",
            Self::Full => "tier_b",
        }
    }

    fn period(self) -> i64 {
        match self {
            Self::Settings => DAY,
            Self::Full => 7 * DAY,
        }
    }
}

/// How many automatic backups of each kind stay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupPolicy {
    pub keep_settings: u32,
    pub keep_full: u32,
}

impl Default for BackupPolicy {
    fn default() -> Self {
        Self {
            keep_settings: 7,
            keep_full: 2,
        }
    }
}

impl BackupPolicy {
    pub fn load(catalog: &SqliteCatalog) -> Result<Self, ContractError> {
        let saved: Self = catalog
            .with_reader(|db| Ok(crate::settings::read(db, POLICY_KEY)?.unwrap_or_default()))?;
        // A restored settings backup can hold any number.
        Ok(Self {
            keep_settings: saved.keep_settings.clamp(1, MAX_KEEP),
            keep_full: saved.keep_full.clamp(1, MAX_KEEP),
        })
    }

    pub fn save(&self, catalog: &SqliteCatalog) -> Result<(), ContractError> {
        for keep in [self.keep_settings, self.keep_full] {
            if !(1..=MAX_KEEP).contains(&keep) {
                return Err(ContractError::InvalidQuery(format!(
                    "Keep between 1 and {MAX_KEEP} backups."
                )));
            }
        }
        let json = serde_json::to_string(self).map_err(persist)?;
        crate::settings::write(&catalog.lock()?.conn, POLICY_KEY, &json)
    }

    pub fn keep(&self, kind: BackupKind) -> u32 {
        match kind {
            BackupKind::Settings => self.keep_settings,
            BackupKind::Full => self.keep_full,
        }
    }
}

/// Why an automatic backup that is due was not made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupProblem {
    /// Crawls or downloads are running.
    JobsRunning,
    LowSpace {
        needed_bytes: u64,
    },
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KindStatus {
    pub last_auto_utc: Option<i64>,
    pub problem: Option<BackupProblem>,
    /// When the problem was last recorded.
    pub problem_at_utc: Option<i64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupStatus {
    pub settings: KindStatus,
    pub full: KindStatus,
}

impl BackupStatus {
    pub fn load(catalog: &SqliteCatalog) -> Result<Self, ContractError> {
        catalog.with_reader(|db| Ok(crate::settings::read(db, STATUS_KEY)?.unwrap_or_default()))
    }

    fn of(&self, kind: BackupKind) -> &KindStatus {
        match kind {
            BackupKind::Settings => &self.settings,
            BackupKind::Full => &self.full,
        }
    }

    /// Records the outcome of an automatic backup of this kind.
    pub fn record(
        catalog: &SqliteCatalog,
        kind: BackupKind,
        now: i64,
        outcome: Result<(), BackupProblem>,
    ) -> Result<(), ContractError> {
        let mut status = Self::load(catalog)?;
        let old = *status.of(kind);
        let new = match outcome {
            Ok(()) => KindStatus {
                last_auto_utc: Some(now),
                ..Default::default()
            },
            Err(problem) => {
                // The same reason is checked every few seconds. Once a day is enough to write it.
                let same = old.problem.is_some_and(|p| {
                    std::mem::discriminant(&p) == std::mem::discriminant(&problem)
                });
                let fresh = old
                    .problem_at_utc
                    .is_some_and(|at| (at..at + DAY).contains(&now));
                if same && fresh && problem != BackupProblem::Failed {
                    return Ok(());
                }
                KindStatus {
                    problem: Some(problem),
                    problem_at_utc: Some(now),
                    ..old
                }
            }
        };
        match kind {
            BackupKind::Settings => status.settings = new,
            BackupKind::Full => status.full = new,
        }
        let json = serde_json::to_string(&status).map_err(persist)?;
        crate::settings::write(&catalog.lock()?.conn, STATUS_KEY, &json)
    }
}

/// Whether an automatic backup of this kind should be made now. A recent one made by hand
/// counts. A deleted one still counts, so that deleting it does not start the next at once.
pub fn is_due(catalog: &SqliteCatalog, kind: BackupKind, now: i64) -> Result<bool, ContractError> {
    // A clock that was ahead for a while must not hold backups back until that date.
    let recent = |at: i64| at > now - kind.period() && at <= now + DAY;
    let status = BackupStatus::load(catalog)?;
    let status = status.of(kind);
    let failed = status.problem == Some(BackupProblem::Failed)
        && status
            .problem_at_utc
            .is_some_and(|at| (at..at + RETRY_AFTER_FAILURE).contains(&now));
    if failed || status.last_auto_utc.is_some_and(recent) {
        return Ok(false);
    }
    Ok(!list_backup_receipts(catalog)?
        .iter()
        .any(|r| r.tier == kind.tier() && recent(r.created_at_utc)))
}

/// Whether the file of a backup is where its receipt says, with the right size.
pub fn is_present(root: &PrivateRootManager, receipt: &BackupReceiptRow) -> bool {
    std::fs::symlink_metadata(root.path().join(BACKUPS_DIR).join(&receipt.rel_path))
        .is_ok_and(|meta| meta.is_file() && meta.len() == receipt.byte_size)
}

fn is_intact(
    dir: &Directory,
    receipt: &BackupReceiptRow,
    stop: &AtomicBool,
) -> Result<bool, ContractError> {
    let Some(mut file) = dir.leaf(&receipt.rel_path, OpenMode::Read)? else {
        return Ok(false);
    };
    if file.metadata().map_err(persist)?.len() != receipt.byte_size {
        return Ok(false);
    }
    Ok(hash_file(&mut file, stop)?.0 == receipt.blake3_hex)
}

fn receipt(catalog: &SqliteCatalog, id: i64) -> Result<Option<BackupReceiptRow>, ContractError> {
    Ok(list_backup_receipts(catalog)?
        .into_iter()
        .find(|r| r.receipt_id == id))
}

/// The file goes first: if that fails, the receipt still leads to it.
fn remove(
    dir: &Directory,
    catalog: &SqliteCatalog,
    receipt: &BackupReceiptRow,
) -> Result<(), ContractError> {
    if dir.leaf(&receipt.rel_path, OpenMode::Read)?.is_some() {
        dir.remove(&receipt.rel_path)?;
    }
    catalog
        .lock()?
        .conn
        .execute(
            "DELETE FROM backup_receipts WHERE receipt_id=?",
            [receipt.receipt_id],
        )
        .map(drop)
        .map_err(persist)
}

/// Deletes one backup that the user chose. `None` when there is no such backup.
pub fn delete_backup(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
    receipt_id: i64,
) -> Result<Option<BackupReceiptRow>, ContractError> {
    let Some(receipt) = receipt(catalog, receipt_id)? else {
        return Ok(None);
    };
    remove(&*backups_directory(root)?, catalog, &receipt)?;
    Ok(Some(receipt))
}

/// Removes automatic backups older than the newest `keep` intact ones of the same kind.
/// `newest` was made just now, so it is known to be good. A damaged or missing one never counts
/// towards `keep`, so the last good backup always stays.
pub fn remove_old_backups(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
    newest: &BackupReceiptRow,
    keep: u32,
    stop: &AtomicBool,
) -> Result<usize, ContractError> {
    let dir = backups_directory(root)?;
    let mut receipts = list_backup_receipts(catalog)?;
    receipts.retain(|r| r.tier == newest.tier && r.origin == BackupOrigin::Auto);
    // By number, not by date, because the clock may have been changed.
    receipts.sort_by_key(|r| std::cmp::Reverse(r.receipt_id));
    let (mut good, mut removed) = (0, 0);
    for receipt in &receipts {
        if good < keep.max(1) {
            if receipt.receipt_id == newest.receipt_id || is_intact(&dir, receipt, stop)? {
                good += 1;
            }
        } else {
            remove(&dir, catalog, receipt)?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// The content of a settings backup, checked against its receipt.
pub fn read_settings_backup(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
    receipt_id: i64,
) -> Result<Option<String>, ContractError> {
    let refuse = |text: &str| Err(ContractError::InvalidQuery(text.into()));
    let Some(receipt) = receipt(catalog, receipt_id)? else {
        return Ok(None);
    };
    if receipt.tier != BackupKind::Settings.tier() {
        return refuse("Only settings backups can be restored while the app is running.");
    }
    let Some(file) = backups_directory(root)?.leaf(&receipt.rel_path, OpenMode::Read)? else {
        return refuse("The file of this backup is missing from the backups folder.");
    };
    let mut text = Vec::new();
    file.take(MAX_TIER_A_BUNDLE_BYTES as u64 + 1)
        .read_to_end(&mut text)
        .map_err(persist)?;
    if blake3::hash(&text).to_hex().as_str() != receipt.blake3_hex {
        return refuse("The file of this backup is damaged, so nothing was restored.");
    }
    String::from_utf8(text).map(Some).map_err(persist)
}

/// Removes half-written copies that a crash left behind. Only for startup, before any backup
/// can run.
pub fn remove_abandoned_copies(root: &PrivateRootManager) -> Result<usize, ContractError> {
    let dir = backups_directory(root)?;
    let mut removed = 0;
    for entry in std::fs::read_dir(root.path().join(BACKUPS_DIR)).map_err(persist)? {
        let name = entry.map_err(persist)?.file_name();
        let Some(name) = name.to_str() else { continue };
        let ours = name.starts_with(".tiera-") || name.starts_with(".tierb-");
        if ours && name.contains(".tmp") {
            dir.remove(name)?;
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::super::lifecycle::{back_up_catalog, back_up_settings, create_tier_a_backup};
    use super::*;
    use crate::catalog::test_support::{seed_epoch, unique_temp_dir};
    use std::sync::Arc;

    fn open(label: &str) -> (PrivateRootManager, SqliteCatalog) {
        let root = PrivateRootManager::open(&unique_temp_dir(label).join("UsenetData")).unwrap();
        let catalog = SqliteCatalog::open(&root.path().join("catalog")).unwrap();
        seed_epoch(&catalog);
        (root, catalog)
    }

    fn auto(root: &PrivateRootManager, catalog: &SqliteCatalog) -> BackupReceiptRow {
        back_up_settings(root, catalog, BackupOrigin::Auto)
            .unwrap()
            .0
    }

    fn ids(catalog: &SqliteCatalog) -> Vec<i64> {
        let mut ids: Vec<_> = list_backup_receipts(catalog)
            .unwrap()
            .iter()
            .map(|r| r.receipt_id)
            .collect();
        ids.sort_unstable();
        ids
    }

    fn files(root: &PrivateRootManager) -> usize {
        std::fs::read_dir(root.path().join(BACKUPS_DIR))
            .unwrap()
            .count()
    }

    fn rotate(
        root: &PrivateRootManager,
        catalog: &SqliteCatalog,
        newest: &BackupReceiptRow,
        keep: u32,
    ) -> usize {
        remove_old_backups(root, catalog, newest, keep, &AtomicBool::new(false)).unwrap()
    }

    #[test]
    fn old_automatic_backups_go_and_backups_made_by_hand_stay() {
        let (root, catalog) = open("upkeep_rotation");
        let by_hand = create_tier_a_backup(&root, &catalog).unwrap().0;
        let full = back_up_catalog(
            &root,
            &catalog,
            BackupOrigin::Auto,
            &Arc::default(),
            &|_| {},
        )
        .unwrap()
        .0;
        let made: Vec<_> = (0..4).map(|_| auto(&root, &catalog)).collect();
        assert_eq!(rotate(&root, &catalog, &made[3], 2), 2);
        let left = [&by_hand, &full, &made[2], &made[3]].map(|r| r.receipt_id);
        assert_eq!(
            ids(&catalog),
            left,
            "the other kind is not counted or removed"
        );
        assert_eq!(files(&root), 4);
        assert_eq!(rotate(&root, &catalog, &made[3], 2), 0);
        assert_eq!(rotate(&root, &catalog, &made[3], 0), 1, "one always stays");
        assert!(ids(&catalog).contains(&made[3].receipt_id));
    }

    #[test]
    fn damaged_and_missing_backups_do_not_count_as_kept() {
        let (root, catalog) = open("upkeep_damage");
        let made: Vec<_> = (0..5).map(|_| auto(&root, &catalog)).collect();
        let path = |r: &BackupReceiptRow| root.path().join(BACKUPS_DIR).join(&r.rel_path);
        std::fs::remove_file(path(&made[3])).unwrap();
        let mut bytes = std::fs::read(path(&made[2])).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(path(&made[2]), bytes).unwrap();
        assert!(!is_present(&root, &made[3]) && is_present(&root, &made[4]));

        assert_eq!(rotate(&root, &catalog, &made[4], 2), 1);
        assert_eq!(
            ids(&catalog),
            made[1..].iter().map(|r| r.receipt_id).collect::<Vec<_>>(),
            "the second newest good one is the fourth newest"
        );
        // A missing file does not keep its receipt from being removed.
        let newer: Vec<_> = (0..2).map(|_| auto(&root, &catalog)).collect();
        assert_eq!(rotate(&root, &catalog, &newer[1], 2), 4);
    }

    #[test]
    fn a_stopped_or_refused_full_backup_leaves_nothing_behind() {
        let (root, catalog) = open("upkeep_stop");
        let stop = Arc::new(AtomicBool::new(true));
        assert!(back_up_catalog(&root, &catalog, BackupOrigin::Auto, &stop, &|_| {}).is_err());
        let turn = catalog.whole_copy().unwrap();
        let err = back_up_catalog(
            &root,
            &catalog,
            BackupOrigin::Manual,
            &Arc::default(),
            &|_| {},
        );
        assert!(matches!(err, Err(ContractError::InvalidQuery(_))));
        drop(turn);
        assert_eq!((files(&root), ids(&catalog).len()), (0, 0));

        // A crash leaves the half-written copy.
        let dir = root.path().join(BACKUPS_DIR);
        for name in [".tierb-1.tmp", ".tierb-1.tmp-journal", "mine.tmp"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        assert_eq!(remove_abandoned_copies(&root).unwrap(), 2);
        assert!(dir.join("mine.tmp").exists());
    }

    #[test]
    fn a_backup_is_due_once_per_period_and_a_failure_waits_an_hour() {
        let (root, catalog) = open("upkeep_due");
        let kind = BackupKind::Settings;
        let due = |now| is_due(&catalog, kind, now).unwrap();
        let now = 1_000_000_000;
        assert!(due(now));
        BackupStatus::record(&catalog, kind, now, Err(BackupProblem::Failed)).unwrap();
        assert!(!due(now + 3_599) && due(now + 3_600));
        BackupStatus::record(&catalog, kind, now, Ok(())).unwrap();
        assert!(!due(now + DAY - 1) && due(now + DAY));
        assert!(is_due(&catalog, BackupKind::Full, now).unwrap());

        // One made by hand counts from its own time, and deleting it makes the next one due.
        let by_hand = create_tier_a_backup(&root, &catalog).unwrap().0;
        let made = by_hand.created_at_utc;
        assert!(!due(made + DAY - 1) && due(made + DAY));
        delete_backup(&root, &catalog, by_hand.receipt_id)
            .unwrap()
            .unwrap();
        assert!(due(made + 1));
        assert!(
            delete_backup(&root, &catalog, by_hand.receipt_id)
                .unwrap()
                .is_none()
        );
        assert_eq!(files(&root), 0);
    }

    #[test]
    fn a_repeated_problem_is_written_once_a_day() {
        let (_root, catalog) = open("upkeep_status");
        let kind = BackupKind::Full;
        let low = |needed_bytes| Err(BackupProblem::LowSpace { needed_bytes });
        let at = |now, outcome| {
            BackupStatus::record(&catalog, kind, now, outcome).unwrap();
            BackupStatus::load(&catalog).unwrap().full.problem_at_utc
        };
        assert_eq!(at(10, low(1)), Some(10));
        assert_eq!(at(20, low(2)), Some(10));
        assert_eq!(at(30, Err(BackupProblem::JobsRunning)), Some(30));
        assert_eq!(
            at(30 + DAY, Err(BackupProblem::JobsRunning)),
            Some(30 + DAY)
        );
        assert_eq!(at(40 + DAY, Ok(())), None);
        assert_eq!(
            BackupStatus::load(&catalog).unwrap().settings,
            Default::default()
        );
    }

    #[test]
    fn a_settings_backup_is_read_only_when_it_matches_its_receipt() {
        let (root, catalog) = open("upkeep_read");
        let (row, json) = create_tier_a_backup(&root, &catalog).unwrap();
        let read = |id| read_settings_backup(&root, &catalog, id);
        assert_eq!(read(row.receipt_id).unwrap().unwrap(), json);
        assert!(read(999).unwrap().is_none());
        let path = root.path().join(BACKUPS_DIR).join(&row.rel_path);
        std::fs::write(&path, json.replace('1', "2")).unwrap();
        assert!(
            read(row.receipt_id)
                .unwrap_err()
                .to_string()
                .contains("damaged")
        );
        std::fs::remove_file(path).unwrap();
        assert!(
            read(row.receipt_id)
                .unwrap_err()
                .to_string()
                .contains("missing")
        );
        let full = back_up_catalog(
            &root,
            &catalog,
            BackupOrigin::Manual,
            &Arc::default(),
            &|_| {},
        )
        .unwrap()
        .0;
        assert!(read(full.receipt_id).is_err());
    }

    #[test]
    fn the_policy_is_kept_within_bounds() {
        let (_root, catalog) = open("upkeep_policy");
        let default = BackupPolicy::load(&catalog).unwrap();
        assert_eq!((default.keep_settings, default.keep_full), (7, 2));
        let policy = |keep_settings, keep_full| BackupPolicy {
            keep_settings,
            keep_full,
        };
        assert!(policy(0, 2).save(&catalog).is_err());
        assert!(policy(7, 101).save(&catalog).is_err());
        policy(3, 1).save(&catalog).unwrap();
        assert_eq!(BackupPolicy::load(&catalog).unwrap(), policy(3, 1));
        crate::settings::write(
            &catalog.lock().unwrap().conn,
            POLICY_KEY,
            r#"{"keep_settings":0,"keep_full":0}"#,
        )
        .unwrap();
        assert_eq!(BackupPolicy::load(&catalog).unwrap(), policy(1, 1));
    }
}
