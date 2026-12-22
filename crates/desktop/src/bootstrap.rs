use bindiggity_engine::storage::PrivateRootManager;
use serde::{Deserialize, Serialize};
use std::{
    ffi::{OsStr, OsString, c_void},
    fs,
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
};

/// The error when the user closes the folder dialog without a choice.
pub const CANCELLED: &str = "data folder selection cancelled";

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RootLocator {
    pub root_path: PathBuf,
    #[serde(with = "uuid_text")]
    pub root_uuid: Uuid,
    pub volume_guid: String,
}
fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}
fn terminated(buf: &[u16]) -> &[u16] {
    &buf[..buf.iter().position(|c| *c == 0).unwrap_or(buf.len())]
}

impl RootLocator {
    pub fn from_directory(root_path: &Path, root_uuid: Uuid) -> io::Result<Self> {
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
        Ok(Self {
            root_path,
            root_uuid,
            volume_guid: String::from_utf16_lossy(terminated(&guid)),
        })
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

/// Resolve a persisted selection before opening the catalog. Picking an ordinary
/// parent lets the engine create UsenetData with its private DACL at creation.
pub fn open_configured_root(
    pick_root: bool,
) -> Result<Option<PrivateRootManager>, Box<dyn std::error::Error>> {
    let app_data = PathBuf::from(
        std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is required for the root locator")?,
    );
    let config_dir = app_data.join("BinDiggity");
    let has_marker = |path: &Path| -> io::Result<bool> {
        Ok(path.join(PrivateRootManager::MARKER).try_exists()?
            || path.join(PrivateRootManager::LEGACY_MARKER).try_exists()?)
    };
    if pick_root {
        let selected = Win32RootFolderPicker.pick_root()?.ok_or(CANCELLED)?;
        let path = if has_marker(&selected)? {
            selected
        } else {
            selected.join("UsenetData")
        };
        let root = PrivateRootManager::open(&path)?;
        let locator = RootLocator::from_directory(root.path(), root.root_uuid().parse()?)?;
        fs::create_dir_all(&config_dir)?;
        locator.save(&config_dir)?;
        return Ok(Some(root));
    }
    let locator = RootLocator::load(&config_dir).or_else(|err| match err.kind() {
        io::ErrorKind::NotFound => RootLocator::load(&app_data.join("schmoozeNET")),
        _ => Err(err),
    });
    let locator = match locator {
        Ok(locator) => locator,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let actual = RootLocator::from_directory(&locator.root_path, locator.root_uuid)?;
    if actual != locator || !has_marker(&actual.root_path)? {
        return Err("saved data root moved or its marker is missing; use --pick-root".into());
    }
    let root = PrivateRootManager::open(&actual.root_path)?;
    if root.root_uuid().parse::<Uuid>()? != locator.root_uuid {
        return Err("saved data root UUID differs from its marker; use --pick-root".into());
    }
    Ok(Some(root))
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
        let title = wide(OsStr::new(
            "Choose where BinDiggity keeps its catalog and downloads. It creates the folder UsenetData there, or opens a data folder that you have.",
        ));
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
