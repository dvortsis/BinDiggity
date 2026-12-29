//! Per-catalog locations. Only startup can replace a live directory handle.
use super::{
    Directory, OpenMode, PrivateRootManager,
    lifecycle::volume_space,
    persist,
    private_root::{contained, features, normalized, verify_private, verify_private_file},
    random_uuid, validate_leaf,
    volume::Features,
};
use crate::catalog::SqliteCatalog;
use bindiggity_contracts::ContractError;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
type Result<T> = std::result::Result<T, ContractError>;
const CONFIG: &str = "storage-locations.json";
const MARKER: &str = ".bindiggity-storage.json";
fn invalid(msg: impl std::fmt::Display) -> ContractError {
    ContractError::PrivateRootInvalid(msg.to_string())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Downloads,
    Cache,
}
impl Role {
    fn name(self) -> &'static str {
        match self {
            Self::Downloads => "downloads",
            Self::Cache => "cache",
        }
    }
    fn folder(self) -> &'static str {
        match self {
            Self::Downloads => "BinDiggity Downloads",
            Self::Cache => "BinDiggity Cache",
        }
    }
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Marker {
    version: u8,
    root_uuid: String,
    directory_uuid: String,
    role: Role,
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Target {
    path: PathBuf,
    marker: Marker,
    volume_guid: String,
    volume_serial: u64,
    accept_no_permissions: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DownloadsSwitch {
    previous: Option<String>,
    target: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    version: u8,
    root_uuid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    downloads_switch: Option<DownloadsSwitch>,
    downloads: Option<Target>,
    cache: Option<Target>,
    #[serde(default)]
    pending: BTreeMap<Role, Option<Target>>,
    #[serde(default)]
    pending_error: BTreeMap<Role, String>,
}
impl Config {
    fn active(&self, r: Role) -> &Option<Target> {
        match r {
            Role::Downloads => &self.downloads,
            Role::Cache => &self.cache,
        }
    }
    fn load(dir: &Arc<Directory>, id: &str) -> Result<Self> {
        let cfg: Self =
            read(dir.child("config", false)?.as_ref(), CONFIG)?.unwrap_or_else(|| Self {
                version: 1,
                root_uuid: id.into(),
                downloads_switch: None,
                downloads: None,
                cache: None,
                pending: Default::default(),
                pending_error: Default::default(),
            });
        if cfg.version != 1 || cfg.root_uuid != id {
            return Err(invalid(
                "Wrong catalog or unsupported storage-locations.json",
            ));
        }
        Ok(cfg)
    }
    fn save(&self, dir: &Arc<Directory>) -> Result<()> {
        write(dir.child("config", false)?.as_ref(), CONFIG, self)
    }
    fn validate(&self, path: &Path, data: &Path, role: Role, include_pending: bool) -> Result<()> {
        let key = normalized(path)?;
        let check = |other: &Path| -> Result<()> {
            let other = normalized(other)?;
            if key.starts_with(&other) || other.starts_with(&key) {
                return Err(invalid(
                    "Storage folders must be separate from data, program, cold storage and one another",
                ));
            }
            Ok(())
        };
        check(data)?;
        let exe = std::env::current_exe().map_err(persist)?;
        check(
            exe.parent()
                .ok_or_else(|| invalid("missing program directory"))?,
        )?;
        if let Some(cold) = std::env::var_os("BINDIGGITY_COLD_ROOT").filter(|p| !p.is_empty()) {
            check(Path::new(&cold))?
        }
        for r in [Role::Downloads, Role::Cache] {
            for t in [
                self.active(r).as_ref(),
                self.pending
                    .get(&r)
                    .filter(|_| include_pending)
                    .and_then(Option::as_ref),
            ]
            .into_iter()
            .flatten()
            {
                if role != r || t.path != path {
                    check(&t.path)?
                }
            }
        }
        Ok(())
    }
}
fn read<T: serde::de::DeserializeOwned>(dir: &Directory, name: &str) -> Result<Option<T>> {
    let Some(file) = dir.leaf(name, OpenMode::Read)? else {
        return Ok(None);
    };
    verify_private_file(dir, &file)?;
    if file.metadata().map_err(persist)?.len() > 65536 {
        return Err(invalid("Oversized storage configuration"));
    }
    serde_json::from_reader(file.take(65537))
        .map(Some)
        .map_err(|e| invalid(format!("Invalid {name}: {e}")))
}
fn write(dir: &Directory, name: &str, value: &impl Serialize) -> Result<()> {
    let tmp = format!(".storage-{}.tmp", random_uuid()?);
    let mut file = dir
        .leaf(&tmp, OpenMode::New)?
        .ok_or_else(|| persist("missing temporary file"))?;
    let bytes = serde_json::to_vec_pretty(value).map_err(persist)?;
    if bytes.len() > 65536 {
        return Err(invalid("Storage configuration is too large"));
    }
    file.write_all(&bytes).map_err(persist)?;
    file.sync_all().map_err(persist)?;
    drop(file);
    if name == MARKER {
        super::rename_new(dir, &tmp, name)
    } else {
        dir.replace(&tmp, name)
    }
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Probe {
    volume_guid: String,
    volume_serial: u64,
    file_system: String,
    has_permissions: bool,
}
impl Probe {
    fn matches(&self, guid: &str, serial: u64) -> bool {
        if !self.volume_guid.is_empty() && !guid.is_empty() {
            self.volume_guid.eq_ignore_ascii_case(guid)
        } else {
            self.volume_serial == serial
        }
    }
    #[cfg(windows)]
    fn of(path: &Path) -> Result<Self> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
        };
        let vol = super::Volume::of(path).map_err(persist)?;
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut mount = vec![0; 32768];
        let mut guid = [0; 64];
        // SAFETY: null terminated input and writable buffers of the indicated lengths.
        unsafe {
            if GetVolumePathNameW(wide.as_ptr(), mount.as_mut_ptr(), mount.len() as u32) == 0
                || GetVolumeNameForVolumeMountPointW(mount.as_ptr(), guid.as_mut_ptr(), 64) == 0
            {
                return Err(persist(std::io::Error::last_os_error()));
            }
        }
        Ok(Self {
            volume_guid: String::from_utf16_lossy(
                &guid[..guid.iter().position(|&v| v == 0).unwrap_or(64)],
            ),
            volume_serial: vol.serial.into(),
            has_permissions: vol.has_permissions(),
            file_system: vol.file_system,
        })
    }
    #[cfg(unix)]
    fn of(path: &Path) -> Result<Self> {
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            volume_guid: String::new(),
            volume_serial: path.metadata().map_err(persist)?.dev(),
            has_permissions: true,
            file_system: "Unix".into(),
        })
    }
}
pub(super) struct ManagedDirectory {
    path: PathBuf,
    pub(super) directory: Arc<Directory>,
    target: Option<Target>,
    probe: Probe,
}
pub(super) struct StorageLayout {
    pub(super) downloads: ManagedDirectory,
    pub(super) cache: ManagedDirectory,
    data: Probe,
}
fn parent_of(path: &Path) -> Result<&Path> {
    path.parent()
        .ok_or_else(|| invalid("Choose an existing parent folder"))
}
fn open_parent(path: &Path, accept: bool) -> Result<Arc<Directory>> {
    if !path.is_absolute() {
        return Err(invalid("Choose an absolute storage path"));
    }
    contained(path)?;
    let parent = parent_of(path)?;
    // checked_path rejects redirects component by component. Windows permits
    // traversal through ancestors where listing the directory is forbidden.
    // Keep the chosen parent pinned for the lifetime of the managed child.
    #[cfg(windows)]
    let mut dir = {
        let mut parent_handle = Directory::open(parent)?;
        parent_handle.separate = true;
        contained(path)?;
        Arc::new(parent_handle)
    };
    #[cfg(unix)]
    let mut dir = {
        let mut dir = Arc::new(Directory::open(Path::new("/"))?);
        for part in parent.components().skip(1) {
            let name = part
                .as_os_str()
                .to_str()
                .ok_or_else(|| invalid("Invalid storage parent"))?;
            dir = dir.child(name, false)?;
        }
        dir
    };
    #[cfg(windows)]
    if super::Volume::of(parent).map_err(persist)?.network {
        return Err(invalid("Choose a local drive for managed storage"));
    }
    Arc::get_mut(&mut dir)
        .ok_or_else(|| invalid("Parent is in use"))?
        .features = features(parent, accept)?;
    Ok(dir)
}
fn marker(dir: &Directory, role: Role, id: &str) -> Result<Option<Marker>> {
    verify_private(dir)?;
    let m: Option<Marker> = read(dir, MARKER)?;
    if let Some(m) = &m
        && (m.role != role
            || m.root_uuid != id
            || m.version != 1
            || uuid::Uuid::parse_str(&m.directory_uuid).is_err())
    {
        return Err(invalid(
            "Storage marker belongs to another catalog or role, or is damaged",
        ));
    }
    Ok(m)
}
impl StorageLayout {
    pub(super) fn open(data: &Path, id: &str, dir: &Arc<Directory>) -> Result<Self> {
        let cfg = Config::load(dir, id)?;
        let load = |r| {
            Self::load(data, dir, &cfg, r).map_err(|e| {
                invalid(format!("Cannot open {r:?}. Reconnect the original drive and check its folder and marker. {e}"))
            })
        };
        Ok(Self {
            data: Probe::of(data)?,
            downloads: load(Role::Downloads)?,
            cache: load(Role::Cache)?,
        })
    }
    fn load(data: &Path, dir: &Arc<Directory>, cfg: &Config, r: Role) -> Result<ManagedDirectory> {
        let target = cfg.active(r).clone();
        let (path, directory) = if let Some(t) = &target {
            if t.path.file_name() != Some(r.folder().as_ref()) {
                return Err(invalid("Unexpected managed folder name"));
            }
            let parent = open_parent(&t.path, t.accept_no_permissions)?;
            cfg.validate(&t.path, data, r, false)?;
            let child = parent.child(r.folder(), false)?;
            let p = Probe::of(&t.path)?;
            if !p.matches(&t.volume_guid, t.volume_serial)
                || marker(&child, r, &cfg.root_uuid)?.as_ref() != Some(&t.marker)
            {
                return Err(invalid("Storage drive or marker changed"));
            }
            (t.path.clone(), child)
        } else {
            (data.join(r.name()), dir.child(r.name(), false)?)
        };
        let probe = Probe::of(&path)?;
        Ok(ManagedDirectory {
            path,
            directory,
            target,
            probe,
        })
    }
}
#[derive(Clone, Serialize)]
pub struct Preview {
    pub role: Role,
    pub path: PathBuf,
    pub different_volume: bool,
    pub has_permissions: bool,
    pub file_system: String,
    pub free_bytes: u64,
    #[serde(skip)]
    probe: Probe,
}
#[derive(Serialize, Default)]
pub struct Blocking {
    pub local_copies: i64,
    pub local_bytes: i64,
    pub partials: i64,
    pub partial_bytes: i64,
    pub deletions: i64,
    pub deletion_bytes: i64,
}
impl Blocking {
    fn ensure_empty(&self) -> Result<()> {
        if self.local_copies + self.partials + self.deletions > 0 {
            return Err(ContractError::InvalidQuery(format!(
                "Move or delete {} saved downloads ({} bytes), clear {} unfinished downloads ({} bytes) and finish {} pending deletions ({} bytes) before changing Downloads. Automatic relocation is not yet supported.",
                self.local_copies,
                self.local_bytes,
                self.partials,
                self.partial_bytes,
                self.deletions,
                self.deletion_bytes
            )));
        }
        Ok(())
    }
}
pub fn blocking(cat: &SqliteCatalog) -> Result<Blocking> {
    // Each aggregate sees the same SQLite snapshot. A partial and its operation
    // are one blocker, even when the user has cleared it from the queue.
    blockers(&cat.lock()?.conn)
}
fn blockers(conn: &rusqlite::Connection) -> Result<Blocking> {
    conn.query_row(
        "WITH saved AS (
            SELECT count(*), coalesce(sum(byte_size),0) FROM local_copies
            WHERE managed_rel_path GLOB 'downloads/*'
         ), unfinished AS (
            SELECT count(*), coalesce(sum(coalesce(
                (SELECT sum(range_end-range_start) FROM download_partial_extents WHERE op_id=o.op_id),
                expected_size)),0)
            FROM filesystem_operations o
            WHERE dest_root_kind='downloads' AND state IN ('staging','publishing')
         ), deletions AS (
            SELECT count(*), coalesce(sum(expected_size),0) FROM pending_local_deletions
            WHERE managed_rel_path GLOB 'downloads/*'
         )
         SELECT * FROM saved, unfinished, deletions",
        [],
        |r| Ok(Blocking {
            local_copies:r.get(0)?, local_bytes:r.get(1)?,
            partials:r.get(2)?, partial_bytes:r.get(3)?,
            deletions:r.get(4)?, deletion_bytes:r.get(5)?,
        }),
    ).map_err(persist)
}
impl PrivateRootManager {
    pub fn ensure_download_parents(&self, parents: &str) -> Result<()> {
        let mut dir = self.downloads_dir()?;
        for component in parents.split('/') {
            dir = dir.child(component, true)?;
            verify_private(&dir)?;
        }
        Ok(())
    }
    pub fn downloads_path(&self) -> &Path {
        &self.layout.downloads.path
    }
    pub fn cache_path(&self) -> &Path {
        &self.layout.cache.path
    }
    pub fn downloads_is_separate(&self) -> bool {
        self.layout.downloads.target.is_some()
    }
    pub fn cache_is_separate(&self) -> bool {
        self.layout.cache.target.is_some()
    }
    pub(crate) fn downloads_features(&self) -> Features {
        self.layout.downloads.directory.features
    }
    pub(crate) fn cache_features(&self) -> Features {
        self.layout.cache.directory.features
    }
    fn managed(&self, r: Role) -> &ManagedDirectory {
        match r {
            Role::Downloads => &self.layout.downloads,
            Role::Cache => &self.layout.cache,
        }
    }
    pub fn same_volume_as_data(&self, r: Role) -> bool {
        let p = &self.managed(r).probe;
        self.layout.data.matches(&p.volume_guid, p.volume_serial)
    }
    pub(crate) fn destination_dir(&self, kind: &str) -> Result<Arc<Directory>> {
        match kind {
            "downloads" => self.downloads_dir(),
            "cache" => Ok(self.layout.cache.directory.clone()),
            "backups" => self.directory.child(kind, false),
            _ => Err(invalid("Unknown managed destination")),
        }
    }
    pub fn resolve_managed_path(&self, rel: &str) -> Result<PathBuf> {
        let mut parts = rel.split('/');
        let mut path = match parts.next() {
            Some("downloads") => self.downloads_path().to_owned(),
            Some("cache") => self.cache_path().to_owned(),
            Some("backups") => self.path().join("backups"),
            _ => return Err(invalid("Unknown managed destination")),
        };
        for leaf in parts {
            validate_leaf(leaf)?;
            path.push(leaf)
        }
        Ok(path)
    }
    fn config(&self) -> Result<Config> {
        Config::load(&self.directory, self.root_uuid())
    }
    pub fn preview_location(&self, role: Role, parent: &Path) -> Result<Preview> {
        let path = parent.join(role.folder());
        let dir = open_parent(&path, true)?;
        self.config()?.validate(&path, self.path(), role, true)?;
        if path.try_exists().map_err(persist)? {
            let child = dir.child(role.folder(), false)?;
            if marker(&child, role, self.root_uuid())?.is_none()
                && std::fs::read_dir(&path).map_err(persist)?.next().is_some()
            {
                return Err(invalid(
                    "Choose another parent. The managed subfolder is not empty.",
                ));
            }
        }
        let probe = Probe::of(parent)?;
        let free_bytes = volume_space(parent)?.1;
        if free_bytes == 0 {
            return Err(invalid("No free space on this drive"));
        }
        Ok(Preview {
            role,
            path,
            different_volume: !self
                .layout
                .data
                .matches(&probe.volume_guid, probe.volume_serial),
            has_permissions: probe.has_permissions,
            file_system: probe.file_system.clone(),
            free_bytes,
            probe,
        })
    }
    pub fn request_location(
        &self,
        cat: &SqliteCatalog,
        role: Role,
        pick: Option<&Preview>,
        accept_different_volume: bool,
        accept_no_permissions: bool,
    ) -> Result<()> {
        let _guard = self.changes.lock().map_err(persist)?;
        let mut cfg = self.config()?;
        self.queue_location(
            &mut cfg,
            cat,
            role,
            pick,
            accept_different_volume,
            accept_no_permissions,
        )?;
        cfg.save(&self.directory)
    }
    fn queue_location(
        &self,
        cfg: &mut Config,
        cat: &SqliteCatalog,
        role: Role,
        pick: Option<&Preview>,
        accept_different_volume: bool,
        accept_no_permissions: bool,
    ) -> Result<()> {
        if role == Role::Downloads {
            blocking(cat)?.ensure_empty()?
        }
        let target = if let Some(old) = pick {
            let p = self.preview_location(role, parent_of(&old.path)?)?;
            if p.role != old.role
                || p.probe != old.probe
                || p.path != old.path
                || (p.different_volume && !accept_different_volume)
                || (!p.has_permissions && !accept_no_permissions)
            {
                return Err(invalid(
                    "Choose the folder again and accept the required privacy warnings",
                ));
            }
            let parent = open_parent(&p.path, accept_no_permissions)?;
            let dir = parent.child(role.folder(), true)?;
            let marker = match marker(&dir, role, self.root_uuid())? {
                Some(m) => m,
                None => {
                    if std::fs::read_dir(&p.path)
                        .map_err(persist)?
                        .next()
                        .is_some()
                    {
                        return Err(invalid("Managed folder is not empty"));
                    }
                    let m = Marker {
                        version: 1,
                        root_uuid: self.root_uuid().into(),
                        directory_uuid: random_uuid()?,
                        role,
                    };
                    write(&dir, MARKER, &m)?;
                    parent.sync()?;
                    m
                }
            };
            Some(Target {
                path: p.path,
                marker,
                volume_guid: p.probe.volume_guid,
                volume_serial: p.probe.volume_serial,
                accept_no_permissions: !p.has_permissions,
            })
        } else {
            None
        };
        if &target == cfg.active(role) {
            cfg.pending.remove(&role);
        } else {
            cfg.pending.insert(role, target);
        }
        cfg.pending_error.remove(&role);
        Ok(())
    }
    /// Save all approved installer choices together, even if setup is interrupted.
    pub fn install_locations(&self, cat: &SqliteCatalog, choices: &[Preview]) -> Result<()> {
        let _guard = self.changes.lock().map_err(persist)?;
        if self
            .directory
            .child("config", false)?
            .leaf(CONFIG, OpenMode::Read)?
            .is_some()
        {
            return Ok(());
        }
        let mut cfg = self.config()?;
        for p in choices {
            cfg.validate(&p.path, self.path(), p.role, true)?;
            self.queue_location(
                &mut cfg,
                cat,
                p.role,
                Some(p),
                p.different_volume,
                !p.has_permissions,
            )?;
        }
        cfg.save(&self.directory)
    }
    pub fn cancel_location(&self, r: Role) -> Result<()> {
        let _guard = self.changes.lock().map_err(persist)?;
        let mut cfg = self.config()?;
        cfg.pending.remove(&r);
        cfg.pending_error.remove(&r);
        cfg.save(&self.directory)
    }
    pub fn location_status(
        &self,
        cat: &SqliteCatalog,
        can_edit: bool,
    ) -> Result<serde_json::Value> {
        use serde_json::json;
        let cfg = self.config()?;
        let status = |path: &Path, p: &Probe, permissions: bool, role: Option<Role>| {
            let space = Probe::of(path)
                .ok()
                .filter(|actual| actual.matches(&p.volume_guid, p.volume_serial))
                .and_then(|_| volume_space(path).ok());
            let pending = role.and_then(|r| {
                cfg.pending.get(&r).map(|t| {
                    t.as_ref()
                        .map_or_else(|| self.path().join(r.name()), |t| t.path.clone())
                })
            });
            json!({
                "path": path,
                "custom": role.is_some_and(|r|self.managed(r).target.is_some()),
                "file_system": p.file_system,
                "has_permissions": permissions,
                "free_bytes": space.map(|v|v.1),
                "used_bytes": space.map(|v|v.0.saturating_sub(v.1)),
                "available": space.is_some() && path.is_dir(),
                "different_volume": role.is_some_and(|r|!self.same_volume_as_data(r)),
                "pending": pending,
                "pending_error": role.and_then(|r|cfg.pending_error.get(&r)),
            })
        };
        Ok(json!({
            "data": status(self.path(), &self.layout.data, self.directory.features.permissions, None),
            "downloads": status(self.downloads_path(), &self.layout.downloads.probe, self.downloads_features().permissions, Some(Role::Downloads)),
            "cache": status(self.cache_path(), &self.layout.cache.probe, self.cache_features().permissions, Some(Role::Cache)),
            "downloads_blocking": blocking(cat)?,
            "restart_required": !cfg.pending.is_empty(),
            "can_edit": can_edit,
        }))
    }
    pub fn check_downloads_identity(&self, cat: &SqliteCatalog) -> Result<()> {
        let recorded = recorded_identity(&cat.lock()?.conn)?;
        if recorded != identity(&self.layout.downloads)? {
            return Err(invalid(
                "The restored catalog belongs to a different Downloads folder. Restore the matching catalog and storage-locations.json before starting BinDiggity.",
            ));
        }
        Ok(())
    }
    /// Requires unique ownership of the engine lock and no live workers.
    pub fn apply_locations(self: &mut Arc<Self>, cat: &SqliteCatalog) -> Result<()> {
        if Arc::get_mut(self).is_none() {
            return Err(invalid(
                "Storage changes require exclusive startup ownership",
            ));
        }
        let mut cfg = self.config()?;
        // Only exclusive startup may finish a switch. Snapshot validation always
        // uses the strict, read-only identity check.
        if let Some(intent) = cfg.downloads_switch.take() {
            if identity(&self.layout.downloads)? != intent.target {
                return Err(invalid("Downloads switch target changed"));
            }
            finish_switch(cat, &intent, || Ok(()))?;
            cfg.save(&self.directory)?;
        }
        self.check_downloads_identity(cat)?;
        for r in [Role::Downloads, Role::Cache] {
            let Some(target) = cfg.pending.remove(&r) else {
                continue;
            };
            let old = cfg.active(r).clone();
            match r {
                Role::Downloads => cfg.downloads = target.clone(),
                Role::Cache => cfg.cache = target.clone(),
            }
            let prepare = || -> Result<ManagedDirectory> {
                let next = StorageLayout::load(self.path(), &self.directory, &cfg, r)?;
                match r {
                    Role::Downloads => blocking(cat)?.ensure_empty()?,
                    Role::Cache => {
                        if !self.cache_path().is_dir() {
                            return Err(invalid("Reconnect the old cache drive"));
                        }
                        crate::media::ThumbStore::new(self.clone(), 0).clear_checked()?;
                    }
                }
                Ok(next)
            };
            match prepare() {
                Err(e) => {
                    match r {
                        Role::Downloads => cfg.downloads = old,
                        Role::Cache => cfg.cache = old,
                    }
                    cfg.pending.insert(r, target);
                    cfg.pending_error
                        .insert(r, format!("Could not switch {r:?}. {e}"));
                    cfg.save(&self.directory)?;
                }
                Ok(next) => {
                    cfg.pending_error.remove(&r);
                    let this = Arc::get_mut(self).ok_or_else(|| invalid("Storage is in use"))?;
                    if r == Role::Downloads {
                        // Publish the target and recovery record in one atomic rename.
                        let intent = DownloadsSwitch {
                            previous: identity(&this.layout.downloads)?,
                            target: identity(&next)?,
                        };
                        cfg.downloads_switch = Some(intent.clone());
                        finish_switch(cat, &intent, || cfg.save(&this.directory))?;
                        cfg.downloads_switch = None;
                        cfg.save(&this.directory)?;
                        this.layout.downloads = next;
                    } else {
                        cfg.save(&this.directory)?;
                        this.layout.cache = next;
                    }
                }
            }
        }
        #[cfg(windows)]
        self.refresh_drive_watch()?;
        self.check_downloads_identity(cat)
    }
}
fn identity(dir: &ManagedDirectory) -> Result<Option<String>> {
    dir.target
        .as_ref()
        .map(|t| serde_json::to_string(&t.marker).map_err(persist))
        .transpose()
}

