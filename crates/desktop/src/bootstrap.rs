use crate::app::AppResult;
use bindiggity_contracts::ContractError;
use bindiggity_engine::storage::{PrivateRootManager, Volume, drive_letter};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{OsStr, OsString, c_void},
    fmt, fs,
    io::{self, Write},
    mem::zeroed,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::{HWND, LocalFree},
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
    Storage::FileSystem::{
        GetVolumeNameForVolumeMountPointW, GetVolumePathNameW, MOVEFILE_REPLACE_EXISTING,
        MOVEFILE_WRITE_THROUGH, MoveFileExW,
    },
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
    UI::WindowsAndMessaging::{
        IDNO, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO, MB_YESNOCANCEL,
        MessageBoxW,
    },
};

pub const TITLE: &str = "BinDiggity";

/// Why there is no data folder, where the application can offer something better than the text.
#[derive(Debug, PartialEq, Eq)]
pub enum RootProblem {
    /// The user closed a dialog without a choice.
    Cancelled,
    /// The drive of the saved data folder is not mounted or not connected.
    DriveMissing(String),
}

impl fmt::Display for RootProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("no data folder was chosen"),
            Self::DriveMissing(drive) => write!(
                f,
                "the data folder is on {drive}, which is not there. Mount or connect it first"
            ),
        }
    }
}

impl std::error::Error for RootProblem {}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RootLocator {
    pub root_path: PathBuf,
    #[serde(with = "uuid_text")]
    pub root_uuid: Uuid,
    pub volume_guid: String,
    /// Written when the drive was formatted. It stays when Windows gives the drive a new GUID,
    /// which it may do for an encrypted volume that is mounted again.
    #[serde(default)]
    pub volume_serial: Option<u32>,
    /// The user agreed to a drive that cannot keep other accounts out.
    #[serde(default)]
    pub without_permissions: bool,
}
fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}
fn terminated(buf: &[u16]) -> &[u16] {
    &buf[..buf.iter().position(|c| *c == 0).unwrap_or(buf.len())]
}

