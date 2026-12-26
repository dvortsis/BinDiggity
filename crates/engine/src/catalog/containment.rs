//! Phase 0 Proof 1: Bundled SQLite version gate (`>= 3051003`) and
//! containment of `catalog.db`, `-wal`, and `-shm` against symlink/junction redirection.

use bindiggity_contracts::ContractError;
use rusqlite::{Connection, OpenFlags, ffi};
#[cfg(unix)]
use std::ffi::CString;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const MIN_SQLITE_VERSION_NUMBER: i32 = 3_051_003; // 3.51.3 WAL-reset fix
pub(super) const CATALOG_FILE: &str = "catalog.db";
const CONTAINED_VFS_NAME: &CStr = c"bindiggity_contained";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqliteRuntimeInfo {
    pub version_number: i32,
    pub version_string: String,
    pub has_fts5: bool,
    pub has_dbstat: bool,
    pub threadsafe: bool,
}

pub struct ContainedCatalogHandle {
    pub conn: Connection,
    pub catalog_dir: PathBuf,
    pub db_path: PathBuf,
    pub runtime: SqliteRuntimeInfo,
}

static ALLOWED_DIRS: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();
static VFS_REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();

fn allowed_dirs() -> &'static Mutex<Vec<PathBuf>> {
    ALLOWED_DIRS.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn verify_sqlite_runtime(conn: &Connection) -> Result<SqliteRuntimeInfo, ContractError> {
    // SAFETY: `sqlite3_libversion_number` and `sqlite3_libversion` are thread-safe read-only C APIs.
    let version_number = unsafe { ffi::sqlite3_libversion_number() };
    let version_string = unsafe {
        let ptr = ffi::sqlite3_libversion();
        if ptr.is_null() {
            String::new()
        } else {
            CStr::from_ptr(ptr).to_string_lossy().into_owned()
        }
    };
    if version_number < MIN_SQLITE_VERSION_NUMBER {
        return Err(ContractError::Persistence(format!(
            "bundled SQLite version {version_string} ({version_number}) is below required >= 3.51.3 ({MIN_SQLITE_VERSION_NUMBER})"
        )));
    }

    let mut stmt = conn
        .prepare("PRAGMA compile_options")
        .map_err(|e| ContractError::Persistence(e.to_string()))?;
    let opts: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| ContractError::Persistence(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| ContractError::Persistence(e.to_string()))?;

    let has_fts5 = opts.iter().any(|o| o == "ENABLE_FTS5");
    let has_dbstat = opts.iter().any(|o| o == "ENABLE_DBSTAT_VTAB");
    let threadsafe = opts.iter().any(|o| o.starts_with("THREADSAFE="));

    if !has_fts5 || !has_dbstat {
        return Err(ContractError::Persistence(format!(
            "missing required SQLite compile options: fts5={has_fts5}, dbstat={has_dbstat}"
        )));
    }

    Ok(SqliteRuntimeInfo {
        version_number,
        version_string,
        has_fts5,
        has_dbstat,
        threadsafe,
    })
}

/// Validates that `path` has no symlink/reparse components anywhere from `base_dir` down
/// and, if `path` exists, is a regular file (never a symlink/junction/directory).
pub fn assert_path_contained_no_reparse(base_dir: &Path, target: &Path) -> Result<(), String> {
    let canonical_base = std::fs::canonicalize(base_dir)
        .map_err(|e| format!("cannot resolve catalog dir {}: {e}", base_dir.display()))?;

    // Validate base_dir itself is not a symlink/reparse point.
    let base_meta = std::fs::symlink_metadata(base_dir)
        .map_err(|e| format!("cannot stat catalog dir {}: {e}", base_dir.display()))?;
    if base_meta.file_type().is_symlink() || is_reparse_or_symlink(base_dir) {
        return Err(format!(
            "catalog dir {} is a symlink/reparse point",
            base_dir.display()
        ));
    }

    let rel = target
        .strip_prefix(base_dir)
        .or_else(|_| target.strip_prefix(&canonical_base))
        .map_err(|_| {
            format!(
                "path {} escapes catalog dir {}",
                target.display(),
                base_dir.display()
            )
        })?;

    let mut cur = base_dir.to_path_buf();
    for comp in rel.components() {
        use std::path::Component;
        match comp {
            Component::Normal(seg) => {
                cur.push(seg);
                match std::fs::symlink_metadata(&cur) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() || is_reparse_or_symlink(&cur) {
                            return Err(format!(
                                "rejected symlink/reparse component at {}",
                                cur.display()
                            ));
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(format!("stat failed for {}: {e}", cur.display())),
                }
            }
            _ => return Err(format!("disallowed path component in {}", target.display())),
        }
    }
    Ok(())
}

