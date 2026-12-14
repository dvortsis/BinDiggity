mod directory;
mod intents;
pub mod lifecycle;
pub use intents::{DestinationRoot, FilesystemIntentManager, ReconcileCounts};
pub mod ntfs_hardlink;
mod private_root;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod windows_acl;

pub use ntfs_hardlink::{
    FileObjectIdentity, publish_anchored_to_dir_handle, publish_no_clobber_hardlink,
    query_file_object_identity, validate_dir_no_reparse,
};
pub use private_root::PrivateRootManager;

use directory::Directory;
use schmooze_contracts::ContractError;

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
        publish_anchored_to_dir_handle(&source.path, source_leaf, &handle, dest_leaf)
    }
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
