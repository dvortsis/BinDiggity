//! Persisted preferences and the process-wide controls read by background workers.

use crate::catalog::SqliteCatalog;
use bindiggity_contracts::ContractError;
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub(crate) const KEY: &str = "usenet_qol";
const MIB: u64 = 1024 * 1024;
const DEFAULT_CRAWL: u64 = 5120 * MIB;
static DOWNLOAD: AtomicU64 = AtomicU64::new(crate::retrieval::FREE_RESERVE);
static CRAWL: AtomicU64 = AtomicU64::new(DEFAULT_CRAWL);
static CUSTOM_DISK: AtomicBool = AtomicBool::new(false);
static PAR2_DEOBFUSCATION: AtomicBool = AtomicBool::new(true);
static BACKGROUND: AtomicBool = AtomicBool::new(true);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsenetQolSettings {
    #[serde(default)]
    pub queue_auto_clear: QueueAutoClearSettings,
    pub propagation_delay: PropagationDelaySettings,
    pub provider_routing: ProviderRoutingSettings,
    pub disk_and_io: DiskAndIoSettings,
    pub archive_trap_warnings: ArchiveTrapSettings,
    pub par2_deobfuscation: Par2DeobfuscationSettings,
    pub volume_gap_detection: VolumeGapSettings,
    pub clutter_hygiene: ClutterHygieneSettings,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QueueAutoClearRule {
    pub mode: AutoClearMode,
    pub after_minutes: u32,
    pub include_failed: bool,
}

impl Default for QueueAutoClearRule {
    fn default() -> Self {
        Self {
            mode: AutoClearMode::Never,
            after_minutes: 60,
            include_failed: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QueueAutoClearSettings {
    pub downloads: QueueAutoClearRule,
    pub jobs: QueueAutoClearRule,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoClearMode {
    Never,
    OnRestart,
    Immediately,
    AfterDuration,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PropagationDelaySettings {
    pub enabled: bool,
    pub min_post_age_minutes: u32,
    pub retry_window_minutes: u32,
    pub retry_delay_minutes: u32,
}
impl Default for PropagationDelaySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            min_post_age_minutes: 15,
            retry_window_minutes: 60,
            retry_delay_minutes: 10,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderRoutingSettings {
    pub priority_tiers_enabled: bool,
    pub retention_skip_enabled: bool,
    pub overrides: BTreeMap<i64, ProviderRoutingOverride>,
}
impl Default for ProviderRoutingSettings {
    fn default() -> Self {
        Self {
            priority_tiers_enabled: true,
            retention_skip_enabled: true,
            overrides: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderRoutingOverride {
    pub priority: Option<u16>,
    pub max_retention_days: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiskAndIoSettings {
    pub custom_free_space_enabled: bool,
    pub min_free_download_mib: u64,
    pub min_free_crawl_mib: u64,
    pub background_io_priority_enabled: bool,
}
impl Default for DiskAndIoSettings {
    fn default() -> Self {
        Self {
            custom_free_space_enabled: false,
            min_free_download_mib: 2048,
            min_free_crawl_mib: 5120,
            background_io_priority_enabled: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchiveTrapSettings {
    pub enabled: bool,
    pub dangerous_extensions: Vec<String>,
}
impl Default for ArchiveTrapSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            dangerous_extensions:
                "exe scr lnk vbs vbe bat cmd ps1 hta msi msp com pif js jse wsf wsh reg dll iso img"
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Par2DeobfuscationSettings {
    pub enabled: bool,
}
impl Default for Par2DeobfuscationSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VolumeGapSettings {
    pub enabled: bool,
}
impl Default for VolumeGapSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClutterHygieneSettings {
    pub enabled: bool,
    pub hide_tiny_files: bool,
    pub tiny_file_max_bytes: u64,
    pub hide_companion_junk: bool,
    pub companion_extensions: Vec<String>,
    pub hide_crosspost_floods: bool,
    pub max_crosspost_groups: u32,
}
impl Default for ClutterHygieneSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            hide_tiny_files: false,
            tiny_file_max_bytes: 51_200,
            hide_companion_junk: false,
            companion_extensions: "sfv srr srs nfo url lnk txt diz"
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
            hide_crosspost_floods: false,
            max_crosspost_groups: 5,
        }
    }
}

fn extensions(list: &mut Vec<String>) -> Result<(), ContractError> {
    if list.len() > 100 {
        return Err(ContractError::InvalidQuery(
            "at most 100 file extensions are allowed".into(),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for ext in list.iter_mut() {
        *ext = ext.trim().to_ascii_lowercase();
        if !(1..=16).contains(&ext.len()) || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(ContractError::InvalidQuery(
                "extensions must contain 1 to 16 ASCII letters or digits without a dot".into(),
            ));
        }
    }
    list.retain(|ext| seen.insert(ext.clone()));
    Ok(())
}

pub fn validate_and_normalize(
    mut s: UsenetQolSettings,
) -> Result<UsenetQolSettings, ContractError> {
    let p = &s.propagation_delay;
    let d = &s.disk_and_io;
    let c = &s.clutter_hygiene;
    for (name, value, min, max) in [
        (
            "queue_auto_clear.downloads.after_minutes",
            u64::from(s.queue_auto_clear.downloads.after_minutes),
            1,
            43_200,
        ),
        (
            "queue_auto_clear.jobs.after_minutes",
            u64::from(s.queue_auto_clear.jobs.after_minutes),
            1,
            43_200,
        ),
        (
            "min_post_age_minutes",
            u64::from(p.min_post_age_minutes),
            0,
            1440,
        ),
        (
            "retry_window_minutes",
            u64::from(p.retry_window_minutes),
            1,
            1440,
        ),
        (
            "retry_delay_minutes",
            u64::from(p.retry_delay_minutes),
            1,
            240,
        ),
        (
            "min_free_download_mib",
            d.min_free_download_mib,
            256,
            1_048_576,
        ),
        ("min_free_crawl_mib", d.min_free_crawl_mib, 512, 1_048_576),
        (
            "tiny_file_max_bytes",
            c.tiny_file_max_bytes,
            1,
            1_073_741_824,
        ),
        (
            "max_crosspost_groups",
            u64::from(c.max_crosspost_groups),
            2,
            50,
        ),
    ] {
        if !(min..=max).contains(&value) {
            return Err(ContractError::InvalidQuery(format!(
                "{name} must be between {min} and {max}"
            )));
        }
    }
    for (&id, rule) in &s.provider_routing.overrides {
        if id <= 0
            || rule.priority.is_some_and(|n| n > 99)
            || rule
                .max_retention_days
                .is_some_and(|n| !(1..=10_000).contains(&n))
        {
            return Err(ContractError::InvalidQuery(format!(
                "invalid routing override for provider {id}"
            )));
        }
    }
    extensions(&mut s.archive_trap_warnings.dangerous_extensions)?;
    extensions(&mut s.clutter_hygiene.companion_extensions)?;
    Ok(s)
}

pub fn load(db: &Connection) -> Result<UsenetQolSettings, ContractError> {
    validate_and_normalize(crate::settings::read(db, KEY)?.unwrap_or_default())
}

fn persist(err: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(err.to_string())
}

pub(crate) fn write(db: &Connection, s: &UsenetQolSettings) -> Result<(), ContractError> {
    crate::settings::write(db, KEY, &serde_json::to_string(s).map_err(persist)?)
}

pub fn save(
    catalog: &SqliteCatalog,
    s: UsenetQolSettings,
) -> Result<UsenetQolSettings, ContractError> {
    let s = validate_and_normalize(s)?;
    let mut handle = catalog.lock()?;
    let tx = handle
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(persist)?;
    write(&tx, &s)?;
    tx.commit().map_err(persist)?;
    apply_runtime(&s);
    Ok(s)
}

pub fn apply_runtime(s: &UsenetQolSettings) {
    let d = &s.disk_and_io;
    let (download, crawl) = if d.custom_free_space_enabled {
        (
            d.min_free_download_mib.saturating_mul(MIB),
            d.min_free_crawl_mib.saturating_mul(MIB),
        )
    } else {
        (crate::retrieval::FREE_RESERVE, DEFAULT_CRAWL)
    };
    DOWNLOAD.store(download, Ordering::Relaxed);
    CRAWL.store(crawl, Ordering::Relaxed);
    CUSTOM_DISK.store(d.custom_free_space_enabled, Ordering::Relaxed);
    PAR2_DEOBFUSCATION.store(s.par2_deobfuscation.enabled, Ordering::Relaxed);
    BACKGROUND.store(d.background_io_priority_enabled, Ordering::Relaxed);
}
pub fn custom_free_space_enabled() -> bool {
    CUSTOM_DISK.load(Ordering::Relaxed)
}
pub fn download_free_reserve_bytes() -> u64 {
    DOWNLOAD.load(Ordering::Relaxed)
}
pub fn crawl_free_reserve_bytes() -> u64 {
    CRAWL.load(Ordering::Relaxed)
}
pub fn par2_deobfuscation_enabled() -> bool {
    PAR2_DEOBFUSCATION.load(Ordering::Relaxed)
}
pub fn background_io_priority_enabled() -> bool {
    BACKGROUND.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queue_auto_clear_bounds_and_defaults() {
        let mut s: UsenetQolSettings =
            serde_json::from_str(r#"{"queue_auto_clear":{"jobs":{"mode":"after_duration"}}}"#)
                .unwrap();
        assert_eq!(s.queue_auto_clear.downloads.mode, AutoClearMode::Never);
        assert_eq!(s.queue_auto_clear.jobs.after_minutes, 60);
        assert!(!s.queue_auto_clear.jobs.include_failed);
        s.queue_auto_clear.jobs.after_minutes = 43_201;
        assert!(validate_and_normalize(s.clone()).is_err());
        s.queue_auto_clear.jobs.after_minutes = 43_200;
        assert!(validate_and_normalize(s.clone()).is_ok());
        s.queue_auto_clear.downloads.after_minutes = 0;
        assert!(validate_and_normalize(s).is_err());
    }

    #[test]
    fn defaults_and_normalized_json_round_trip() {
        let mut s: UsenetQolSettings =
            serde_json::from_str(r#"{"propagation_delay":{},"future":true}"#).unwrap();
        assert_eq!(s, UsenetQolSettings::default());
        assert_eq!(s.propagation_delay.min_post_age_minutes, 15);
        assert!(!s.propagation_delay.enabled && s.disk_and_io.background_io_priority_enabled);
        assert_eq!(s.archive_trap_warnings.dangerous_extensions.len(), 21);
        s.provider_routing.overrides.insert(
            9_007_199_254_740_993,
            ProviderRoutingOverride {
                priority: Some(99),
                max_retention_days: Some(10_000),
            },
        );
        s.clutter_hygiene.companion_extensions = vec![" NFO ".into(), "nfo".into(), "X1".into()];
        let s = validate_and_normalize(s).unwrap();
        assert_eq!(s.clutter_hygiene.companion_extensions, ["nfo", "x1"]);
        assert_eq!(
            serde_json::from_str::<UsenetQolSettings>(&serde_json::to_string(&s).unwrap()).unwrap(),
            s
        );
    }

    #[test]
    fn invalid_limits_and_extensions_are_rejected() {
        for bad in [
            r#"{"propagation_delay":{"min_post_age_minutes":1441}}"#,
            r#"{"propagation_delay":{"retry_window_minutes":0}}"#,
            r#"{"propagation_delay":{"retry_delay_minutes":241}}"#,
            r#"{"disk_and_io":{"min_free_download_mib":255}}"#,
            r#"{"disk_and_io":{"min_free_crawl_mib":1048577}}"#,
            r#"{"clutter_hygiene":{"tiny_file_max_bytes":0}}"#,
            r#"{"clutter_hygiene":{"max_crosspost_groups":51}}"#,
            r#"{"provider_routing":{"overrides":{"1":{"priority":100}}}}"#,
            r#"{"provider_routing":{"overrides":{"2":{"max_retention_days":0}}}}"#,
            r#"{"archive_trap_warnings":{"dangerous_extensions":[".exe"]}}"#,
            r#"{"clutter_hygiene":{"companion_extensions":["abcdefghijklmnopq"]}}"#,
        ] {
            assert!(
                validate_and_normalize(serde_json::from_str(bad).unwrap()).is_err(),
                "{bad}"
            );
        }
        let mut s = UsenetQolSettings::default();
        s.archive_trap_warnings.dangerous_extensions = vec!["a".into(); 101];
        assert!(validate_and_normalize(s).is_err());
    }
}