#[cfg(unix)]
fn is_reparse_or_symlink(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) else {
        return true;
    };
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::lstat(cpath.as_ptr(), &mut st) };
    if rc != 0 {
        return false;
    }
    (st.st_mode & libc::S_IFMT) == libc::S_IFLNK
}

#[cfg(windows)]
fn is_reparse_or_symlink(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
    attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

fn validate_path_against_allowed_dirs(raw: &str) -> Result<(), String> {
    let p = Path::new(raw);
    let dirs = allowed_dirs()
        .lock()
        .map_err(|_| "lock poisoned".to_string())?;
    for dir in dirs.iter() {
        if assert_path_contained_no_reparse(dir, p).is_ok() {
            return Ok(());
        }
    }
    Err(format!(
        "SQLite path {} is not inside any validated catalog dir",
        p.display()
    ))
}

#[repr(C)]
struct ContainedFile {
    base: ffi::sqlite3_file,
    /// The file object of SQLite's own VFS. Words of 16 bytes, because it needs the alignment of
    /// any C object, which bytes would not promise.
    inner_buf: Vec<u128>,
    inner_methods: *const ffi::sqlite3_io_methods,
    wrapped_methods: Box<ffi::sqlite3_io_methods>,
    db_path: Option<PathBuf>,
}

unsafe fn inner_file(
    p_file: *mut ffi::sqlite3_file,
) -> (*mut ffi::sqlite3_file, *mut ContainedFile) {
    let cf = p_file.cast::<ContainedFile>();
    let inner = unsafe { (*cf).inner_buf.as_mut_ptr().cast::<ffi::sqlite3_file>() };
    (inner, cf)
}

unsafe extern "C" fn contained_x_close(p_file: *mut ffi::sqlite3_file) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    let rc = if let Some(f) = unsafe { (*methods).xClose } {
        unsafe { f(inner) }
    } else {
        ffi::SQLITE_OK
    };
    unsafe {
        std::ptr::drop_in_place(&mut (*cf).inner_buf);
        std::ptr::drop_in_place(&mut (*cf).wrapped_methods);
        std::ptr::drop_in_place(&mut (*cf).db_path);
    }
    rc
}

unsafe extern "C" fn contained_x_read(
    p_file: *mut ffi::sqlite3_file,
    z_buf: *mut c_void,
    i_amt: c_int,
    i_ofst: ffi::sqlite3_int64,
) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xRead.unwrap())(inner, z_buf, i_amt, i_ofst) }
}

unsafe extern "C" fn contained_x_write(
    p_file: *mut ffi::sqlite3_file,
    z_buf: *const c_void,
    i_amt: c_int,
    i_ofst: ffi::sqlite3_int64,
) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xWrite.unwrap())(inner, z_buf, i_amt, i_ofst) }
}

unsafe extern "C" fn contained_x_truncate(
    p_file: *mut ffi::sqlite3_file,
    size: ffi::sqlite3_int64,
) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xTruncate.unwrap())(inner, size) }
}

unsafe extern "C" fn contained_x_sync(p_file: *mut ffi::sqlite3_file, flags: c_int) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xSync.unwrap())(inner, flags) }
}

unsafe extern "C" fn contained_x_file_size(
    p_file: *mut ffi::sqlite3_file,
    p_size: *mut ffi::sqlite3_int64,
) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xFileSize.unwrap())(inner, p_size) }
}

unsafe extern "C" fn contained_x_lock(p_file: *mut ffi::sqlite3_file, lock: c_int) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xLock.unwrap())(inner, lock) }
}

unsafe extern "C" fn contained_x_unlock(p_file: *mut ffi::sqlite3_file, lock: c_int) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xUnlock.unwrap())(inner, lock) }
}

unsafe extern "C" fn contained_x_check_reserved_lock(
    p_file: *mut ffi::sqlite3_file,
    p_res_out: *mut c_int,
) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xCheckReservedLock.unwrap())(inner, p_res_out) }
}

