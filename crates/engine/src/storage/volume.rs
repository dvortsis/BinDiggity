//! What the drive under a data folder can do.

/// What a data folder relies on. exFAT has neither, NTFS has both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Features {
    /// Files have an owner and permissions, so the data folder can be private.
    pub permissions: bool,
    /// A file can have two names, so publishing can wait for the catalog between them.
    pub hard_links: bool,
}

impl Features {
    pub const ALL: Self = Self {
        permissions: true,
        hard_links: true,
    };
}

#[cfg(windows)]
pub use windows::{DriveWatch, Volume, drive_letter};

#[cfg(windows)]
mod windows {
    use super::Features;
    use std::{
        fs::{File, OpenOptions},
        io,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
        path::{Component, Path, Prefix},
        ptr::null_mut,
        sync::{Arc, RwLock},
    };
    use windows_sys::Win32::Foundation::ERROR_NOT_READY;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, GetDriveTypeW, GetVolumeInformationByHandleW,
    };

    const PERSISTENT_ACLS: u32 = 0x8;
    const SUPPORTS_HARD_LINKS: u32 = 0x0040_0000;
    const DRIVE_REMOTE: u32 = 4;

    /// Watches the data folder and all active managed folders across startup switches.
    ///
    /// Windows never repairs an open file whose drive went away, not even when the same drive
    /// comes back, so only a new start helps.
    #[derive(Clone, Default)]
    pub struct DriveWatch {
        pub(in crate::storage) folders: Arc<RwLock<Vec<Arc<crate::storage::Directory>>>>,
    }

    impl DriveWatch {
        pub fn is_gone(&self) -> bool {
            self.folders.read().map_or(true, |folders| {
                folders.iter().any(|folder| {
                    folder.checked_path().is_err()
                        || std::fs::symlink_metadata(&folder.path).is_err()
                })
            })
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Volume {
        /// The drive letter with its colon, or the whole path if it has none.
        pub drive: String,
        /// As Windows names it, such as `NTFS` or `exFAT`.
        pub file_system: String,
        /// Chosen when the drive was formatted.
        pub serial: u32,
        pub(crate) network: bool,
        pub(crate) features: Features,
    }

    impl Volume {
        /// Looks at `path`, or at the nearest folder above it that exists, and creates nothing.
        /// The error is `NotFound` if there is no such drive.
        pub fn of(path: &Path) -> io::Result<Self> {
            let path = std::path::absolute(path)?;
            for folder in path.ancestors() {
                match OpenOptions::new()
                    .access_mode(FILE_READ_ATTRIBUTES)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                    .open(folder)
                {
                    Ok(file) => return Self::read(&path, &file),
                    Err(err)
                        if err.kind() == io::ErrorKind::NotFound
                            || err.raw_os_error() == Some(ERROR_NOT_READY as i32) => {}
                    Err(err) => return Err(err),
                }
            }
            Err(io::ErrorKind::NotFound.into())
        }

        fn read(path: &Path, file: &File) -> io::Result<Self> {
            let mut name = [0u16; 64];
            let (mut serial, mut flags) = (0, 0);
            // SAFETY: the handle is open, and every pointer is null or valid for its length.
            let ok = unsafe {
                GetVolumeInformationByHandleW(
                    file.as_raw_handle(),
                    null_mut(),
                    0,
                    &mut serial,
                    null_mut(),
                    &mut flags,
                    name.as_mut_ptr(),
                    name.len() as u32,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
            let letter = drive_letter(path);
            Ok(Self {
                drive: letter.map_or_else(|| path.display().to_string(), |l| format!("{l}:")),
                file_system: String::from_utf16_lossy(&name[..end]),
                serial,
                network: letter.is_none_or(|letter| {
                    let root = [letter as u16, b':'.into(), b'\\'.into(), 0];
                    // SAFETY: the path is terminated.
                    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
                }),
                features: Features {
                    permissions: flags & PERSISTENT_ACLS != 0,
                    hard_links: flags & SUPPORTS_HARD_LINKS != 0,
                },
            })
        }

        /// Whether files here can be kept from other accounts on this computer.
        pub fn has_permissions(&self) -> bool {
            self.features.permissions
        }

        /// exFAT on a drive of this computer is the only file system without permissions that a
        /// data folder may use. FAT32 cannot hold a file of 4 GB, which a catalog soon is, and
        /// the catalog could be damaged on a network share.
        pub fn is_usable_without_permissions(&self) -> bool {
            !self.network && self.file_system.eq_ignore_ascii_case("exFAT")
        }
    }

    pub fn drive_letter(path: &Path) -> Option<char> {
        match path.components().next()? {
            Component::Prefix(prefix) => match prefix.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                    Some(letter.to_ascii_uppercase().into())
                }
                _ => None,
            },
            _ => None,
        }
    }
}
