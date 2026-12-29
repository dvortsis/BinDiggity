use super::directory::{Directory, OpenMode, allow_existing};
use super::volume::Features;
use super::{persist, random_uuid};
use bindiggity_contracts::ContractError;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const DIRECTORIES: [&str; 10] = [
    "config",
    "credentials",
    "catalog",
    "cache",
    "staging",
    "downloads",
    "runtime",
    "scratch",
    "logs",
    "backups",
];

pub struct PrivateRootManager {
    path: PathBuf,
    uuid: String,
    pub(super) intents: std::sync::Mutex<()>,
    /// Staged downloads a running job is writing to; reconciliation skips them.
    pub(super) live_stages: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    pub(super) directory: Arc<Directory>,
    pub(super) layout: super::locations::StorageLayout,
    pub(super) changes: std::sync::Mutex<()>,
    #[cfg(windows)]
    watch: super::DriveWatch,
    _lock: File,
    pub(super) runtime: Arc<Directory>,
    pub(super) credentials: std::sync::Mutex<()>,
    /// Set once at startup when the operator supplies a vault key file (non-Windows).
    #[cfg(not(windows))]
    pub(super) vault_key: std::sync::OnceLock<super::credentials::VaultKey>,
}

impl PrivateRootManager {
    pub const MARKER: &str = ".bindiggity-root.json";
    pub const LEGACY_MARKER: &str = ".schmoozenet-root.json";

    /// The selected root's parent must already exist. On a drive that cannot keep the folder
    /// private, this fails before it creates anything.
    pub fn open(path: &Path) -> Result<Self, ContractError> {
        Self::open_on(path, features(path, false)?)
    }

    /// Also accepts an exFAT drive, where every account and program on the computer can read
    /// and change the data folder. Only for a user who agreed to that.
    pub fn open_without_permissions(path: &Path) -> Result<Self, ContractError> {
        Self::open_on(path, features(path, true)?)
    }