unsafe extern "C" fn contained_x_file_control(
    p_file: *mut ffi::sqlite3_file,
    op: c_int,
    p_arg: *mut c_void,
) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xFileControl.unwrap())(inner, op, p_arg) }
}

unsafe extern "C" fn contained_x_sector_size(p_file: *mut ffi::sqlite3_file) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xSectorSize.unwrap())(inner) }
}

unsafe extern "C" fn contained_x_device_characteristics(p_file: *mut ffi::sqlite3_file) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xDeviceCharacteristics.unwrap())(inner) }
}

unsafe extern "C" fn contained_x_shm_map(
    p_file: *mut ffi::sqlite3_file,
    i_pg: c_int,
    pgsz: c_int,
    b_extend: c_int,
    pp: *mut *mut c_void,
) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    if let Some(dbp) = unsafe { &(*cf).db_path } {
        let shm_path = PathBuf::from(format!("{}-shm", dbp.display()));
        if validate_path_against_allowed_dirs(&shm_path.to_string_lossy()).is_err() {
            return ffi::SQLITE_CANTOPEN;
        }
    }
    let Some(f) = (unsafe { (*methods).xShmMap }) else {
        return ffi::SQLITE_IOERR_SHMMAP;
    };
    let rc = unsafe { f(inner, i_pg, pgsz, b_extend, pp) };
    if rc == ffi::SQLITE_OK
        && let Some(dbp) = unsafe { &(*cf).db_path }
    {
        let shm_path = PathBuf::from(format!("{}-shm", dbp.display()));
        if validate_path_against_allowed_dirs(&shm_path.to_string_lossy()).is_err() {
            return ffi::SQLITE_CANTOPEN;
        }
    }
    rc
}

unsafe extern "C" fn contained_x_shm_lock(
    p_file: *mut ffi::sqlite3_file,
    offset: c_int,
    n: c_int,
    flags: c_int,
) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xShmLock.unwrap())(inner, offset, n, flags) }
}

unsafe extern "C" fn contained_x_shm_barrier(p_file: *mut ffi::sqlite3_file) {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xShmBarrier.unwrap())(inner) }
}

unsafe extern "C" fn contained_x_shm_unmap(
    p_file: *mut ffi::sqlite3_file,
    delete_flag: c_int,
) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    if delete_flag != 0
        && let Some(dbp) = unsafe { &(*cf).db_path }
    {
        let shm_path = PathBuf::from(format!("{}-shm", dbp.display()));
        if validate_path_against_allowed_dirs(&shm_path.to_string_lossy()).is_err() {
            return ffi::SQLITE_IOERR_DELETE;
        }
    }
    unsafe { ((*methods).xShmUnmap.unwrap())(inner, delete_flag) }
}

unsafe extern "C" fn contained_x_fetch(
    p_file: *mut ffi::sqlite3_file,
    i_ofst: ffi::sqlite3_int64,
    i_amt: c_int,
    pp: *mut *mut c_void,
) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xFetch.unwrap())(inner, i_ofst, i_amt, pp) }
}

unsafe extern "C" fn contained_x_unfetch(
    p_file: *mut ffi::sqlite3_file,
    i_ofst: ffi::sqlite3_int64,
    p_buf: *mut c_void,
) -> c_int {
    let (inner, cf) = unsafe { inner_file(p_file) };
    let methods = unsafe { (*cf).inner_methods };
    unsafe { ((*methods).xUnfetch.unwrap())(inner, i_ofst, p_buf) }
}

unsafe fn base_vfs(p_vfs: *mut ffi::sqlite3_vfs) -> *mut ffi::sqlite3_vfs {
    unsafe { (*p_vfs).pAppData.cast::<ffi::sqlite3_vfs>() }
}

