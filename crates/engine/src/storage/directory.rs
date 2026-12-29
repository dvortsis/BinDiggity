use super::{persist, validate_leaf, volume::Features};
use bindiggity_contracts::ContractError;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
#[cfg(windows)]
use std::{path::PathBuf, sync::Arc};

/// Unix uses fd-relative operations. Windows keeps each path component open
/// without delete sharing while using its pathname to open a child.
pub(crate) struct Directory {
    pub file: File,
    /// What the data folder may rely on here. Taken over from the parent folder.
    pub features: Features,
    #[cfg(windows)]
    pub path: PathBuf,
    #[cfg(windows)]
    _parent: Option<Arc<Directory>>,
    #[cfg(windows)]
    pub(super) separate: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum OpenMode {
    Read,
    Media,
    Remove,
    New,
    /// Read and write an existing file.
    Update,
    Lock,
}

impl Directory {
    pub fn open(path: &Path) -> Result<Self, ContractError> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let file = OpenOptions::new()
                .read(true)
                .share_mode(3)
                .custom_flags(0x02000000 | 0x00200000)
                .open(path)
                .map_err(unsafe_path)?;
            check_type(&file, true)?;
            Ok(Self {
                file,
                features: Features::ALL,
                path: path.to_owned(),
                _parent: None,
                separate: false,
            })
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
                .open(path)
                .map_err(unsafe_path)?;
            Ok(Self {
                file,
                features: Features::ALL,
            })
        }
    }

    #[cfg(windows)]
    pub(super) fn checked_path(&self) -> Result<PathBuf, ContractError> {
        self.file.metadata().map_err(unsafe_path)?;
        if !self.separate {
            return Ok(self.path.clone());
        }
        // Resolve both handles with volume GUIDs. Use the pinned GUID path for
        // the operation itself so a subsequent drive-letter swap cannot redirect it.
        let pinned = guid_path(&self.file)?;
        let current = Self::open(&self.path)?;
        if guid_path(&current.file)? != pinned {
            return Err(unsafe_path("Managed directory changed drives"));
        }
        Ok(pinned)
    }

    pub fn child(
        self: &std::sync::Arc<Self>,
        name: &str,
        create: bool,
    ) -> Result<std::sync::Arc<Self>, ContractError> {
        validate_leaf(name)?;
        #[cfg(windows)]
        {
            let path = self.checked_path()?.join(name);
            if create {
                allow_existing(super::windows_acl::create(&path))?;
            }
            let mut child = Self::open(&path)?;
            child.path = self.path.join(name);
            child.separate = self.separate;
            child.features = self.features;
            child._parent = Some(self.clone());
            Ok(Arc::new(child))
        }
        #[cfg(unix)]
        {
            use std::os::fd::{AsRawFd, FromRawFd};
            let name = std::ffi::CString::new(name).map_err(unsafe_path)?;
            if create {
                let rc = unsafe { libc::mkdirat(self.file.as_raw_fd(), name.as_ptr(), 0o700) };
                if rc != 0 {
                    allow_existing(Err(io::Error::last_os_error()))?;
                } else {
                    self.sync()?;
                }
            }
            let fd = unsafe {
                libc::openat(
                    self.file.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(unsafe_path(io::Error::last_os_error()));
            }
            Ok(std::sync::Arc::new(Self {
                file: unsafe { File::from_raw_fd(fd) },
                features: self.features,
            }))
        }
    }

    pub fn leaf(&self, name: &str, mode: OpenMode) -> Result<Option<File>, ContractError> {
        validate_leaf(name)?;
        #[cfg(windows)]
        let result = {
            use std::os::windows::fs::OpenOptionsExt;
            let mut opts = OpenOptions::new();
            opts.read(true)
                .share_mode(3)
                .custom_flags(0x00200000 | 0x02000000);
            match mode {
                OpenMode::Read => {}
                OpenMode::Media => {
                    opts.share_mode(1);
                }
                OpenMode::Remove => {
                    // Hold the name against replacement until disposition on this handle.
                    use windows_sys::Win32::Storage::FileSystem::{
                        DELETE, FILE_GENERIC_READ, FILE_SHARE_READ,
                    };
                    opts.access_mode(DELETE | FILE_GENERIC_READ)
                        .share_mode(FILE_SHARE_READ);
                }
                OpenMode::New => {
                    opts.write(true).create_new(true);
                }
                OpenMode::Update => {
                    opts.write(true);
                }
                OpenMode::Lock => {
                    opts.write(true).create(true);
                }
            }
            opts.open(self.checked_path()?.join(name))
        };
        #[cfg(unix)]
        let result = {
            use std::os::fd::{AsRawFd, FromRawFd};
            let name = std::ffi::CString::new(name).map_err(unsafe_path)?;
            let flags = match mode {
                OpenMode::Read | OpenMode::Media | OpenMode::Remove => libc::O_RDONLY,
                OpenMode::New => libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
                OpenMode::Update => libc::O_RDWR,
                OpenMode::Lock => libc::O_RDWR | libc::O_CREAT,
            };
            let fd = unsafe {
                libc::openat(
                    self.file.as_raw_fd(),
                    name.as_ptr(),
                    flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if fd < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(unsafe { File::from_raw_fd(fd) })
            }
        };
        match result {
            Ok(file) => {
                check_type(&file, false)?;
                Ok(Some(file))
            }
            Err(err)
                if matches!(
                    mode,
                    OpenMode::Read | OpenMode::Media | OpenMode::Remove | OpenMode::Update
                ) && err.kind() == io::ErrorKind::NotFound =>
            {
                Ok(None)
            }
            #[cfg(unix)]
            Err(err) if err.raw_os_error() == Some(libc::ELOOP) => Err(unsafe_path(err)),
            Err(err) => Err(persist(err)),
        }
    }

    pub fn remove_opened(&self, name: &str, file: File) -> Result<(), ContractError> {
        validate_leaf(name)?;
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
            };
            let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
            if unsafe {
                SetFileInformationByHandle(
                    file.as_raw_handle(),
                    FileDispositionInfo,
                    (&disposition as *const FILE_DISPOSITION_INFO).cast(),
                    std::mem::size_of_val(&disposition) as u32,
                )
            } == 0
            {
                return Err(persist(io::Error::last_os_error()));
            }
            drop(file);
            self.sync()
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let opened = file.metadata().map_err(persist)?;
            use std::os::fd::AsRawFd;
            let dirfd = self.file.as_raw_fd();
            let name = std::ffi::CString::new(name).map_err(unsafe_path)?;
            let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
            // POSIX has no funlink(fd). Inside our private 0700 root, openat(O_NOFOLLOW),
            // size/BLAKE3 verification and this no-follow (dev, ino) check immediately
            // before unlinkat provide the strongest portable identity check.
            if unsafe {
                libc::fstatat(
                    dirfd,
                    name.as_ptr(),
                    stat.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            } != 0
            {
                return Err(unsafe_path(io::Error::last_os_error()));
            }
            let stat = unsafe { stat.assume_init() };
            if stat.st_dev != opened.dev() || stat.st_ino != opened.ino() {
                return Err(unsafe_path("download replaced before removal"));
            }
            if unsafe { libc::unlinkat(dirfd, name.as_ptr(), 0) } != 0 {
                return Err(persist(io::Error::last_os_error()));
            }
            self.sync()
        }
    }

    pub fn replace(&self, temporary: &str, destination: &str) -> Result<(), ContractError> {
        validate_leaf(temporary)?;
        validate_leaf(destination)?;
        #[cfg(windows)]
        {
            let path = self.checked_path()?;
            std::fs::rename(path.join(temporary), path.join(destination)).map_err(persist)?;
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let from = std::ffi::CString::new(temporary).map_err(unsafe_path)?;
            let to = std::ffi::CString::new(destination).map_err(unsafe_path)?;
            let fd = self.file.as_raw_fd();
            if unsafe { libc::renameat(fd, from.as_ptr(), fd, to.as_ptr()) } != 0 {
                return Err(persist(io::Error::last_os_error()));
            }
        }
        self.sync()
    }

    pub fn remove(&self, name: &str) -> Result<(), ContractError> {
        self.unlink(name)?.map_err(persist)?;
        self.sync()
    }

    /// Removes a file without waiting for the disk, so that many can go before one
    /// [`Self::sync`]. The outer error is a name that is never allowed.
    pub fn unlink(&self, name: &str) -> Result<io::Result<()>, ContractError> {
        validate_leaf(name)?;
        #[cfg(windows)]
        {
            Ok(std::fs::remove_file(self.checked_path()?.join(name)))
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let name = std::ffi::CString::new(name).map_err(unsafe_path)?;
            let rc = unsafe { libc::unlinkat(self.file.as_raw_fd(), name.as_ptr(), 0) };
            Ok(if rc == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            })
        }
    }

    pub fn sync(&self) -> Result<(), ContractError> {
        #[cfg(unix)]
        self.file.sync_all().map_err(persist)?;
        Ok(())
    }
}