    pub(super) fn open_on(path: &Path, features: Features) -> Result<Self, ContractError> {
        let path = std::path::absolute(path).map_err(persist)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            allow_existing(std::fs::DirBuilder::new().mode(0o700).create(&path))?;
        }
        #[cfg(windows)]
        {
            super::windows_acl::own_new_files().map_err(persist)?;
            allow_existing(super::windows_acl::create(&path))?;
        }
        let mut directory = Directory::open(&path)?;
        directory.features = features;
        let directory = Arc::new(directory);
        verify_private(&directory)?;
        let runtime = directory.child("runtime", true)?;
        verify_private(&runtime)?;
        let lock = runtime
            .leaf("engine.lock", OpenMode::Lock)?
            .ok_or_else(|| persist("missing lock file"))?;
        verify_private_file(&runtime, &lock)?;
        // std uses nonblocking flock on Unix and exclusive LockFileEx on Windows.
        lock.try_lock().map_err(|e| {
            ContractError::PrivateRootInvalid(format!("exclusive engine lock: {e}"))
        })?;
        for name in DIRECTORIES {
            let child = directory.child(name, true)?;
            verify_private(&child)?;
        }
        // Recover from any crash between linking `.bindiggity-root.json` and unlinking `.root-*.tmp`
        // so stale temp links never trip `nlink() == 1` on Unix.
        for entry in std::fs::read_dir(&path).map_err(persist)? {
            let entry = entry.map_err(persist)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.starts_with(".root-")
                && name.ends_with(".tmp")
                && entry.file_type().map_err(persist)?.is_file()
            {
                directory.remove(name)?;
            }
        }
        // A crash while the provider accounts were saved leaves a copy of them, and one from
        // before a vault key was set is not encrypted.
        let runtime = directory.child("runtime", false)?;
        for entry in std::fs::read_dir(path.join("runtime")).map_err(persist)? {
            let entry = entry.map_err(persist)?;
            let name = entry.file_name();
            if let Some(name) = name.to_str()
                && name.starts_with(".providers-")
                && name.ends_with(".tmp")
                && entry.file_type().map_err(persist)?.is_file()
            {
                runtime.remove(name)?;
            }
        }
        let marker = match directory.leaf(Self::MARKER, OpenMode::Read)? {
            None => directory.leaf(Self::LEGACY_MARKER, OpenMode::Read)?,
            primary => primary,
        };
        let uuid = match marker {
            Some(marker) => {
                verify_private_file(&directory, &marker)?;
                let mut data = Vec::new();
                marker.take(4097).read_to_end(&mut data).map_err(persist)?;
                if data.len() > 4096 {
                    return Err(invalid_marker());
                }
                let json: serde_json::Value =
                    serde_json::from_slice(&data).map_err(|_| invalid_marker())?;
                if json["format_version"].as_u64() != Some(1) {
                    return Err(invalid_marker());
                }
                let id = json["root_uuid"].as_str().ok_or_else(invalid_marker)?;
                if id.len() != 36
                    || !id.bytes().enumerate().all(|(i, b)| {
                        if matches!(i, 8 | 13 | 18 | 23) {
                            b == b'-'
                        } else {
                            b.is_ascii_hexdigit()
                        }
                    })
                {
                    return Err(invalid_marker());
                }
                id.to_owned()
            }
            None => {
                let id = random_uuid()?;
                let temporary = format!(".root-{id}.tmp");
                let mut marker = directory
                    .leaf(&temporary, OpenMode::New)?
                    .ok_or_else(invalid_marker)?;
                write!(marker, "{{\"root_uuid\":\"{id}\",\"format_version\":1}}")
                    .map_err(persist)?;
                marker.sync_all().map_err(persist)?;
                drop(marker);
                super::rename_new(&directory, &temporary, Self::MARKER)?;
                id
            }
        };
        let layout = super::locations::StorageLayout::open(&path, &uuid, &directory)?;
        Ok(Self {
            layout,
            changes: Default::default(),
            path,
            uuid,
            directory,
            #[cfg(windows)]
            watch: Default::default(),
            _lock: lock,
            runtime,
            credentials: Default::default(),
            #[cfg(not(windows))]
            vault_key: Default::default(),
            intents: Default::default(),
            live_stages: Default::default(),
        })
    }

    pub(crate) fn downloads_dir(&self) -> Result<Arc<Directory>, ContractError> {
        Ok(self.layout.downloads.directory.clone())
    }

    /// `cache/<name>`, or `None` when it does not exist and `create` is off.
    pub(crate) fn cache_dir(
        &self,
        name: &str,
        create: bool,
    ) -> Result<Option<Arc<Directory>>, ContractError> {
        if !create
            && matches!(std::fs::symlink_metadata(self.cache_path().join(name)),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        {
            return Ok(None);
        }
        let cache = &self.layout.cache.directory;
        cache.child(name, create).map(Some)
    }

    pub fn root_uuid(&self) -> &str {
        &self.uuid
    }
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Tells later whether the drive is still there.
    #[cfg(windows)]
    pub fn drive_watch(&self) -> std::io::Result<super::DriveWatch> {
        self.refresh_drive_watch().map_err(std::io::Error::other)?;
        Ok(self.watch.clone())
    }

    // Both desktop entry points subscribe before apply_locations runs.
    #[cfg(windows)]
    pub(super) fn refresh_drive_watch(&self) -> Result<(), ContractError> {
        let mut folders = vec![self.directory.clone()];
        if self.downloads_is_separate() {
            folders.push(self.layout.downloads.directory.clone());
        }
        if self.cache_is_separate() {
            folders.push(self.layout.cache.directory.clone());
        }
        *self.watch.folders.write().map_err(persist)? = folders;
        Ok(())
    }
}

/// Leaf of the default cold root inside the hot root.
pub const DEFAULT_COLD_LEAF: &str = "cold";

/// One RocksDB data directory. Slot 0 is always the cold root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathSlot {
    pub slot: u32,
    pub path: PathBuf,
    pub target_size_bytes: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColdBackupMode {
    /// One directory, so the engine can take an online RocksDB `Checkpoint`.
    OnlineCheckpoint,
    /// Several `db_paths` slots. Stop the engine and copy each slot while the store is closed.
    QuiescentClosedStore,
}