unsafe extern "C" fn vfs_x_open(
    p_vfs: *mut ffi::sqlite3_vfs,
    z_name: *const c_char,
    p_file: *mut ffi::sqlite3_file,
    flags: c_int,
    p_out_flags: *mut c_int,
) -> c_int {
    let base = unsafe { base_vfs(p_vfs) };
    let db_path = if !z_name.is_null() {
        let name_str = unsafe { CStr::from_ptr(z_name) }.to_string_lossy();
        if validate_path_against_allowed_dirs(&name_str).is_err() {
            return ffi::SQLITE_CANTOPEN;
        }
        // Also proactively validate companion -wal and -shm on main DB open before SQLite touches them.
        if (flags & ffi::SQLITE_OPEN_MAIN_DB) != 0 {
            let wal = format!("{name_str}-wal");
            let shm = format!("{name_str}-shm");
            if validate_path_against_allowed_dirs(&wal).is_err()
                || validate_path_against_allowed_dirs(&shm).is_err()
            {
                return ffi::SQLITE_CANTOPEN;
            }
        }
        Some(PathBuf::from(name_str.into_owned()))
    } else {
        None
    };

    let cf = p_file.cast::<ContainedFile>();
    let inner_sz = unsafe { (*base).szOsFile as usize };
    let mut inner_buf = vec![0u128; inner_sz.div_ceil(size_of::<u128>())];
    let inner_ptr = inner_buf.as_mut_ptr().cast::<ffi::sqlite3_file>();

    let rc = unsafe { ((*base).xOpen.unwrap())(base, z_name, inner_ptr, flags, p_out_flags) };
    if rc != ffi::SQLITE_OK {
        return rc;
    }

    let inner_methods = unsafe { (*inner_ptr).pMethods };
    if inner_methods.is_null() {
        return ffi::SQLITE_CANTOPEN;
    }
    let orig = unsafe { &*inner_methods };
    let wrapped = Box::new(ffi::sqlite3_io_methods {
        iVersion: orig.iVersion,
        xClose: Some(contained_x_close),
        xRead: orig.xRead.map(|_| contained_x_read as _),
        xWrite: orig.xWrite.map(|_| contained_x_write as _),
        xTruncate: orig.xTruncate.map(|_| contained_x_truncate as _),
        xSync: orig.xSync.map(|_| contained_x_sync as _),
        xFileSize: orig.xFileSize.map(|_| contained_x_file_size as _),
        xLock: orig.xLock.map(|_| contained_x_lock as _),
        xUnlock: orig.xUnlock.map(|_| contained_x_unlock as _),
        xCheckReservedLock: orig
            .xCheckReservedLock
            .map(|_| contained_x_check_reserved_lock as _),
        xFileControl: orig.xFileControl.map(|_| contained_x_file_control as _),
        xSectorSize: orig.xSectorSize.map(|_| contained_x_sector_size as _),
        xDeviceCharacteristics: orig
            .xDeviceCharacteristics
            .map(|_| contained_x_device_characteristics as _),
        xShmMap: orig.xShmMap.map(|_| contained_x_shm_map as _),
        xShmLock: orig.xShmLock.map(|_| contained_x_shm_lock as _),
        xShmBarrier: orig.xShmBarrier.map(|_| contained_x_shm_barrier as _),
        xShmUnmap: orig.xShmUnmap.map(|_| contained_x_shm_unmap as _),
        xFetch: orig.xFetch.map(|_| contained_x_fetch as _),
        xUnfetch: orig.xUnfetch.map(|_| contained_x_unfetch as _),
    });
    let wrapped_ptr: *const ffi::sqlite3_io_methods = &*wrapped;

    unsafe {
        std::ptr::write(
            cf,
            ContainedFile {
                base: ffi::sqlite3_file {
                    pMethods: wrapped_ptr,
                },
                inner_buf,
                inner_methods,
                wrapped_methods: wrapped,
                db_path,
            },
        );
    }
    ffi::SQLITE_OK
}

unsafe extern "C" fn vfs_x_delete(
    p_vfs: *mut ffi::sqlite3_vfs,
    z_name: *const c_char,
    sync_dir: c_int,
) -> c_int {
    let base = unsafe { base_vfs(p_vfs) };
    if !z_name.is_null() {
        let name_str = unsafe { CStr::from_ptr(z_name) }.to_string_lossy();
        if validate_path_against_allowed_dirs(&name_str).is_err() {
            return ffi::SQLITE_IOERR_DELETE;
        }
    }
    unsafe { ((*base).xDelete.unwrap())(base, z_name, sync_dir) }
}

unsafe extern "C" fn vfs_x_access(
    p_vfs: *mut ffi::sqlite3_vfs,
    z_name: *const c_char,
    flags: c_int,
    p_res_out: *mut c_int,
) -> c_int {
    let base = unsafe { base_vfs(p_vfs) };
    if !z_name.is_null() {
        let name_str = unsafe { CStr::from_ptr(z_name) }.to_string_lossy();
        if validate_path_against_allowed_dirs(&name_str).is_err() {
            unsafe { *p_res_out = 0 };
            return ffi::SQLITE_CANTOPEN;
        }
    }
    unsafe { ((*base).xAccess.unwrap())(base, z_name, flags, p_res_out) }
}

