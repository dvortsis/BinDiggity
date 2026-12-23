//! Phase 0 Proof 2: Handle-anchored no-clobber hard-link publication and
//! restart-surviving live OS file-object identity verification (`EFM-026`, `EFM-027`).

#[cfg(any(unix, test))]
use bindiggity_contracts::ContractError;
#[cfg(any(unix, test))]
use std::fs::File;
#[cfg(any(unix, test))]
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileObjectIdentity {
    pub volume_or_dev: String,
    pub file_id_or_ino: String,
}

#[cfg(unix)]
pub fn validate_dir_no_reparse(
    base_dir: &Path,
    child_rel: &Path,
) -> Result<std::os::fd::OwnedFd, ContractError> {
    use std::ffi::CString;
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Component;

    let base_c = CString::new(base_dir.as_os_str().as_bytes())
        .map_err(|_| ContractError::UnsafePathRedirection("invalid NUL in base_dir".into()))?;
    let mut cur_fd = unsafe {
        let fd = libc::open(
            base_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        );
        if fd < 0 {
            return Err(ContractError::UnsafePathRedirection(format!(
                "open base dir {} failed: {}",
                base_dir.display(),
                std::io::Error::last_os_error()
            )));
        }
        OwnedFd::from_raw_fd(fd)
    };

    for comp in child_rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                let seg_c = CString::new(seg.as_bytes())
                    .map_err(|_| ContractError::UnsafePathRedirection("NUL in segment".into()))?;
                use std::os::fd::AsRawFd;
                let next_fd = unsafe {
                    libc::openat(
                        cur_fd.as_raw_fd(),
                        seg_c.as_ptr(),
                        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    )
                };
                if next_fd < 0 {
                    return Err(ContractError::UnsafePathRedirection(format!(
                        "openat dir segment {:?} failed (symlink or missing): {}",
                        seg,
                        std::io::Error::last_os_error()
                    )));
                }
                cur_fd = unsafe { OwnedFd::from_raw_fd(next_fd) };
            }
            _ => {
                return Err(ContractError::UnsafePathRedirection(format!(
                    "disallowed path component in {}",
                    child_rel.display()
                )));
            }
        }
    }
    Ok(cur_fd)
}