/// Hot (SQLite + private root) and cold (RocksDB) storage locations.
///
/// To span volumes, prefer an OS-level pool (an Unraid Btrfs/ZFS pool or Windows Storage
/// Spaces) under a single cold root. RocksDB then stays one directory and backups use online
/// `Checkpoint`. Extra `path_slot_mapping` entries are a fallback descriptor for multi-`db_paths`
/// layouts. Those layouts can only be backed up or restored quiescently with the store closed,
/// and the store currently opens slot 0 only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DualRootConfig {
    pub hot_root: PathBuf,
    pub cold_root: PathBuf,
    pub cold_is_default: bool,
    pub path_slot_mapping: Vec<PathSlot>,
}

impl DualRootConfig {
    /// `<hot_root>/cold`, without touching the filesystem.
    pub fn default_for(hot_root: &Path) -> Self {
        let cold_root = hot_root.join(DEFAULT_COLD_LEAF);
        Self {
            hot_root: hot_root.to_owned(),
            path_slot_mapping: vec![PathSlot {
                slot: 0,
                path: cold_root.clone(),
                target_size_bytes: None,
            }],
            cold_root,
            cold_is_default: true,
        }
    }

    pub fn backup_mode(&self) -> ColdBackupMode {
        if self.path_slot_mapping.len() > 1 {
            ColdBackupMode::QuiescentClosedStore
        } else {
            ColdBackupMode::OnlineCheckpoint
        }
    }

    /// Append fallback `db_paths` slots. Each must be disjoint from the hot root and every other
    /// slot and contain no symlinks, junctions or reparse points.
    pub fn with_extra_slots(
        mut self,
        extra: &[(PathBuf, Option<u64>)],
    ) -> Result<Self, ContractError> {
        let mut seen = vec![normalized(&self.hot_root)?, normalized(&self.cold_root)?];
        let mut slots = vec![PathSlot {
            slot: 0,
            path: self.cold_root.clone(),
            target_size_bytes: None,
        }];
        for (path, target_size_bytes) in extra {
            let path = checked_cold_dir(path)?;
            let key = normalized(&path)?;
            if seen
                .iter()
                .any(|other| key.starts_with(other) || other.starts_with(&key))
            {
                return Err(ContractError::PrivateRootInvalid(
                    "cold path slots must not overlap the hot root or each other".into(),
                ));
            }
            seen.push(key);
            slots.push(PathSlot {
                slot: slots.len() as u32,
                path,
                target_size_bytes: *target_size_bytes,
            });
        }
        self.path_slot_mapping = slots;
        Ok(self)
    }
}

/// Validate a hot root and an optional cold root. `None` selects `<hot_root>/cold`.
///
/// The cold root must not equal or nest with the hot root except as the default `<hot_root>/cold`.
/// Its ancestors and any existing tree must contain no symlinks, junctions or reparse points,
/// and an existing cold root must be an owner-only directory.
pub fn validate_cold_root(
    hot_root: &Path,
    cold_root: Option<&Path>,
) -> Result<DualRootConfig, ContractError> {
    let hot = contained(hot_root)?;
    let default = hot.join(DEFAULT_COLD_LEAF);
    let cold = contained(cold_root.unwrap_or(&default))?;
    let (hot_key, cold_key) = (normalized(&hot)?, normalized(&cold)?);
    let cold_is_default = cold_key == normalized(&default)?;
    if !cold_is_default && (cold_key.starts_with(&hot_key) || hot_key.starts_with(&cold_key)) {
        return Err(ContractError::PrivateRootInvalid(
            "cold root must not equal or nest with the hot root other than <hot_root>/cold".into(),
        ));
    }
    let cold = checked_cold_dir(&cold)?;
    let mut config = DualRootConfig::default_for(&hot);
    if !cold_is_default {
        config.cold_root = cold.clone();
        config.cold_is_default = false;
        config.path_slot_mapping[0].path = cold;
    }
    Ok(config)
}

fn unsafe_cold(err: impl std::fmt::Display) -> ContractError {
    ContractError::UnsafePathRedirection(err.to_string())
}

pub(super) fn contained(path: &Path) -> Result<PathBuf, ContractError> {
    bindiggity_cold_store::ColdStore::checked_path(path).map_err(unsafe_cold)
}