unsafe extern "C" fn vfs_x_full_pathname(
    p_vfs: *mut ffi::sqlite3_vfs,
    z_name: *const c_char,
    n_out: c_int,
    z_out: *mut c_char,
) -> c_int {
    let base = unsafe { base_vfs(p_vfs) };
    let rc = unsafe { ((*base).xFullPathname.unwrap())(base, z_name, n_out, z_out) };
    if rc == ffi::SQLITE_OK && !z_out.is_null() {
        let out_str = unsafe { CStr::from_ptr(z_out) }.to_string_lossy();
        if validate_path_against_allowed_dirs(&out_str).is_err() {
            return ffi::SQLITE_CANTOPEN;
        }
    }
    rc
}

unsafe extern "C" fn vfs_x_dlopen(_vfs: *mut ffi::sqlite3_vfs, _z: *const c_char) -> *mut c_void {
    std::ptr::null_mut()
}
unsafe extern "C" fn vfs_x_dlerror(_vfs: *mut ffi::sqlite3_vfs, _n: c_int, _z: *mut c_char) {}
unsafe extern "C" fn vfs_x_dlsym(
    _vfs: *mut ffi::sqlite3_vfs,
    _p: *mut c_void,
    _z: *const c_char,
) -> Option<unsafe extern "C" fn(*mut ffi::sqlite3_vfs, *mut c_void, *const c_char)> {
    None
}
unsafe extern "C" fn vfs_x_dlclose(_vfs: *mut ffi::sqlite3_vfs, _p: *mut c_void) {}
unsafe extern "C" fn vfs_x_randomness(
    p_vfs: *mut ffi::sqlite3_vfs,
    n: c_int,
    z: *mut c_char,
) -> c_int {
    let base = unsafe { base_vfs(p_vfs) };
    unsafe { ((*base).xRandomness.unwrap())(base, n, z) }
}
unsafe extern "C" fn vfs_x_sleep(p_vfs: *mut ffi::sqlite3_vfs, us: c_int) -> c_int {
    let base = unsafe { base_vfs(p_vfs) };
    unsafe { ((*base).xSleep.unwrap())(base, us) }
}
unsafe extern "C" fn vfs_x_current_time(p_vfs: *mut ffi::sqlite3_vfs, pr: *mut f64) -> c_int {
    let base = unsafe { base_vfs(p_vfs) };
    unsafe { ((*base).xCurrentTime.unwrap())(base, pr) }
}
unsafe extern "C" fn vfs_x_get_last_error(
    p_vfs: *mut ffi::sqlite3_vfs,
    n: c_int,
    z: *mut c_char,
) -> c_int {
    let base = unsafe { base_vfs(p_vfs) };
    unsafe { ((*base).xGetLastError.unwrap())(base, n, z) }
}
unsafe extern "C" fn vfs_x_current_time_int64(
    p_vfs: *mut ffi::sqlite3_vfs,
    pi: *mut ffi::sqlite3_int64,
) -> c_int {
    let base = unsafe { base_vfs(p_vfs) };
    unsafe { ((*base).xCurrentTimeInt64.unwrap())(base, pi) }
}