pub(super) fn allow_existing(result: io::Result<()>) -> Result<(), ContractError> {
    match result {
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        other => other.map_err(|e| ContractError::PrivateRootInvalid(e.to_string())),
    }
}

fn unsafe_path(err: impl std::fmt::Display) -> ContractError {
    ContractError::UnsafePathRedirection(err.to_string())
}

fn check_type(file: &File, directory: bool) -> Result<(), ContractError> {
    let meta = file.metadata().map_err(persist)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(unsafe_path("reparse point"));
        }
    }
    if (directory && meta.is_dir()) || (!directory && meta.is_file()) {
        Ok(())
    } else {
        Err(unsafe_path("unexpected file type"))
    }
}

#[cfg(windows)]
fn guid_path(file: &File) -> Result<PathBuf, ContractError> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, VOLUME_NAME_GUID};
    let mut buffer = vec![0u16; 32768];
    // SAFETY: file stays open and buffer holds the supplied number of UTF-16 units.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            VOLUME_NAME_GUID,
        )
    } as usize;
    if len == 0 || len >= buffer.len() {
        return Err(unsafe_path(io::Error::last_os_error()));
    }
    Ok(std::ffi::OsString::from_wide(&buffer[..len]).into())
}

#[cfg(windows)]
#[test]
fn separate_directory_rejects_replaced_path() {
    let base = crate::catalog::test_support::unique_temp_dir("replaced_path");
    let other = base.join("replacement");
    std::fs::create_dir_all(&other).unwrap();
    let mut dir = Directory::open(&base).unwrap();
    dir.separate = true;
    dir.path = other.clone();
    let dir = Arc::new(dir);
    assert!(dir.child("folder", true).is_err());
    assert!(dir.leaf("file", OpenMode::New).is_err());
    assert_eq!(std::fs::read_dir(other).unwrap().count(), 0);
    drop(dir);
    let _ = std::fs::remove_dir_all(base);
}