// Proof-1 containment: no redirection above or inside the directory, and owner-only if present.
fn checked_cold_dir(path: &Path) -> Result<PathBuf, ContractError> {
    let path = contained(path)?;
    bindiggity_cold_store::verify_no_reparse_tree(&path).map_err(unsafe_cold)?;
    if path.try_exists().map_err(persist)? {
        verify_private(&Directory::open(&path)?)?;
    }
    Ok(path)
}

// Canonicalize the nearest existing ancestor so aliases of fresh roots compare equal.
pub(super) fn normalized(path: &Path) -> Result<PathBuf, ContractError> {
    let mut missing = Vec::new();
    let mut existing = path;
    let base = loop {
        match std::fs::canonicalize(existing) {
            Ok(base) => break base,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                missing.push(existing.file_name().ok_or_else(|| persist(e))?);
                existing = existing.parent().ok_or_else(|| persist("missing root"))?;
            }
            Err(e) => return Err(persist(e)),
        }
    };
    let full = missing.into_iter().rev().fold(base, |p, leaf| p.join(leaf));
    #[cfg(windows)]
    let full = PathBuf::from(
        full.to_str()
            .ok_or_else(|| unsafe_cold("invalid Windows path"))?
            .to_lowercase(),
    );
    Ok(full)
}

fn invalid_marker() -> ContractError {
    ContractError::PrivateRootInvalid(
        "invalid private root marker or unsupported format version".into(),
    )
}

#[cfg(windows)]
pub(super) fn features(
    path: &Path,
    accept_no_permissions: bool,
) -> Result<Features, ContractError> {
    let invalid = |text| Err(ContractError::PrivateRootInvalid(text));
    let volume = match super::Volume::of(path) {
        Ok(volume) => volume,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return invalid(format!("there is no drive for {}", path.display()));
        }
        Err(err) => return Err(persist(err)),
    };
    let (drive, file_system) = (&volume.drive, &volume.file_system);
    if !volume.has_permissions() && !volume.is_usable_without_permissions() {
        return invalid(format!(
            "{drive} uses {file_system}. The data folder needs NTFS or exFAT on a drive of this computer"
        ));
    }
    if !volume.has_permissions() && !accept_no_permissions {
        return invalid(format!(
            "{drive} uses {file_system}, which has no permissions, so other accounts and programs on this computer could read and change the data folder"
        ));
    }
    Ok(volume.features)
}

#[cfg(unix)]
pub(super) fn features(_: &Path, _: bool) -> Result<Features, ContractError> {
    Ok(Features::ALL)
}

pub(super) fn verify_private(directory: &Directory) -> Result<(), ContractError> {
    if !directory.features.permissions {
        return Ok(());
    }
    let file = &directory.file;
    #[cfg(windows)]
    {
        super::windows_acl::verify(file)
            .map_err(|e| ContractError::PrivateRootInvalid(e.to_string()))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata().map_err(persist)?;
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o7777 != 0o700 {
            return Err(ContractError::PrivateRootInvalid(
                "expected owner-only 0700 directory".into(),
            ));
        }
        Ok(())
    }
}