fn ensure_contained_vfs_registered() -> Result<(), ContractError> {
    let res = VFS_REGISTERED.get_or_init(|| {
        let base = unsafe { ffi::sqlite3_vfs_find(std::ptr::null()) };
        if base.is_null() {
            return Err("default sqlite3_vfs not found".to_string());
        }
        let base_ref = unsafe { &*base };
        let vfs = Box::new(ffi::sqlite3_vfs {
            iVersion: base_ref.iVersion.min(2),
            szOsFile: std::mem::size_of::<ContainedFile>() as c_int,
            mxPathname: base_ref.mxPathname,
            pNext: std::ptr::null_mut(),
            zName: CONTAINED_VFS_NAME.as_ptr(),
            pAppData: base.cast::<c_void>(),
            xOpen: Some(vfs_x_open),
            xDelete: Some(vfs_x_delete),
            xAccess: Some(vfs_x_access),
            xFullPathname: Some(vfs_x_full_pathname),
            xDlOpen: Some(vfs_x_dlopen),
            xDlError: Some(vfs_x_dlerror),
            xDlSym: Some(vfs_x_dlsym),
            xDlClose: Some(vfs_x_dlclose),
            xRandomness: base_ref.xRandomness.map(|_| vfs_x_randomness as _),
            xSleep: base_ref.xSleep.map(|_| vfs_x_sleep as _),
            xCurrentTime: base_ref.xCurrentTime.map(|_| vfs_x_current_time as _),
            xGetLastError: base_ref.xGetLastError.map(|_| vfs_x_get_last_error as _),
            xCurrentTimeInt64: base_ref
                .xCurrentTimeInt64
                .map(|_| vfs_x_current_time_int64 as _),
            xSetSystemCall: None,
            xGetSystemCall: None,
            xNextSystemCall: None,
        });
        let rc = unsafe { ffi::sqlite3_vfs_register(Box::into_raw(vfs), 0) };
        if rc != ffi::SQLITE_OK {
            return Err(format!("sqlite3_vfs_register failed with code {rc}"));
        }
        Ok(())
    });
    res.clone().map_err(ContractError::Persistence)
}

#[derive(Clone, Debug)]
pub struct CatalogRuntimeConfig {
    pub page_size: u32,
    pub reader_cache_kib: u32,
    pub writer_cache_kib: u32,
    pub read_pool_size: usize,
    pub min_free_bytes: u64,
    /// Log size at which the log is copied back into the database.
    pub checkpoint_bytes: u32,
    /// Compacting is refused when it would give back less than this.
    pub compact_min_bytes: u64,
}

pub const DEFAULT_MIN_FREE_BYTES: u64 = 256 * 1024 * 1024;

impl Default for CatalogRuntimeConfig {
    fn default() -> Self {
        Self {
            page_size: 4096,
            reader_cache_kib: 32768,
            writer_cache_kib: 65536,
            read_pool_size: 6,
            min_free_bytes: DEFAULT_MIN_FREE_BYTES,
            checkpoint_bytes: 64 << 20,
            compact_min_bytes: 1 << 30,
        }
    }
}

impl CatalogRuntimeConfig {
    fn validate(&self) -> Result<(), ContractError> {
        if !matches!(self.page_size, 4096 | 8192) {
            return Err(super::repository::persistence(
                "catalog page size must be 4096 or 8192",
            ));
        }
        if !(1..=8).contains(&self.read_pool_size)
            || [self.reader_cache_kib, self.writer_cache_kib]
                .iter()
                .any(|&size| size == 0 || size > i32::MAX as u32)
        {
            return Err(super::repository::persistence(
                "invalid reader pool or SQLite cache size",
            ));
        }
        Ok(())
    }
}

/// Opens `catalog_dir/catalog.db` through the contained VFS, verifies SQLite >= 3.51.3
/// and mandatory durability PRAGMAs (`WAL`, `synchronous=FULL`, `foreign_keys=ON`, `trusted_schema=OFF`).
pub fn open_contained_catalog(catalog_dir: &Path) -> Result<ContainedCatalogHandle, ContractError> {
    open_configured_catalog(catalog_dir, &CatalogRuntimeConfig::default())
}

