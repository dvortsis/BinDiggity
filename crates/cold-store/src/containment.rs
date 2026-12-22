use crate::{ColdStoreError, path_checks};
use rocksdb::Env;
use std::{
    ffi::{CStr, CString, c_char},
    io,
    path::Path,
};

pub(crate) use path_checks::checked_path;

impl From<path_checks::PathError> for ColdStoreError {
    fn from(value: path_checks::PathError) -> Self {
        match value {
            path_checks::PathError::Io(e) => Self::Io(e),
            path_checks::PathError::UnsafePathRedirection(path) => {
                Self::UnsafePathRedirection(path)
            }
        }
    }
}

pub fn verify_no_reparse_tree(dir: &Path) -> Result<(), ColdStoreError> {
    Ok(path_checks::verify_no_reparse_tree(dir)?)
}
unsafe extern "C" {
    fn bd_contained_env(root: *const c_char) -> *mut librocksdb_sys::rocksdb_env_t;
}

// C++ passes NUL-terminated strings borrowed for the duration of this call.
// Return false on any metadata failure or non-filesystem path.
#[unsafe(no_mangle)]
unsafe extern "C" fn bd_path_allowed(root: *const c_char, name: *const c_char) -> bool {
    let (Ok(root), Ok(name)) = (
        unsafe { CStr::from_ptr(root) }.to_str(),
        unsafe { CStr::from_ptr(name) }.to_str(),
    ) else {
        return false;
    };
    let path = Path::new(name);
    path.is_absolute() && path.starts_with(root) && checked_path(path).is_ok()
}

pub(crate) fn environment(root: &Path) -> Result<Env, ColdStoreError> {
    let name = CString::new(
        root.to_str()
            .ok_or_else(|| ColdStoreError::UnsafePathRedirection(root.into()))?,
    )
    .map_err(|_| ColdStoreError::UnsafePathRedirection(root.into()))?;
    // The native factory copies the root and transfers sole C-handle ownership.
    let raw = unsafe { bd_contained_env(name.as_ptr()) };
    if raw.is_null() {
        return Err(io::Error::other("could not construct contained RocksDB Env").into());
    }
    Ok(unsafe { Env::from_raw(raw) })
}
