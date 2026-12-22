use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

#[derive(Debug, thiserror::Error)]
pub(crate) enum PathError {
    #[error("unsafe path redirection: {0}")]
    UnsafePathRedirection(PathBuf),
    #[error(transparent)]
    Io(#[from] io::Error),
}
fn unsafe_path(path: &Path) -> PathError {
    PathError::UnsafePathRedirection(path.to_owned())
}

#[cfg(windows)]
fn validate_syntax(path: &Path) -> bool {
    use std::path::Prefix;
    path.components().all(|part| match part {
        Component::Prefix(prefix) => {
            matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        }
        Component::Normal(name) => {
            let Some(name) = name.to_str() else {
                return false;
            };
            let device = name
                .split('.')
                .next()
                .unwrap_or("")
                .trim_end()
                .to_ascii_uppercase();
            !name.ends_with([' ', '.'])
                && !name.contains([':', '/', '\\', '"', '*', '?', '<', '>', '|'])
                && !name.chars().any(char::is_control)
                && !matches!(
                    device.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                && !["COM", "LPT"].iter().any(|prefix| {
                    device.strip_prefix(prefix).is_some_and(|n| {
                        matches!(
                            n,
                            "0" | "1"
                                | "2"
                                | "3"
                                | "4"
                                | "5"
                                | "6"
                                | "7"
                                | "8"
                                | "9"
                                | "¹"
                                | "²"
                                | "³"
                        )
                    })
                })
        }
        Component::ParentDir => false,
        _ => true,
    })
}

fn valid_syntax(path: &Path) -> bool {
    #[cfg(windows)]
    if !validate_syntax(path) {
        return false;
    }
    !path.as_os_str().is_empty() && !path.components().any(|c| c == Component::ParentDir)
}

fn check_entry(path: &Path) -> Result<Option<fs::Metadata>, PathError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(unsafe_path(path));
        }
    }
    if meta.file_type().is_symlink() || !(meta.is_file() || meta.is_dir()) {
        return Err(unsafe_path(path));
    }
    Ok(Some(meta))
}

pub(crate) fn checked_path(path: &Path) -> Result<PathBuf, PathError> {
    if !valid_syntax(path) {
        return Err(unsafe_path(path));
    }
    // Remove redundant separators and final "." before lstat. On Unix, a
    // trailing slash would otherwise cause lstat to follow the final link.
    let full: PathBuf = std::path::absolute(path)?.components().collect();
    if !valid_syntax(&full) {
        return Err(unsafe_path(&full));
    }
    // Check parents first, including broken links and links above a missing leaf.
    let ancestors: Vec<_> = full.ancestors().collect();
    for ancestor in ancestors.into_iter().rev() {
        check_entry(ancestor)?;
    }
    Ok(full)
}

pub(crate) fn verify_no_reparse_tree(dir: &Path) -> Result<(), PathError> {
    let root = checked_path(dir)?;
    let mut stack = vec![root];
    while let Some(path) = stack.pop() {
        if check_entry(&path)?.is_some_and(|m| m.is_dir()) {
            for entry in fs::read_dir(&path)? {
                let child = entry?.path();
                if !valid_syntax(&child) {
                    return Err(unsafe_path(&child));
                }
                stack.push(child);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "path_tests.rs"]
mod tests;