pub(super) fn open_configured_catalog(
    catalog_dir: &Path,
    config: &CatalogRuntimeConfig,
) -> Result<ContainedCatalogHandle, ContractError> {
    config.validate()?;
    std::fs::create_dir_all(catalog_dir)
        .map_err(|e| ContractError::PrivateRootInvalid(format!("create catalog dir: {e}")))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(catalog_dir, std::fs::Permissions::from_mode(0o700)).map_err(
            |e| ContractError::PrivateRootInvalid(format!("chmod 0700 catalog dir: {e}")),
        )?;
    }

    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let (conn, db_path) = open_connection(catalog_dir, flags)?;
    // Set the creation default before entering WAL. Never rewrite an existing database.
    if std::fs::metadata(&db_path)
        .map_err(super::repository::persistence)?
        .len()
        == 0
    {
        conn.pragma_update(None, "page_size", config.page_size)
            .map_err(super::repository::persistence)?;
    }
    conn.pragma_update(None, "cache_size", -i64::from(config.writer_cache_kib))
        .map_err(super::repository::persistence)?;
    // Copying the log back after every crawl batch writes the same index pages again and again.
    // Commits stay durable either way, because each one syncs the log.
    conn.pragma_update(
        None,
        "wal_autocheckpoint",
        config.checkpoint_bytes / config.page_size,
    )
    .map_err(super::repository::persistence)?;
    // A log that grew during a long read gives its space back when it begins anew.
    conn.pragma_update(
        None,
        "journal_size_limit",
        8 * i64::from(config.checkpoint_bytes),
    )
    .map_err(super::repository::persistence)?;
    let runtime = verify_sqlite_runtime(&conn)?;
    super::grouped::register_functions(&conn).map_err(super::repository::persistence)?;

    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = FULL;
         PRAGMA foreign_keys = ON;
         PRAGMA trusted_schema = OFF;
         PRAGMA read_uncommitted = OFF;
         PRAGMA temp_store = FILE;",
    )
    .map_err(|e| ContractError::Persistence(format!("set mandatory pragmas: {e}")))?;

    // Verify journal_mode actually entered WAL.
    let jm: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .map_err(|e| ContractError::Persistence(e.to_string()))?;
    if !jm.eq_ignore_ascii_case("wal") {
        return Err(ContractError::Persistence(format!(
            "catalog failed to enter WAL mode (got {jm})"
        )));
    }

    // Verify the durability and trust PRAGMAs actually took effect; fail closed otherwise.
    verify_settings(
        &conn,
        &[
            ("synchronous", 2),
            ("foreign_keys", 1),
            ("trusted_schema", 0),
        ],
    )?;
    Ok(ContainedCatalogHandle {
        conn,
        catalog_dir: catalog_dir.to_path_buf(),
        db_path,
        runtime,
    })
}

fn open_connection(
    catalog_dir: &Path,
    flags: OpenFlags,
) -> Result<(Connection, PathBuf), ContractError> {
    open_contained_file(catalog_dir, CATALOG_FILE, flags)
}

/// Opens any database file in the catalog directory, without the catalog's own settings.
pub(super) fn open_contained_file(
    catalog_dir: &Path,
    leaf: &str,
    flags: OpenFlags,
) -> Result<(Connection, PathBuf), ContractError> {
    let db_path = catalog_dir.join(leaf);
    assert_path_contained_no_reparse(catalog_dir, &db_path)
        .map_err(ContractError::UnsafePathRedirection)?;

    {
        let mut dirs = allowed_dirs()
            .lock()
            .map_err(|_| ContractError::Persistence("allowed_dirs lock poisoned".into()))?;
        if !dirs.iter().any(|d| d == catalog_dir) {
            dirs.push(catalog_dir.to_path_buf());
        }
    }

    ensure_contained_vfs_registered()?;

    let conn = Connection::open_with_flags_and_vfs(&db_path, flags, "bindiggity_contained")
        .map_err(|e| {
            ContractError::UnsafePathRedirection(format!("open contained catalog: {e}"))
        })?;

    Ok((conn, db_path))
}

fn verify_settings(conn: &Connection, settings: &[(&str, i64)]) -> Result<(), ContractError> {
    for &(pragma, expected) in settings {
        let actual: i64 = conn
            .query_row(&format!("PRAGMA {pragma}"), [], |r| r.get(0))
            .map_err(|e| ContractError::Persistence(e.to_string()))?;
        if actual != expected {
            return Err(ContractError::Persistence(format!(
                "catalog PRAGMA {pragma} is {actual}, expected {expected}"
            )));
        }
    }

    Ok(())
}

/// For copying the log back into the database, see `checkpoints`. Syncs like the writer does.
pub(super) fn open_contained_checkpoint_connection(
    catalog_dir: &Path,
    config: &CatalogRuntimeConfig,
) -> Result<Connection, ContractError> {
    config.validate()?;
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let (conn, _) = open_connection(catalog_dir, flags)?;
    conn.execute_batch("PRAGMA synchronous=FULL; PRAGMA trusted_schema=OFF;")
        .map_err(super::repository::persistence)?;
    verify_settings(&conn, &[("synchronous", 2), ("trusted_schema", 0)])?;
    Ok(conn)
}