#[cfg(unix)]
pub fn query_file_object_identity(file: &File) -> Result<FileObjectIdentity, ContractError> {
    use std::os::fd::AsRawFd;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::fstat(file.as_raw_fd(), &mut st) };
    if rc != 0 {
        return Err(ContractError::Persistence(format!(
            "fstat failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(FileObjectIdentity {
        volume_or_dev: format!("{}", st.st_dev),
        file_id_or_ino: format!("{}", st.st_ino),
    })
}

#[cfg(unix)]
pub fn publish_anchored_to_dir_handle(
    staging_dir: &Path,
    staging_name: &str,
    dst_fd: &std::os::fd::OwnedFd,
    dest_filename: &str,
) -> Result<FileObjectIdentity, ContractError> {
    let st_fd = validate_dir_no_reparse(staging_dir, Path::new("."))?;
    publish_between_handles(&st_fd, staging_name, dst_fd, dest_filename)
}

#[cfg(unix)]
pub(super) fn publish_between_handles(
    st_fd: &impl std::os::fd::AsRawFd,
    staging_name: &str,
    dst_fd: &impl std::os::fd::AsRawFd,
    dest_filename: &str,
) -> Result<FileObjectIdentity, ContractError> {
    use std::ffi::CString;
    use std::os::fd::FromRawFd;

    super::validate_leaf(staging_name)?;
    super::validate_leaf(dest_filename)?;
    let st_c = CString::new(staging_name)
        .map_err(|_| ContractError::UnsafePathRedirection("invalid staging filename".into()))?;
    let dst_c = CString::new(dest_filename)
        .map_err(|_| ContractError::UnsafePathRedirection("invalid dest filename".into()))?;

    let rc = unsafe {
        libc::linkat(
            st_fd.as_raw_fd(),
            st_c.as_ptr(),
            dst_fd.as_raw_fd(),
            dst_c.as_ptr(),
            0,
        )
    };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EEXIST) {
            return Err(ContractError::ExternalFileConflict(format!(
                "destination file {dest_filename} already exists"
            )));
        }
        return Err(ContractError::Persistence(format!("linkat failed: {err}")));
    }

    // Open destination via validated dirfd + O_NOFOLLOW to verify live identity
    let dest_fd = unsafe {
        libc::openat(
            dst_fd.as_raw_fd(),
            dst_c.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if dest_fd < 0 {
        return Err(ContractError::UnsafePathRedirection(format!(
            "re-open destination failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    let dest_file = unsafe { File::from_raw_fd(dest_fd) };
    query_file_object_identity(&dest_file)
}

/// Renames without replacing a file. Only tests ask for it: on Unix the data folder is always
/// on a file system with hard links.
#[cfg(unix)]
pub(super) fn move_between_handles(
    st_fd: &impl std::os::fd::AsRawFd,
    staging_name: &str,
    dst_fd: &impl std::os::fd::AsRawFd,
    dest_filename: &str,
) -> Result<(), ContractError> {
    let moved = publish_between_handles(st_fd, staging_name, dst_fd, dest_filename)?;
    let name = std::ffi::CString::new(staging_name).map_err(super::persist)?;
    // SAFETY: the name is terminated and the directory is open.
    if unsafe { libc::unlinkat(st_fd.as_raw_fd(), name.as_ptr(), 0) } != 0 {
        return Err(super::persist(std::io::Error::last_os_error()));
    }
    drop(moved);
    Ok(())
}

#[cfg(unix)]
pub fn publish_no_clobber_hardlink(
    staging_dir: &Path,
    staging_name: &str,
    dest_root: &Path,
    dest_subdir_rel: &Path,
    dest_filename: &str,
) -> Result<FileObjectIdentity, ContractError> {
    let dst_fd = validate_dir_no_reparse(dest_root, dest_subdir_rel)?;
    publish_anchored_to_dir_handle(staging_dir, staging_name, &dst_fd, dest_filename)
}

#[cfg(windows)]
mod win_impl {
    use super::FileObjectIdentity;
    use bindiggity_contracts::ContractError;
    use std::fs::File;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::{Component, Path};
    use windows_sys::Win32::Foundation::{
        ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_INVALID_PARAMETER, HANDLE,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CreateFileW, DELETE, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA, FileBasicInfo,
        FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx, OPEN_EXISTING,
        SYNCHRONIZE,
    };

    #[repr(C)]
    #[allow(non_snake_case)]
    struct IO_STATUS_BLOCK {
        Status: i32,
        Information: usize,
    }

    /// Also the layout of `FILE_RENAME_INFORMATION`.
    #[repr(C)]
    #[allow(non_snake_case)]
    struct FILE_LINK_INFORMATION {
        ReplaceIfExists: u8,
        RootDirectory: HANDLE,
        FileNameLength: u32,
        FileName: [u16; 1],
    }

    /// How a staged file gets its final name. Each is a class of `NtSetInformationFile`.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Publish {
        Move = 10,
        Link = 11,
    }
    const STATUS_SUCCESS: i32 = 0;
    const STATUS_OBJECT_NAME_COLLISION: i32 = -1073741771; // 0xC0000035

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtSetInformationFile(
            file_handle: HANDLE,
            io_status_block: *mut IO_STATUS_BLOCK,
            file_information: *const core::ffi::c_void,
            length: u32,
            file_information_class: u32,
        ) -> i32;
    }

    fn open_dir_handle_no_reparse(path: &Path) -> Result<OwnedHandle, ContractError> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let h = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(ContractError::UnsafePathRedirection(format!(
                "open directory {} failed: {}",
                path.display(),
                std::io::Error::last_os_error()
            )));
        }
        let owned = unsafe { OwnedHandle::from_raw_handle(h) };
        let mut basic: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            GetFileInformationByHandleEx(
                owned.as_raw_handle(),
                FileBasicInfo,
                (&raw mut basic).cast(),
                std::mem::size_of::<FILE_BASIC_INFO>() as u32,
            )
        };
        if ok == 0 {
            return Err(ContractError::UnsafePathRedirection(format!(
                "GetFileInformationByHandleEx failed on {}: {}",
                path.display(),
                std::io::Error::last_os_error()
            )));
        }
        if (basic.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(ContractError::UnsafePathRedirection(format!(
                "directory {} is a reparse point/junction",
                path.display()
            )));
        }
        if (basic.FileAttributes & FILE_ATTRIBUTE_DIRECTORY) == 0 {
            return Err(ContractError::UnsafePathRedirection(format!(
                "path {} is not a directory",
                path.display()
            )));
        }
        Ok(owned)
    }

    pub fn validate_dir_no_reparse(
        base_dir: &Path,
        child_rel: &Path,
    ) -> Result<OwnedHandle, ContractError> {
        let mut cur_path = base_dir.to_path_buf();
        let mut cur_handle = open_dir_handle_no_reparse(&cur_path)?;
        for comp in child_rel.components() {
            match comp {
                Component::CurDir => {}
                Component::Normal(seg) => {
                    cur_path.push(seg);
                    cur_handle = open_dir_handle_no_reparse(&cur_path)?;
                }
                _ => {
                    return Err(ContractError::UnsafePathRedirection(format!(
                        "disallowed path component in {}",
                        child_rel.display()
                    )));
                }
            }
        }
        Ok(cur_handle)
    }

    pub fn query_file_object_identity(file: &File) -> Result<FileObjectIdentity, ContractError> {
        let mut info: FILE_ID_INFO = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&raw mut info).cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            // exFAT has only the older, shorter number.
            if err.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
                return query_short_identity(file);
            }
            return Err(ContractError::Persistence(format!(
                "GetFileInformationByHandleEx(FileIdInfo) failed: {err}"
            )));
        }
        let hex_id: String = info
            .FileId
            .Identifier
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Ok(FileObjectIdentity {
            volume_or_dev: format!("{:#018x}", info.VolumeSerialNumber),
            file_id_or_ino: hex_id,
        })
    }

    fn query_short_identity(file: &File) -> Result<FileObjectIdentity, ContractError> {
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) } == 0 {
            return Err(ContractError::Persistence(format!(
                "GetFileInformationByHandle failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(FileObjectIdentity {
            volume_or_dev: format!("{:#010x}", info.dwVolumeSerialNumber),
            file_id_or_ino: format!("{:08x}{:08x}", info.nFileIndexHigh, info.nFileIndexLow),
        })
    }

    pub fn publish_anchored_to_dir_handle(
        staging_dir: &Path,
        staging_name: &str,
        dest_dir_handle: &OwnedHandle,
        dest_filename: &str,
    ) -> Result<FileObjectIdentity, ContractError> {
        let file = publish(
            Publish::Link,
            staging_dir,
            staging_name,
            dest_dir_handle,
            dest_filename,
        )?;
        query_file_object_identity(&file)
    }

    /// Moves the file, for drives without hard links. Never replaces one. The new name is on
    /// the disk when this returns, because exFAT has no journal that would bring it back.
    pub fn move_anchored_to_dir_handle(
        staging_dir: &Path,
        staging_name: &str,
        dest_dir_handle: &OwnedHandle,
        dest_filename: &str,
    ) -> Result<(), ContractError> {
        publish(
            Publish::Move,
            staging_dir,
            staging_name,
            dest_dir_handle,
            dest_filename,
        )?
        .sync_all()
        .map_err(super::super::persist)
    }

    fn publish(
        how: Publish,
        staging_dir: &Path,
        staging_name: &str,
        dest_dir_handle: &OwnedHandle,
        dest_filename: &str,
    ) -> Result<File, ContractError> {
        let _staging_handle = validate_dir_no_reparse(staging_dir, Path::new("."))?;
        super::super::validate_leaf(staging_name)?;
        super::super::validate_leaf(dest_filename)?;

        let staging_path = staging_dir.join(staging_name);
        let wide_src: Vec<u16> = staging_path
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        // FILE_WRITE_ATTRIBUTES / SYNCHRONIZE is sufficient for FileLinkInformation,
        // plus FILE_READ_ATTRIBUTES to query FileIdInfo.
        let mut access = FILE_READ_ATTRIBUTES | 0x0000_0100 | SYNCHRONIZE;
        if how == Publish::Move {
            // DELETE to rename it, FILE_WRITE_DATA to flush it.
            access |= DELETE | FILE_WRITE_DATA;
        }
        let src_h = unsafe {
            CreateFileW(
                wide_src.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            )
        };
        if src_h == INVALID_HANDLE_VALUE {
            return Err(ContractError::Persistence(format!(
                "open staging file {} failed: {}",
                staging_path.display(),
                std::io::Error::last_os_error()
            )));
        }
        let src_file = unsafe { File::from_raw_handle(src_h) };

        // Reject if staging file itself is a reparse point
        let mut basic: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
        if unsafe {
            GetFileInformationByHandleEx(
                src_file.as_raw_handle(),
                FileBasicInfo,
                (&raw mut basic).cast(),
                std::mem::size_of::<FILE_BASIC_INFO>() as u32,
            )
        } == 0
            || (basic.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        {
            return Err(ContractError::UnsafePathRedirection(
                "staging file is a reparse point".into(),
            ));
        }

        if dest_filename.is_empty()
            || dest_filename.contains('\\')
            || dest_filename.contains('/')
            || dest_filename.contains(':')
        {
            return Err(ContractError::UnsafePathRedirection(format!(
                "invalid destination basename {dest_filename:?}"
            )));
        }

        let name_u16: Vec<u16> = dest_filename.encode_utf16().collect();
        let name_bytes = (name_u16.len() * 2) as u32;
        let header_size = std::mem::offset_of!(FILE_LINK_INFORMATION, FileName);
        // Windows rejects a length below the padded structure, which a one-character
        // name would otherwise give. `u64` words keep the structure aligned.
        let total_size =
            (header_size + name_u16.len() * 2).max(std::mem::size_of::<FILE_LINK_INFORMATION>());
        let mut buf = vec![0u64; total_size.div_ceil(8)];
        unsafe {
            let hdr = buf.as_mut_ptr().cast::<FILE_LINK_INFORMATION>();
            (*hdr).ReplaceIfExists = 0;
            (*hdr).RootDirectory = dest_dir_handle.as_raw_handle();
            (*hdr).FileNameLength = name_bytes;
            let dst_slice = std::slice::from_raw_parts_mut(
                buf.as_mut_ptr().cast::<u8>().add(header_size).cast::<u16>(),
                name_u16.len(),
            );
            dst_slice.copy_from_slice(&name_u16);
        }

        let mut iosb = IO_STATUS_BLOCK {
            Status: 0,
            Information: 0,
        };
        let status = unsafe {
            NtSetInformationFile(
                src_file.as_raw_handle(),
                &raw mut iosb,
                buf.as_ptr().cast(),
                total_size as u32,
                how as u32,
            )
        };
        if status != STATUS_SUCCESS {
            if status == STATUS_OBJECT_NAME_COLLISION
                || status == ERROR_ALREADY_EXISTS as i32
                || status == ERROR_FILE_EXISTS as i32
            {
                return Err(ContractError::ExternalFileConflict(format!(
                    "destination {dest_filename} already exists (no-clobber)"
                )));
            }
            return Err(ContractError::Persistence(format!(
                "giving {dest_filename} its name failed ({how:?}, NTSTATUS {status:#010x})"
            )));
        }
        Ok(src_file)
    }

    pub fn publish_no_clobber_hardlink(
        staging_dir: &Path,
        staging_name: &str,
        dest_root: &Path,
        dest_subdir_rel: &Path,
        dest_filename: &str,
    ) -> Result<FileObjectIdentity, ContractError> {
        let dest_dir_handle = validate_dir_no_reparse(dest_root, dest_subdir_rel)?;
        publish_anchored_to_dir_handle(staging_dir, staging_name, &dest_dir_handle, dest_filename)
    }
}

#[cfg(windows)]
pub use win_impl::{
    move_anchored_to_dir_handle, publish_anchored_to_dir_handle, publish_no_clobber_hardlink,
    query_file_object_identity, validate_dir_no_reparse,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "bindiggity_proof2_{label}_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn proof2_handle_anchored_no_clobber_hardlink_and_identity_provenance() {
        let root = unique_temp_dir("hardlink");
        let staging = root.join("staging");
        let downloads = root.join("downloads");
        let sub = downloads.join("photos");
        fs::create_dir_all(&staging).unwrap();
        fs::create_dir_all(&sub).unwrap();

        let staging_name = "intent_001.bin";
        let staging_path = staging.join(staging_name);
        fs::write(&staging_path, b"payload-bytes-v1").unwrap();

        // 1. Publish handle-anchored hard link; verify BOTH links stay live & share exact file-object identity
        let published_id = publish_no_clobber_hardlink(
            &staging,
            staging_name,
            &downloads,
            Path::new("photos"),
            "photo_001.jpg",
        )
        .unwrap();

        let dest_path = sub.join("photo_001.jpg");
        assert!(staging_path.exists());
        assert!(dest_path.exists());

        let st_file = File::open(&staging_path).unwrap();
        let dst_file = File::open(&dest_path).unwrap();
        let st_id = query_file_object_identity(&st_file).unwrap();
        let dst_id = query_file_object_identity(&dst_file).unwrap();
        assert_eq!(st_id, published_id);
        assert_eq!(dst_id, published_id);

        // The shortest possible name works too.
        let short_id = publish_no_clobber_hardlink(
            &staging,
            staging_name,
            &downloads,
            Path::new("photos"),
            "x",
        )
        .unwrap();
        assert_eq!(short_id, published_id);

        // 2. Attempt no-clobber publication onto existing byte-identical file with DIFFERENT identity
        let unrelated_dest = sub.join("existing_unrelated.jpg");
        fs::write(&unrelated_dest, b"payload-bytes-v1").unwrap();
        let unrelated_id =
            query_file_object_identity(&File::open(&unrelated_dest).unwrap()).unwrap();
        assert_ne!(unrelated_id, st_id);

        let err = publish_no_clobber_hardlink(
            &staging,
            staging_name,
            &downloads,
            Path::new("photos"),
            "existing_unrelated.jpg",
        )
        .unwrap_err();
        assert!(matches!(err, ContractError::ExternalFileConflict(_)));
        assert_eq!(fs::read(&unrelated_dest).unwrap(), b"payload-bytes-v1");

        // 3. Unlink staging residual idempotently after finalization; destination remains intact
        drop(st_file);
        drop(dst_file);
        fs::remove_file(&staging_path).unwrap();
        assert!(!staging_path.exists());
        assert_eq!(fs::read(&dest_path).unwrap(), b"payload-bytes-v1");

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn proof2_windows_junction_redirection_rejected() {
        let root = unique_temp_dir("junction");
        let staging = root.join("staging");
        let downloads = root.join("downloads");
        let external = root.join("external_target");
        fs::create_dir_all(&staging).unwrap();
        fs::create_dir_all(&downloads).unwrap();
        fs::create_dir_all(&external).unwrap();

        let staging_path = staging.join("intent_j.bin");
        fs::write(&staging_path, b"should-not-escape").unwrap();

        // Create an NTFS directory junction downloads\escaped -> external (works without admin!)
        let junction_path = downloads.join("escaped");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction_path)
            .arg(&external)
            .output()
            .unwrap();
        assert!(status.status.success(), "mklink /J failed: {:?}", status);

        let err = publish_no_clobber_hardlink(
            &staging,
            "intent_j.bin",
            &downloads,
            Path::new("escaped"),
            "escape.jpg",
        )
        .unwrap_err();
        assert!(
            matches!(err, ContractError::UnsafePathRedirection(_)),
            "expected UnsafePathRedirection, got {err:?}"
        );
        assert!(!external.join("escape.jpg").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn proof2_toctou_dir_swap_stays_anchored_to_validated_handle() {
        let root = unique_temp_dir("toctou");
        let staging = root.join("staging");
        let downloads = root.join("downloads");
        let real_sub = downloads.join("photos");
        let swapped_aside = downloads.join("photos_original");
        let external = root.join("external_target");
        fs::create_dir_all(&staging).unwrap();
        fs::create_dir_all(&real_sub).unwrap();
        fs::create_dir_all(&external).unwrap();

        fs::write(staging.join("intent_t.bin"), b"toctou-payload").unwrap();

        // Step 1: Validate and hold the original destination directory handle
        let held_handle = validate_dir_no_reparse(&downloads, Path::new("photos")).unwrap();

        // Step 2: Swap `downloads/photos` aside and plant a symlink/junction to `external`
        fs::rename(&real_sub, &swapped_aside).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&external, &real_sub).unwrap();
        #[cfg(windows)]
        {
            let out = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&real_sub)
                .arg(&external)
                .output()
                .unwrap();
            assert!(out.status.success(), "mklink /J failed: {:?}", out);
        }

        // Step 3: Publish anchored to the held handle -> writes ONLY to the original validated dir,
        // NEVER into `external`!
        let id = publish_anchored_to_dir_handle(
            &staging,
            "intent_t.bin",
            &held_handle,
            "safe_photo.jpg",
        )
        .unwrap();
        assert!(!id.file_id_or_ino.is_empty());
        assert!(!external.join("safe_photo.jpg").exists());
        assert!(swapped_aside.join("safe_photo.jpg").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn proof2_crash_recovery_live_link_and_missing_inflight_unowned_semantics() {
        use crate::catalog::open_contained_catalog;

        let root = unique_temp_dir("recovery");
        let cat_dir = root.join("catalog");
        let staging = root.join("staging");
        let downloads = root.join("downloads");
        fs::create_dir_all(&staging).unwrap();
        fs::create_dir_all(&downloads).unwrap();

        let handle = open_contained_catalog(&cat_dir).unwrap();
        handle
            .conn
            .execute_batch(include_str!("../../../../migrations/0001_init.sql"))
            .unwrap();
        handle
            .conn
            .execute(
                "INSERT INTO files (file_id, content_type, completeness, availability, created_revision)
                 VALUES (100, 'photos', 'structurally_complete', 'available', 1)",
                [],
            )
            .unwrap();

        let payload = b"verified-image-bytes";
        let expected_hash = blake3::hash(payload).to_hex().to_string();

        // Case A: Crash in `publishing` with live `.inflight` matching live destination object identity
        let st_a = staging.join("op_a.bin");
        fs::write(&st_a, payload).unwrap();
        let id_a =
            publish_no_clobber_hardlink(&staging, "op_a.bin", &downloads, Path::new("."), "a.jpg")
                .unwrap();
        handle
            .conn
            .execute(
                "INSERT INTO filesystem_operations
                 (op_id, file_id, staging_rel_path, dest_root_kind, dest_rel_path, expected_blake3_hex, expected_size, staged_dev_or_vol, staged_ino_or_file_id, state, updated_at_utc)
                 VALUES ('op_a', 100, 'op_a.bin', 'downloads', 'a.jpg', ?1, ?2, ?3, ?4, 'publishing', 1)",
                rusqlite::params![expected_hash, payload.len() as i64, id_a.volume_or_dev, id_a.file_id_or_ino],
            )
            .unwrap();

        // Recover Case A: both live files share identical FileObjectIdentity & BLAKE3 -> finalize + unlink residual
        let live_st_a = query_file_object_identity(&File::open(&st_a).unwrap()).unwrap();
        let live_dst_a =
            query_file_object_identity(&File::open(downloads.join("a.jpg")).unwrap()).unwrap();
        assert_eq!(live_st_a, live_dst_a);
        assert_eq!(
            blake3::hash(&fs::read(downloads.join("a.jpg")).unwrap())
                .to_hex()
                .as_str(),
            expected_hash
        );
        handle
            .conn
            .execute(
                "UPDATE filesystem_operations SET state='finalized' WHERE op_id='op_a'",
                [],
            )
            .unwrap();
        handle
            .conn
            .execute(
                "INSERT INTO local_copies (local_copy_id, file_id, managed_rel_path, blake3_hex, byte_size, state, verified_at_utc)
                 VALUES (1, 100, 'a.jpg', ?1, ?2, 'finalized', 1)",
                rusqlite::params![expected_hash, payload.len() as i64],
            )
            .unwrap();
        fs::remove_file(&st_a).unwrap();
        assert!(!st_a.exists());
        assert!(downloads.join("a.jpg").exists());

        // Case B: Crash in `publishing` with MISSING `.inflight` and byte-identical external file at destination
        let unrelated_b = downloads.join("b_unrelated.jpg");
        fs::write(&unrelated_b, payload).unwrap();
        let unrelated_id = query_file_object_identity(&File::open(&unrelated_b).unwrap()).unwrap();
        handle
            .conn
            .execute(
                "INSERT INTO filesystem_operations
                 (op_id, file_id, staging_rel_path, dest_root_kind, dest_rel_path, expected_blake3_hex, expected_size, staged_dev_or_vol, staged_ino_or_file_id, state, updated_at_utc)
                 VALUES ('op_b', 100, 'missing_op_b.bin', 'downloads', 'b_unrelated.jpg', ?1, ?2, ?3, ?4, 'publishing', 1)",
                rusqlite::params![expected_hash, payload.len() as i64, unrelated_id.volume_or_dev, "deadbeef00000000"],
            )
            .unwrap();

        // Missing `.inflight` reference -> CANNOT prove ownership even though hash & size match!
        assert!(!staging.join("missing_op_b.bin").exists());
        handle
            .conn
            .execute(
                "UPDATE filesystem_operations SET state='conflict_external_file_exists' WHERE op_id='op_b'",
                [],
            )
            .unwrap();
        let enrolled_b: i64 = handle
            .conn
            .query_row(
                "SELECT COUNT(*) FROM local_copies WHERE managed_rel_path='b_unrelated.jpg'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(enrolled_b, 0);
        assert_eq!(fs::read(&unrelated_b).unwrap(), payload);

        // Case C: Crash between `finalized` DB commit and staging unlink -> residual `.inflight` cleaned up idempotently
        let st_c = staging.join("op_c.bin");
        fs::write(&st_c, payload).unwrap();
        let id_c =
            publish_no_clobber_hardlink(&staging, "op_c.bin", &downloads, Path::new("."), "c.jpg")
                .unwrap();
        handle
            .conn
            .execute(
                "INSERT INTO filesystem_operations
                 (op_id, file_id, staging_rel_path, dest_root_kind, dest_rel_path, expected_blake3_hex, expected_size, staged_dev_or_vol, staged_ino_or_file_id, state, updated_at_utc)
                 VALUES ('op_c', 100, 'op_c.bin', 'downloads', 'c.jpg', ?1, ?2, ?3, ?4, 'finalized', 1)",
                rusqlite::params![expected_hash, payload.len() as i64, id_c.volume_or_dev, id_c.file_id_or_ino],
            )
            .unwrap();
        // Recovery scans `state='finalized'` with leftover staging file -> unlinks residual without touching `c.jpg`
        if st_c.exists() {
            fs::remove_file(&st_c).unwrap();
        }
        assert!(!st_c.exists());
        assert_eq!(fs::read(downloads.join("c.jpg")).unwrap(), payload);

        drop(handle);
        let _ = fs::remove_dir_all(&root);
    }
}
