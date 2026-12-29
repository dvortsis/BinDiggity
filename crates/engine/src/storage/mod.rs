pub mod backup_upkeep;
pub mod credentials;
mod directory;
pub mod hybrid_backup;
mod intents;
pub mod io_priority;
pub mod lifecycle;
pub mod locations;
pub mod pio;
pub use intents::{
    DestinationRoot, FilesystemIntentManager, PARTIAL_RETENTION_SECS, ReconcileCounts, StageDigest,
    StagedExtent, StagedFile, digest_stage,
};
pub mod ntfs_hardlink;
mod private_root;
#[cfg(test)]
mod tests;
mod volume;
#[cfg(windows)]
mod windows_acl;

#[cfg(not(windows))]
pub use credentials::use_vault_key_file;
pub use credentials::{
    DraftCredentials, DraftEndpoint, LoadedCredentials, ProviderCredentials,
    ProviderPoolBuildResult, build_draft_pool, build_provider_pools, load_credentials,
    remove_endpoint_credentials, set_endpoint_credentials,
};
pub use ntfs_hardlink::{
    FileObjectIdentity, publish_anchored_to_dir_handle, publish_no_clobber_hardlink,
    query_file_object_identity, validate_dir_no_reparse,
};
pub use private_root::{
    ColdBackupMode, DEFAULT_COLD_LEAF, DualRootConfig, PathSlot, PrivateRootManager,
    validate_cold_root,
};

#[cfg(windows)]
pub use volume::{DriveWatch, Volume, drive_letter};

use bindiggity_contracts::ContractError;
pub(crate) use directory::{Directory, OpenMode};

fn persist(err: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(err.to_string())
}

/// A single portable filename. Exclude Win32 device, ADS and normalization aliases.
fn validate_leaf(name: &str) -> Result<(), ContractError> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"]
        .iter()
        .filter_map(|p| stem.strip_prefix(p))
        .any(|suffix| {
            suffix.chars().count() == 1
                && suffix
                    .chars()
                    .all(|c| c.is_ascii_digit() || "¹²³".contains(c))
        });
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|c| c.is_control() || r#"\/:"*?<>|"#.contains(c))
        || device
    {
        return Err(ContractError::UnsafePathRedirection(format!(
            "invalid filename {name:?}"
        )));
    }
    Ok(())
}

/// Read at most max_bytes from a regular file under a managed storage directory.
pub fn read_managed_file_prefix(
    root: &PrivateRootManager,
    rel_path: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, ContractError> {
    read_managed_file_prefix_checked(root, rel_path, max_bytes, None)?
        .ok_or_else(|| persist("managed file is missing"))
}

/// Skip a stale local-copy record when the leaf is missing or its size changed.
pub fn read_managed_file_prefix_checked(
    root: &PrivateRootManager,
    rel_path: &str,
    max_bytes: usize,
    expected_size: Option<u64>,
) -> Result<Option<Vec<u8>>, ContractError> {
    use std::io::Read;
    let Some(file) = open_managed_file(root, rel_path)? else {
        return Ok(None);
    };
    if let Some(size) = expected_size
        && file.metadata().map_err(persist)?.len() != size
    {
        return Ok(None);
    }
    let mut prefix = Vec::new();
    file.take(max_bytes as u64)
        .read_to_end(&mut prefix)
        .map_err(persist)?;
    Ok(Some(prefix))
}

pub fn open_managed_file(
    root: &PrivateRootManager,
    rel_path: &str,
) -> Result<Option<std::fs::File>, ContractError> {
    open_managed_with_mode(root, rel_path, OpenMode::Read)
}

pub(crate) fn open_managed_with_mode(
    root: &PrivateRootManager,
    rel_path: &str,
    mode: OpenMode,
) -> Result<Option<std::fs::File>, ContractError> {
    let (parent, leaf) = rel_path
        .rsplit_once('/')
        .ok_or_else(|| ContractError::UnsafePathRedirection("missing managed directory".into()))?;
    if !matches!(
        parent.split('/').next(),
        Some("downloads" | "cache" | "backups")
    ) {
        return Err(ContractError::UnsafePathRedirection(
            "unknown managed directory".into(),
        ));
    }
    let mut parts = parent.split('/');
    let mut dir = root.destination_dir(parts.next().unwrap_or_default())?;
    for component in parts {
        dir = dir.child(component, false)?;
    }
    dir.leaf(leaf, mode)
}

fn link(
    source: &Directory,
    source_leaf: &str,
    dest: &Directory,
    dest_leaf: &str,
) -> Result<FileObjectIdentity, ContractError> {
    #[cfg(unix)]
    {
        ntfs_hardlink::publish_between_handles(&source.file, source_leaf, &dest.file, dest_leaf)
    }
    #[cfg(windows)]
    {
        let handle = dest.file.try_clone().map_err(persist)?.into();
        publish_anchored_to_dir_handle(&source.checked_path()?, source_leaf, &handle, dest_leaf)
    }
}

/// Moves a finished file without replacing one. For drives without hard links, where a file
/// cannot have both names until the catalog knows about the new one.
fn move_new(
    source: &Directory,
    source_leaf: &str,
    dest: &Directory,
    dest_leaf: &str,
) -> Result<(), ContractError> {
    #[cfg(unix)]
    {
        ntfs_hardlink::move_between_handles(&source.file, source_leaf, &dest.file, dest_leaf)?;
    }
    #[cfg(windows)]
    {
        let handle = dest.file.try_clone().map_err(persist)?.into();
        ntfs_hardlink::move_anchored_to_dir_handle(
            &source.checked_path()?,
            source_leaf,
            &handle,
            dest_leaf,
        )?;
    }
    source.sync()?;
    dest.sync()
}

/// Gives a file its final name in the same directory without replacing one.
fn rename_new(dir: &Directory, from: &str, to: &str) -> Result<(), ContractError> {
    if !dir.features.hard_links {
        return move_new(dir, from, dir, to);
    }
    link(dir, from, dir, to)?;
    dir.sync()?;
    dir.remove(from)
}

fn random_uuid() -> Result<String, ContractError> {
    let mut bytes = [0u8; 16];
    #[cfg(unix)]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut bytes))
            .map_err(persist)?;
    }
    #[cfg(windows)]
    {
        #[link(name = "bcrypt")]
        unsafe extern "system" {
            fn BCryptGenRandom(
                algorithm: *mut std::ffi::c_void,
                buffer: *mut u8,
                len: u32,
                flags: u32,
            ) -> i32;
        }
        if unsafe { BCryptGenRandom(std::ptr::null_mut(), bytes.as_mut_ptr(), 16, 2) } != 0 {
            return Err(persist("system random generator failed"));
        }
    }
    bytes[6] = (bytes[6] & 15) | 0x40;
    bytes[8] = (bytes[8] & 63) | 0x80;
    let n = u128::from_be_bytes(bytes);
    Ok(format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        n >> 96,
        (n >> 80) as u16,
        (n >> 64) as u16,
        (n >> 48) as u16,
        n & 0xffffffffffff
    ))
}