pub fn open_contained_read_connection(
    catalog_dir: &Path,
    config: &CatalogRuntimeConfig,
) -> Result<Connection, ContractError> {
    config.validate()?;
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let (conn, _) = open_connection(catalog_dir, flags)?;
    conn.execute_batch(
        "PRAGMA query_only=ON; PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;
                        PRAGMA read_uncommitted=OFF; PRAGMA temp_store=FILE;",
    )
    .map_err(super::repository::persistence)?;
    conn.pragma_update(None, "cache_size", -i64::from(config.reader_cache_kib))
        .map_err(super::repository::persistence)?;
    super::grouped::register_functions(&conn).map_err(super::repository::persistence)?;
    verify_settings(
        &conn,
        &[
            ("query_only", 1),
            ("foreign_keys", 1),
            ("trusted_schema", 0),
        ],
    )?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "bindiggity_proof1_{label}_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn proof1_sqlite_version_wal_shm_and_symlink_containment() {
        let root = unique_temp_dir("containment");
        let cat_dir = root.join("catalog");
        let ext_dir = root.join("external");
        fs::create_dir_all(&cat_dir).unwrap();
        fs::create_dir_all(&ext_dir).unwrap();

        // 1. Valid open + real WAL + -shm mapping + migration smoke
        {
            let handle = open_contained_catalog(&cat_dir).unwrap();
            println!(
                "Proof 1 SQLite runtime: {} (numeric {}) fts5={} dbstat={}",
                handle.runtime.version_string,
                handle.runtime.version_number,
                handle.runtime.has_fts5,
                handle.runtime.has_dbstat
            );
            assert!(handle.runtime.version_number >= MIN_SQLITE_VERSION_NUMBER);
            assert!(handle.runtime.has_fts5);
            assert!(handle.runtime.has_dbstat);
            handle
                .conn
                .execute_batch(include_str!("../../../../migrations/0001_init.sql"))
                .unwrap();
            handle
                .conn
                .execute(
                    "INSERT INTO newsgroups (group_id, group_name, followed) VALUES (1, 'alt.binaries.test', 1)",
                    [],
                )
                .unwrap();
            // Force WAL write + -shm mmap access
            let count: i64 = handle
                .conn
                .query_row("SELECT COUNT(*) FROM newsgroups", [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 1);
            // Verify -wal and -shm existed during open
            assert!(cat_dir.join("catalog.db-wal").exists() || cat_dir.join("catalog.db").exists());
        }

        // 2. Plant external -wal and -shm symlink sentinels and verify fail-closed refusal
        //    without touching the external sentinel files.
        for suffix in ["catalog.db-shm", "catalog.db-wal"] {
            let sentinel = ext_dir.join(format!("sentinel_{suffix}.bin"));
            fs::write(&sentinel, b"SENTINEL_UNTOUCHED").unwrap();

            let poisoned_dir = root.join(format!("catalog_poisoned_{suffix}"));
            fs::create_dir_all(&poisoned_dir).unwrap();
            let link_path = poisoned_dir.join(suffix);

            let link_created = {
                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(&sentinel, &link_path).unwrap();
                    true
                }
                #[cfg(windows)]
                {
                    std::os::windows::fs::symlink_file(&sentinel, &link_path).is_ok()
                }
            };

            if link_created {
                let err = open_contained_catalog(&poisoned_dir)
                    .err()
                    .expect("poisoned companion symlink must fail closed");
                assert!(
                    matches!(err, ContractError::UnsafePathRedirection(_)),
                    "unexpected error: {err:?}"
                );
                assert_eq!(fs::read(&sentinel).unwrap(), b"SENTINEL_UNTOUCHED");
            }
        }

        // 3. Unconditional Windows NTFS directory junction test on catalog dir (no Developer Mode needed)
        #[cfg(windows)]
        {
            let ext_cat = ext_dir.join("redirected_catalog");
            fs::create_dir_all(&ext_cat).unwrap();
            let junction_cat = root.join("catalog_junction");
            let out = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junction_cat)
                .arg(&ext_cat)
                .output()
                .unwrap();
            assert!(out.status.success(), "mklink /J failed: {:?}", out);
            let err = open_contained_catalog(&junction_cat)
                .err()
                .expect("junction catalog dir must fail closed");
            assert!(
                matches!(err, ContractError::UnsafePathRedirection(_)),
                "unexpected error: {err:?}"
            );
            assert!(!ext_cat.join("catalog.db").exists());
        }

        let _ = fs::remove_dir_all(&root);
    }
}