fn recorded_identity(conn: &rusqlite::Connection) -> Result<Option<String>> {
    conn.query_row(
        "SELECT effective_value_json FROM settings WHERE key='storage_downloads_identity'",
        [],
        |r| r.get(0),
    )
    .optional()
    .map_err(persist)
}

fn finish_switch(
    cat: &SqliteCatalog,
    intent: &DownloadsSwitch,
    publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut db = cat.lock()?;
    let tx = db
        .conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(persist)?;
    let recorded = recorded_identity(&tx)?;
    if recorded == intent.target {
        return publish();
    }
    if recorded != intent.previous {
        return Err(invalid(
            "Catalog does not match the interrupted Downloads switch",
        ));
    }
    blockers(&tx)?.ensure_empty()?;
    if let Some(id) = &intent.target {
        tx.execute(
            "INSERT OR REPLACE INTO settings(key,effective_value_json,updated_at_utc)
                    VALUES('storage_downloads_identity',?,unixepoch())",
            [id],
        )
        .map_err(persist)?;
    } else {
        tx.execute(
            "DELETE FROM settings WHERE key='storage_downloads_identity'",
            [],
        )
        .map_err(persist)?;
    }
    publish()?;
    tx.commit().map_err(persist)
}

#[test]
fn volume_guid_takes_precedence_over_serial() {
    let mut p = Probe {
        volume_guid: "A".into(),
        volume_serial: 7,
        file_system: String::new(),
        has_permissions: true,
    };
    assert!(!p.matches("B", 7));
    assert!(p.matches("A", 8));
    assert!(p.matches("", 7));
    p.volume_guid.clear();
    assert!(p.matches("B", 7));
    assert!(!p.matches("", 8));
}