impl RootLocator {
    pub fn from_directory(
        root_path: &Path,
        root_uuid: Uuid,
        without_permissions: bool,
    ) -> io::Result<Self> {
        let root_path = root_path.canonicalize()?;
        if !root_path.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "root must be a directory",
            ));
        }
        let path = wide(root_path.as_os_str());
        let mut mount = vec![0; 32768];
        let mut guid = [0; 64];
        unsafe {
            if GetVolumePathNameW(path.as_ptr(), mount.as_mut_ptr(), mount.len() as u32) == 0
                || GetVolumeNameForVolumeMountPointW(
                    mount.as_ptr(),
                    guid.as_mut_ptr(),
                    guid.len() as u32,
                ) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        let volume_serial = Volume::of(&root_path)?.serial;
        Ok(Self {
            root_path,
            root_uuid,
            volume_guid: String::from_utf16_lossy(terminated(&guid)),
            volume_serial: Some(volume_serial),
            without_permissions,
        })
    }

    /// Whether both name the same folder on the same drive.
    fn is_same_place(&self, saved: &Self) -> bool {
        self.root_path == saved.root_path
            && (self.volume_guid == saved.volume_guid
                || (saved.volume_serial.is_some() && self.volume_serial == saved.volume_serial))
    }

    fn open(&self) -> Result<PrivateRootManager, ContractError> {
        if self.without_permissions {
            PrivateRootManager::open_without_permissions(&self.root_path)
        } else {
            PrivateRootManager::open(&self.root_path)
        }
    }

    pub fn load(config_dir: &Path) -> io::Result<Self> {
        Ok(serde_json::from_slice(&fs::read(
            config_dir.join("root.json"),
        )?)?)
    }

    pub fn save(&self, config_dir: &Path) -> io::Result<()> {
        let tmp = config_dir.join(format!("root.{}.tmp", Uuid::new_v4()));
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)?;
        let result = (|| {
            file.write_all(&serde_json::to_vec(self)?)?;
            file.sync_all()?;
            drop(file);
            unsafe {
                if MoveFileExW(
                    wide(tmp.as_os_str()).as_ptr(),
                    wide(config_dir.join("root.json").as_os_str()).as_ptr(),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                ) == 0
                {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

/// Shows a question or a message, and returns the button that was chosen.
pub fn message(text: &str, style: u32) -> i32 {
    // SAFETY: both strings are terminated and outlive the call.
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(OsStr::new(text)).as_ptr(),
            wide(OsStr::new(TITLE)).as_ptr(),
            style | MB_SETFOREGROUND,
        )
    }
}

fn has_marker(path: &Path) -> io::Result<bool> {
    Ok(path.join(PrivateRootManager::MARKER).try_exists()?
        || path.join(PrivateRootManager::LEGACY_MARKER).try_exists()?)
}

/// Resolve a persisted selection before opening the catalog.
pub fn open_configured_root(pick_root: bool) -> AppResult<Option<PrivateRootManager>> {
    let app_data = PathBuf::from(
        std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is required for the root locator")?,
    );
    let config_dir = app_data.join("BinDiggity");
    if pick_root {
        return choose_root(&config_dir, &Win32RootFolderPicker, &mut message).map(Some);
    }
    let locator = RootLocator::load(&config_dir).or_else(|err| match err.kind() {
        io::ErrorKind::NotFound => RootLocator::load(&app_data.join("schmoozeNET")),
        _ => Err(err),
    });
    match locator {
        Ok(locator) => open_saved_root(&locator).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn open_saved_root(locator: &RootLocator) -> AppResult<PrivateRootManager> {
    match Volume::of(&locator.root_path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let drive = drive_letter(&locator.root_path).map_or_else(
                || locator.root_path.display().to_string(),
                |letter| format!("drive {letter}:"),
            );
            return Err(RootProblem::DriveMissing(drive).into());
        }
        volume => volume?,
    };
    if !locator.root_path.try_exists()? {
        return Err(
            "The data folder is not where it was. Another drive may have its letter now, \
             or the folder was moved."
                .into(),
        );
    }
    let actual = RootLocator::from_directory(
        &locator.root_path,
        locator.root_uuid,
        locator.without_permissions,
    )?;
    if !actual.is_same_place(locator) || !has_marker(&actual.root_path)? {
        return Err("saved data root moved or its marker is missing; use --pick-root".into());
    }
    let root = actual.open()?;
    if root.root_uuid().parse::<Uuid>()? != locator.root_uuid {
        return Err("saved data root UUID differs from its marker; use --pick-root".into());
    }
    Ok(root)
}

/// Picking an ordinary parent lets the engine create UsenetData with its private DACL at
/// creation. The drive is looked at first, so a refused choice leaves nothing behind.
fn choose_root(
    config_dir: &Path,
    picker: &dyn RootFolderPicker,
    ask: &mut dyn FnMut(&str, u32) -> i32,
) -> AppResult<PrivateRootManager> {
    loop {
        let selected = picker.pick_root()?.ok_or(RootProblem::Cancelled)?;
        let path = if has_marker(&selected)? {
            selected
        } else {
            selected.join("UsenetData")
        };
        if in_replaced_folder(&path, std::env::current_exe()?.parent()) {
            let text = "Each update of BinDiggity replaces that folder with everything in it.\n\n\
                        Choose another folder?";
            if ask(text, MB_YESNO | MB_ICONWARNING) == IDYES {
                continue;
            }
            return Err(RootProblem::Cancelled.into());
        }
        let volume = Volume::of(&path)?;
        if !volume.has_permissions() && !volume.is_usable_without_permissions() {
            let text = format!(
                "Drive {} uses {}.\n\nBinDiggity needs a folder on an NTFS or exFAT drive of this \
                 computer. Choose another folder?",
                volume.drive, volume.file_system
            );
            if ask(&text, MB_YESNO | MB_ICONWARNING) == IDYES {
                continue;
            }
            return Err(RootProblem::Cancelled.into());
        }
        if !volume.has_permissions() {
            let text = no_permissions_warning(&volume);
            match ask(&text, MB_YESNOCANCEL | MB_ICONWARNING | MB_DEFBUTTON2) {
                IDYES => {}
                IDNO => continue,
                _ => return Err(RootProblem::Cancelled.into()),
            }
        }
        let root = if volume.has_permissions() {
            PrivateRootManager::open(&path)
        } else {
            PrivateRootManager::open_without_permissions(&path)
        }?;
        let locator = RootLocator::from_directory(
            root.path(),
            root.root_uuid().parse()?,
            !volume.has_permissions(),
        )?;
        fs::create_dir_all(config_dir)?;
        locator.save(config_dir)?;
        return Ok(root);
    }
}

/// Whether the installer deletes `path` with an update: packaging/windows/installer.nsi.
fn in_replaced_folder(path: &Path, program: Option<&Path>) -> bool {
    let plain = |p: &Path| {
        let text = p.to_string_lossy().replace('/', "\\").to_lowercase();
        text.trim_start_matches(r"\\?\").to_owned() + "\\"
    };
    program.is_some_and(|program| {
        ["ui", "third-party"]
            .iter()
            .any(|name| plain(path).starts_with(&plain(&program.join(name))))
    })
}

fn no_permissions_warning(volume: &Volume) -> String {
    let (drive, file_system) = (&volume.drive, &volume.file_system);
    format!(
        "Drive {drive} uses {file_system}, which protects BinDiggity's data less well than \
         NTFS.\n\n\
         \u{2022} While the drive is connected, every account and program on this computer can \
         read and change the data folder. Your provider password stays encrypted for your \
         Windows account.\n\n\
         \u{2022} If the drive is dismounted or unplugged while BinDiggity runs, files on it \
         can be damaged. Choose Quit in the menu of BinDiggity's icon next to the clock \
         first.\n\n\
         Use drive {drive} anyway? Choose No to pick another folder."
    )
}

#[derive(Debug, PartialEq, Eq)]
pub struct CredentialsLockedReentryRequired;

fn dpapi(bytes: &[u8], root: Uuid, protect: bool) -> io::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes
            .len()
            .try_into()
            .map_err(|_| io::Error::other("blob too large"))?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: 16,
        pbData: root.as_bytes().as_ptr().cast_mut(),
    };
    let mut output: CRYPT_INTEGER_BLOB = unsafe { zeroed() };
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &input,
                null(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut result = Vec::new();
        if output.cbData > 0 {
            result.extend_from_slice(std::slice::from_raw_parts(
                output.pbData,
                output.cbData as usize,
            ));
            if !protect {
                for i in 0..output.cbData as usize {
                    std::ptr::write_volatile(output.pbData.add(i), 0);
                }
            }
        }
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}
pub fn protect_credentials(credentials: &[u8], root: Uuid) -> io::Result<Vec<u8>> {
    dpapi(credentials, root, true)
}
pub fn unlock_credentials(
    blob: &[u8],
    root: Uuid,
) -> Result<Vec<u8>, CredentialsLockedReentryRequired> {
    dpapi(blob, root, false).map_err(|_| CredentialsLockedReentryRequired)
}

pub trait RootFolderPicker {
    fn pick_root(&self) -> io::Result<Option<PathBuf>>;
}

pub struct Win32RootFolderPicker;

// The shell owns the dialog. The selected opaque item ID list is released with CoTaskMemFree.
#[repr(C)]
struct BrowseInfo {
    owner: HWND,
    root: *const c_void,
    display: *mut u16,
    title: *const u16,
    flags: u32,
    callback: Option<unsafe extern "system" fn(HWND, u32, isize, isize) -> i32>,
    param: isize,
    image: i32,
}
#[link(name = "shell32")]
unsafe extern "system" {
    fn SHBrowseForFolderW(info: *const BrowseInfo) -> *mut c_void;
    fn SHGetPathFromIDListEx(id: *const c_void, path: *mut u16, count: u32, flags: u32) -> i32;
}
impl RootFolderPicker for Win32RootFolderPicker {
    fn pick_root(&self) -> io::Result<Option<PathBuf>> {
        browse(
            "Choose where BinDiggity keeps its catalog. It creates UsenetData there or opens an existing data folder.",
        )
    }
}
impl bindiggity_server::storage_locations::StorageLocationService for Win32RootFolderPicker {
    fn pick(&self, role: Role) -> io::Result<Option<PathBuf>> {
        browse(match role {
            Role::Downloads => "Choose a parent for BinDiggity Downloads",
            Role::Cache => "Choose a parent for BinDiggity Cache and thumbnails",
        })
    }
}
fn browse(title: &str) -> io::Result<Option<PathBuf>> {
    let title = wide(OsStr::new(title));
    let mut display = [0u16; 260];
    let mut path = vec![0u16; 32768];
    let info = BrowseInfo {
        owner: null_mut(),
        root: null(),
        display: display.as_mut_ptr(),
        title: title.as_ptr(),
        flags: 0x41,
        callback: None,
        param: 0,
        image: 0,
    };
    unsafe {
        let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        if hr < 0 {
            return Err(io::Error::from_raw_os_error(hr));
        }
        let id = SHBrowseForFolderW(&info);
        let result = if id.is_null() {
            Ok(None)
        } else {
            let ok = SHGetPathFromIDListEx(id, path.as_mut_ptr(), path.len() as u32, 0);
            CoTaskMemFree(id);
            if ok != 0 {
                Ok(Some(PathBuf::from(OsString::from_wide(terminated(&path)))))
            } else {
                Err(io::Error::other("selection has no filesystem path"))
            }
        };
        CoUninitialize();
        result
    }
}

use bindiggity_engine::{catalog::SqliteCatalog, storage::locations::Role};
#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
struct InstallerStorage {
    version: u8,
    downloads: Option<PathBuf>,
    cache: Option<PathBuf>,
}
fn installer_dir() -> AppResult<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Missing LOCALAPPDATA")?)
            .join("BinDiggity"),
    )
}
pub fn save_storage(args: Vec<OsString>) -> AppResult<()> {
    let [downloads, cache] = args.as_slice() else {
        return Err("Expected two storage parents".into());
    };
    let dir = installer_dir()?;
    if dir.join("root.json").try_exists()?
        || dir
            .with_file_name("schmoozeNET")
            .join("root.json")
            .try_exists()?
    {
        return Ok(());
    }
    let parse = |s: &OsString| -> AppResult<Option<PathBuf>> {
        if s.is_empty() {
            return Ok(None);
        }
        let p = PathBuf::from(s);
        if !p.is_absolute() || !p.is_dir() || p.to_str().is_none() {
            return Err("Choose an existing local folder".into());
        }
        let v = Volume::of(&p)?;
        if !v.has_permissions() && !v.is_usable_without_permissions() {
            return Err("Unsupported drive".into());
        }
        Ok(Some(p))
    };
    let request = InstallerStorage {
        version: 1,
        downloads: parse(downloads)?,
        cache: parse(cache)?,
    };
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!("storage-{}.tmp", Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)?;
    file.write_all(&serde_json::to_vec(&request)?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(tmp, dir.join("pending-storage.json"))?;
    Ok(())
}
pub(crate) fn consume_storage(root: &PrivateRootManager, cat: &SqliteCatalog) -> AppResult<()> {
    if let Some(warning) = consume_file(root, cat, &installer_dir()?.join("pending-storage.json"))?
    {
        message(&warning, MB_ICONWARNING);
    }
    Ok(())
}
fn consume_file(
    root: &PrivateRootManager,
    cat: &SqliteCatalog,
    path: &Path,
) -> AppResult<Option<String>> {
    let mut warning = None;
    if !path.try_exists()? {
        return Ok(None);
    }
    if !root
        .path()
        .join("config/storage-locations.json")
        .try_exists()?
    {
        let request: InstallerStorage = serde_json::from_slice(&fs::read(path)?)?;
        if request.version != 1 {
            return Err("Unsupported pending-storage.json".into());
        }
        let mut choices = Vec::new();
        for (role, parent) in [
            (Role::Downloads, request.downloads),
            (Role::Cache, request.cache),
        ] {
            let Some(parent) = parent else { continue };
            let p = match root.preview_location(role, &parent) {
                Ok(p) => p,
                Err(e) => {
                    message(
                        &format!("Cannot use {role:?} folder. {e} Choose another in Settings."),
                        MB_ICONWARNING,
                    );
                    continue;
                }
            };
            let ask = |warning: &str| {
                message(
                    &format!("Use {} for {role:?}?\n\n{warning}", p.path.display()),
                    MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                ) == IDYES
            };
            if p.different_volume
                && !ask(
                    "A different drive may expose private downloads and viewable thumbnail images outside VeraCrypt. BinDiggity cannot verify drive encryption.",
                )
            {
                continue;
            }
            if !p.has_permissions
                && !ask(
                    "exFAT has no file permissions. Other users and programs can read or change these files.",
                )
            {
                continue;
            }
            choices.push(p);
        }
        match root.install_locations(cat, &choices) {
            Ok(()) => {}
            Err(e @ (ContractError::InvalidQuery(_) | ContractError::PrivateRootInvalid(_))) => {
                warning = Some(format!(
                    "Installer storage choices were rejected. Current folders are unchanged. {e} Review storage in Settings."
                ));
            }
            Err(e) => return Err(e.into()),
        }
    }
    fs::remove_file(path)?;
    Ok(warning)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentials_require_same_user_intact_blob_and_root() {
        let root = Uuid::new_v4();
        let mut blob = protect_credentials(b"test credential", root).unwrap();
        assert_eq!(unlock_credentials(&blob, root).unwrap(), b"test credential");
        assert_eq!(
            unlock_credentials(&blob, Uuid::new_v4()),
            Err(CredentialsLockedReentryRequired)
        );
        let i = blob.len() / 2;
        blob[i] ^= 0x55;
        assert_eq!(
            unlock_credentials(&blob, root),
            Err(CredentialsLockedReentryRequired)
        );
    }

    struct Picks(std::cell::RefCell<Vec<PathBuf>>);
    impl RootFolderPicker for Picks {
        fn pick_root(&self) -> io::Result<Option<PathBuf>> {
            Ok(self.0.borrow_mut().pop())
        }
    }

    #[test]
    fn installer_choices_round_trip_and_are_consumed_once() {
        let base = temporary(&std::env::temp_dir());
        let file = base.join("pending-storage.json");
        let mut choice = InstallerStorage {
            version: 1,
            downloads: Some(PathBuf::from(r#"C:\Données privées\"quoted""#)),
            cache: None,
        };
        assert_eq!(
            serde_json::from_slice::<InstallerStorage>(&serde_json::to_vec(&choice).unwrap())
                .unwrap(),
            choice
        );
        let parent = base.join("Données privées");
        fs::create_dir(&parent).unwrap();
        choice.downloads = Some(parent.clone());
        choice.cache = Some(parent);
        let bytes = serde_json::to_vec(&choice).unwrap();
        fs::write(&file, &bytes).unwrap();
        let mut root = std::sync::Arc::new(PrivateRootManager::open(&base.join("data")).unwrap());
        let cat = SqliteCatalog::open(&root.path().join("catalog")).unwrap();
        consume_file(&root, &cat, &file).unwrap();
        assert!(!file.exists());
        root.apply_locations(&cat).unwrap();
        assert!(root.downloads_is_separate() && root.cache_is_separate());
        fs::write(&file, &bytes).unwrap();
        consume_file(&root, &cat, &file).unwrap();
        assert_eq!(
            root.location_status(&cat, true).unwrap()["restart_required"],
            false
        );
        drop((cat, root));
        let _ = fs::remove_dir_all(base);
    }
    #[test]
    fn rejected_installer_downloads_are_consumed_once() {
        let base = temporary(&std::env::temp_dir());
        let file = base.join("pending-storage.json");
        let choice = InstallerStorage {
            version: 1,
            downloads: Some(base.clone()),
            cache: None,
        };
        fs::write(&file, serde_json::to_vec(&choice).unwrap()).unwrap();
        let data = base.join("data");
        let catalog = data.join("catalog");
        let mut root = std::sync::Arc::new(PrivateRootManager::open(&data).unwrap());
        let cat = SqliteCatalog::open(&catalog).unwrap();
        rusqlite::Connection::open(catalog.join("catalog.db")).unwrap().execute_batch(
            "INSERT INTO files(file_id,content_type,completeness,availability,created_revision)
             VALUES(1,'photos','structurally_complete','available',1);
             INSERT INTO local_copies(file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc)
             VALUES(1,'downloads/saved.jpg','abc',3,'finalized',0);"
        ).unwrap();
        let warning = consume_file(&root, &cat, &file).unwrap().unwrap();
        assert!(warning.contains("1 saved downloads") && warning.contains("Settings"));
        assert!(!file.exists());
        root.apply_locations(&cat).unwrap();
        assert!(!root.downloads_is_separate() && !root.cache_is_separate());
        drop((root, cat));
        let mut root = std::sync::Arc::new(PrivateRootManager::open(&data).unwrap());
        let cat = SqliteCatalog::open(&catalog).unwrap();
        assert!(consume_file(&root, &cat, &file).unwrap().is_none());
        root.apply_locations(&cat).unwrap();
        assert_eq!(root.downloads_path(), data.join("downloads"));
        drop((root, cat));
        let _ = fs::remove_dir_all(base);
    }
    fn temporary(base: &Path) -> PathBuf {
        let folder = base.join(format!("bindiggity-bootstrap-{}", Uuid::new_v4()));
        fs::create_dir(&folder).unwrap();
        folder
    }

    fn problem(result: AppResult<PrivateRootManager>) -> RootProblem {
        *result.err().unwrap().downcast::<RootProblem>().unwrap()
    }

    #[test]
    fn a_picked_ntfs_folder_opens_again_without_a_question() {
        let base = temporary(&std::env::temp_dir());
        let picks = Picks(vec![base.clone()].into());
        let root = choose_root(&base, &picks, &mut |text, _| panic!("asked: {text}")).unwrap();
        let uuid = root.root_uuid().to_owned();
        drop(root);
        let mut saved = RootLocator::load(&base).unwrap();
        assert!(!saved.without_permissions);
        let root = open_saved_root(&saved).unwrap();
        assert_eq!(root.root_uuid(), uuid);
        drop(root);

        // Windows may give a drive another GUID, but not another drive the same serial number.
        saved.volume_guid = "another".into();
        drop(open_saved_root(&saved).unwrap());
        saved.volume_serial = saved.volume_serial.map(|serial| serial ^ 1);
        assert!(open_saved_root(&saved).is_err());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_missing_drive_is_named() {
        let letter = ('A'..='Z')
            .rev()
            .find(|letter| {
                Volume::of(Path::new(&format!("{letter}:\\")))
                    .is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
            })
            .expect("a free drive letter");
        let saved = RootLocator {
            root_path: format!(r"\\?\{letter}:\UsenetData").into(),
            root_uuid: Uuid::new_v4(),
            volume_guid: String::new(),
            volume_serial: None,
            without_permissions: false,
        };
        assert_eq!(
            problem(open_saved_root(&saved)),
            RootProblem::DriveMissing(format!("drive {letter}:"))
        );
    }

    /// CI names an exFAT drive in `BINDIGGITY_TEST_EXFAT`.
    #[test]
    fn folders_that_an_update_replaces_are_refused() {
        let program = Path::new(r"C:\Programs\BinDiggity");
        for (path, refused) in [
            (r"c:\programs\bindiggity\UI\UsenetData", true),
            (r"\\?\C:\Programs\BinDiggity\third-party", true),
            (r"C:\Programs\BinDiggity\UsenetData", false),
            (r"C:\Programs\BinDiggity\ui-data", false),
            (r"X:\ui\UsenetData", false),
        ] {
            assert_eq!(
                in_replaced_folder(Path::new(path), Some(program)),
                refused,
                "{path}"
            );
        }
    }

    #[test]
    fn an_exfat_drive_is_used_only_after_a_yes() {
        let Some(drive) = std::env::var_os("BINDIGGITY_TEST_EXFAT").map(PathBuf::from) else {
            eprintln!("skipped: BINDIGGITY_TEST_EXFAT is not set");
            return;
        };
        let config = temporary(&std::env::temp_dir());
        let ntfs = temporary(&std::env::temp_dir());
        let exfat = temporary(&drive);
        let answer = |picks: Vec<&PathBuf>, button: i32| {
            // The last one is picked first.
            let picks = Picks(picks.into_iter().rev().cloned().collect::<Vec<_>>().into());
            let mut asked = Vec::new();
            let result = choose_root(&config, &picks, &mut |text, _| {
                asked.push(text.to_owned());
                button
            });
            assert_eq!(asked.len(), 1);
            assert!(asked[0].contains("exFAT"), "{}", asked[0]);
            result
        };

        assert_eq!(problem(answer(vec![&exfat], 2)), RootProblem::Cancelled);
        assert_eq!(fs::read_dir(&exfat).unwrap().count(), 0);
        assert!(!config.join("root.json").exists());

        let root = answer(vec![&exfat, &ntfs], IDNO).unwrap();
        assert!(root.path().starts_with(&ntfs));
        assert_eq!(fs::read_dir(&exfat).unwrap().count(), 0);
        drop(root);

        let root = answer(vec![&exfat], IDYES).unwrap();
        assert_eq!(root.path(), exfat.join("UsenetData"));
        drop(root);
        let mut saved = RootLocator::load(&config).unwrap();
        assert!(saved.without_permissions);
        drop(open_saved_root(&saved).unwrap());
        // Without the answer the folder stays closed.
        saved.without_permissions = false;
        assert!(open_saved_root(&saved).is_err());

        for folder in [config, ntfs, exfat] {
            fs::remove_dir_all(folder).unwrap();
        }
    }
}

mod uuid_text {
    use super::Uuid;
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(id: &Uuid, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(id)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Uuid, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}