/// `file` is in `directory`.
pub(super) fn verify_private_file(directory: &Directory, file: &File) -> Result<(), ContractError> {
    if !directory.features.permissions {
        return Ok(());
    }
    #[cfg(windows)]
    {
        super::windows_acl::verify(file)
            .map_err(|e| ContractError::PrivateRootInvalid(e.to_string()))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata().map_err(persist)?;
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 || meta.nlink() != 1
        {
            return Err(ContractError::PrivateRootInvalid(
                "expected a private regular file with one link".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod dual_root_tests {
    use super::*;
    use crate::catalog::test_support::unique_temp_dir;

    fn private_dir(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        #[cfg(windows)]
        super::super::windows_acl::create(path).unwrap();
    }

    fn explicit(hot: &Path, cold: &Path) -> Result<DualRootConfig, ContractError> {
        validate_cold_root(hot, Some(cold))
    }

    fn redirect(link: &Path, target: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            let out = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .unwrap();
            assert!(out.status.success(), "mklink /J failed: {out:?}");
        }
    }

    #[test]
    fn cold_root_defaults_inside_hot_root_with_one_online_slot() {
        let base = unique_temp_dir("dual_root_default");
        let hot = base.join("hot");
        let config = validate_cold_root(&hot, None).unwrap();
        assert!(config.cold_is_default);
        assert_eq!(config.cold_root, config.hot_root.join(DEFAULT_COLD_LEAF));
        assert_eq!(config.backup_mode(), ColdBackupMode::OnlineCheckpoint);
        assert_eq!(
            config.path_slot_mapping,
            [PathSlot {
                slot: 0,
                path: config.cold_root.clone(),
                target_size_bytes: None,
            }]
        );
        // Naming the default explicitly is the same configuration.
        assert_eq!(explicit(&hot, &hot.join("cold")).unwrap(), config);
        assert_eq!(DualRootConfig::default_for(&config.hot_root), config);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn explicit_cold_root_must_be_disjoint_from_hot_root() {
        let base = unique_temp_dir("dual_root_disjoint");
        let hot = base.join("hot");
        private_dir(&hot);
        let cold = base.join("UsenetCold");
        private_dir(&cold);
        let config = explicit(&hot, &cold).unwrap();
        assert!(!config.cold_is_default);
        assert_eq!(config.path_slot_mapping[0].path, config.cold_root);
        for conflict in [
            hot.clone(),
            hot.join("catalog"),
            hot.join("cold").join("nested"),
            base.clone(),
        ] {
            let error = explicit(&hot, &conflict).unwrap_err();
            assert!(
                matches!(error, ContractError::PrivateRootInvalid(_)),
                "{conflict:?}: {error:?}"
            );
        }
        assert!(explicit(&hot, &hot.join("..").join("cold")).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn cold_root_rejects_links_above_or_inside_it() {
        let base = unique_temp_dir("dual_root_reparse");
        let hot = base.join("hot");
        let real = base.join("real");
        private_dir(&real);
        let link = base.join("link");
        redirect(&link, &real);
        for cold in [link.clone(), link.join("UsenetCold")] {
            let error = explicit(&hot, &cold).unwrap_err();
            assert!(
                matches!(error, ContractError::UnsafePathRedirection(_)),
                "{cold:?}: {error:?}"
            );
        }
        // A redirection anywhere inside an existing cold tree is also rejected.
        let cold = base.join("cold");
        private_dir(&cold);
        redirect(&cold.join("escape"), &real);
        assert!(matches!(
            explicit(&hot, &cold),
            Err(ContractError::UnsafePathRedirection(_))
        ));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn existing_cold_root_must_be_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let base = unique_temp_dir("dual_root_private");
        let cold = base.join("cold");
        private_dir(&cold);
        std::fs::set_permissions(&cold, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            explicit(&base.join("hot"), &cold),
            Err(ContractError::PrivateRootInvalid(_))
        ));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn extra_db_path_slots_require_quiescent_backup_and_must_not_overlap() {
        let base = unique_temp_dir("dual_root_slots");
        let hot = base.join("hot");
        let config = explicit(&hot, &base.join("cold0")).unwrap();
        let spanned = config
            .clone()
            .with_extra_slots(&[(base.join("cold1"), Some(1 << 40))])
            .unwrap();
        assert_eq!(spanned.backup_mode(), ColdBackupMode::QuiescentClosedStore);
        assert_eq!(
            spanned
                .path_slot_mapping
                .iter()
                .map(|s| (s.slot, s.target_size_bytes))
                .collect::<Vec<_>>(),
            [(0u32, None), (1u32, Some(1u64 << 40))]
        );
        let json = serde_json::to_string(&spanned).unwrap();
        assert_eq!(
            serde_json::from_str::<DualRootConfig>(&json).unwrap(),
            spanned
        );
        for overlap in [
            base.join("cold0"),
            base.join("cold0").join("x"),
            hot.join("slot"),
            base.clone(),
        ] {
            assert!(
                config
                    .clone()
                    .with_extra_slots(&[(overlap.clone(), None)])
                    .is_err(),
                "{overlap:?}"
            );
        }
        assert!(
            config
                .with_extra_slots(&[(base.join("a"), None), (base.join("a").join("b"), None)])
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
