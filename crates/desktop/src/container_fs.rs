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
    if matches!(
        magic,
        0x6969 | 0x517b | 0xff53_4d42 | 0xfe53_4d42 | 0x794c_7630
    ) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "network or overlay catalog filesystem",
        ));
    }
    Ok(dir)
}
