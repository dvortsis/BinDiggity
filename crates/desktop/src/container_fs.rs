use std::{
    fs::{File, OpenOptions},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
};

/// Verify the existing directory that will contain the live catalog and its WAL.
pub fn verify_catalog_directory(path: &Path) -> io::Result<File> {
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?;
    let meta = dir.metadata()?;
    if meta.mode() & 0o7777 != 0o700 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "catalog requires an owner-only 0700 directory",
        ));
    }
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the directory fd stays open while fstatfs initializes stat.
    let magic = unsafe {
        if libc::fstatfs(dir.as_raw_fd(), stat.as_mut_ptr()) < 0 {
            return Err(io::Error::last_os_error());
        }
        stat.assume_init().f_type as u32
    };
    if !is_allowed_local_filesystem(magic) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("unsupported catalog filesystem (magic {magic:#x}); a local disk is required"),
        ));
    }
    Ok(dir)
}

/// Strict allowlist of local Linux filesystems that honor POSIX locking and WAL shared memory.
/// Everything else, including NFS (`0x6969`), SMB (`0x517b`), CIFS (`0xff53_4d42`),
/// SMB2 (`0xfe53_4d42`), overlayfs (`0x794c_7630`) and FUSE (`0x6573_5546`), is rejected.
fn is_allowed_local_filesystem(magic: u32) -> bool {
    matches!(
        magic,
        0xef53 // ext2/ext3/ext4
            | 0x5846_5342 // XFS
            | 0x9123_683e // Btrfs
            | 0x2fc1_2fc1 // ZFS
            | 0xf2f5_2010 // F2FS
            | 0xca45_1a4e // bcachefs
            | 0x0102_1994 // tmpfs
    )
}

#[cfg(test)]
mod tests {
    use super::is_allowed_local_filesystem;

    #[test]
    fn allowlist_accepts_local_and_rejects_network_overlay_fuse() {
        for magic in [
            0xef53,
            0x5846_5342,
            0x9123_683e,
            0x2fc1_2fc1,
            0xf2f5_2010,
            0xca45_1a4e,
            0x0102_1994,
        ] {
            assert!(is_allowed_local_filesystem(magic), "{magic:#x}");
        }
        for magic in [
            0x6969,
            0x517b,
            0xff53_4d42,
            0xfe53_4d42,
            0x794c_7630,
            0x6573_5546,
            0,
        ] {
            assert!(!is_allowed_local_filesystem(magic), "{magic:#x}");
        }
    }
}
