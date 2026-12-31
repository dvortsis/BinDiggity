use super::Worker;
use std::{
    ffi::{OsStr, c_void},
    io::{self, PipeReader},
    mem::{size_of, size_of_val, zeroed},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{
        CopySid, FreeSid, GetLengthSid, GetTokenInformation,
        Isolation::{CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName},
        SECURITY_CAPABILITIES, TOKEN_QUERY, TokenIsAppContainer,
    },
    System::{JobObjects::*, Threading::*},
};

pub(crate) struct Process {
    job: OwnedHandle,
    handle: OwnedHandle,
    #[cfg(test)]
    pub pid: u32,
}
impl Drop for Process {
    fn drop(&mut self) {
        // KILL_ON_JOB_CLOSE also applies when the broker dies without running destructors.
        unsafe {
            TerminateJobObject(self.job.as_raw_handle(), 1);
            WaitForSingleObject(self.handle.as_raw_handle(), 5000);
        }
    }
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

struct Sid(*mut c_void);
impl Drop for Sid {
    fn drop(&mut self) {
        unsafe {
            // SAFETY: this guard uniquely owns the SID allocated by Win32.
            FreeSid(self.0);
        }
    }
}
static PROFILE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// Serializes the inheritable-handle window so concurrent spawns never inherit each other's pipes.
static SPAWN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Errors seen while the same profile is still being registered: the registry
/// key was deleted, "unexpected", ERROR_BAD_ENVIRONMENT and ERROR_PATH_NOT_FOUND.
fn is_transient_profile_race(hr: i32) -> bool {
    [0x8007_03FA_u32, 0x8000_FFFF, 0x8007_000A, 0x8007_0003].contains(&(hr as u32))
}

/// Held while this process reads or registers the AppContainer profile.
/// `PROFILE_LOCK` only covers threads; the profile belongs to the whole user
/// session, so two brokers starting together need a named mutex.
struct ProfileMutex(OwnedHandle);
impl ProfileMutex {
    fn acquire() -> io::Result<Self> {
        let name = wide(OsStr::new("Local\\BinDiggity.MediaWorker.Profile"));
        unsafe {
            let raw = CreateMutexW(null(), 0, name.as_ptr());
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            let handle = OwnedHandle::from_raw_handle(raw);
            // An abandoned mutex is still acquired: its owner died, and
            // registering the profile again is harmless.
            match WaitForSingleObject(raw, 10_000) {
                WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(handle)),
                WAIT_FAILED => Err(io::Error::last_os_error()),
                _ => Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "AppContainer profile is locked by another process",
                )),
            }
        }
    }
}
impl Drop for ProfileMutex {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0.as_raw_handle());
        }
    }
}

// DWORD storage keeps the binary SID aligned without sharing a raw pointer.
struct OwnedSid(Vec<u32>);
static PROFILE: std::sync::OnceLock<OwnedSid> = std::sync::OnceLock::new();
fn profile() -> io::Result<&'static OwnedSid> {
    if let Some(sid) = PROFILE.get() {
        return Ok(sid);
    }

    let _guard = PROFILE_LOCK
        .lock()
        .map_err(|_| io::Error::other("profile lock poisoned"))?;
    if let Some(sid) = PROFILE.get() {
        return Ok(sid);
    }
    let _shared = ProfileMutex::acquire()?;
    let raw = register_profile()?;
    if raw.0.is_null() {
        return Err(io::Error::other("missing AppContainer SID"));
    }
    // SAFETY: raw owns a valid SID until after CopySid finishes. The rounded-up
    // allocation has at least len writable bytes and never moves after publication.
    let owned = unsafe {
        let len = GetLengthSid(raw.0);
        let mut bytes = vec![0u32; (len as usize).div_ceil(4)];
        check(CopySid(len, bytes.as_mut_ptr().cast(), raw.0))?;
        OwnedSid(bytes)
    };
    Ok(PROFILE.get_or_init(|| owned))
}

fn register_profile() -> io::Result<Sid> {
    let name = wide(OsStr::new("BinDiggity.MediaWorker"));
    for attempt in 0..8 {
        let mut sid = null_mut();
        // SAFETY: name is NUL terminated, no capabilities are requested, and all
        // successful SID outputs are freed here or transferred to the Sid guard.
        unsafe {
            let hr = DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid);
            if hr >= 0 && !sid.is_null() {
                // Ensure profile directory exists; ignore already-exists race.
                let mut created_sid = null_mut();
                let chr = CreateAppContainerProfile(
                    name.as_ptr(),
                    name.as_ptr(),
                    name.as_ptr(),
                    null(),
                    0,
                    &mut created_sid,
                );
                if !created_sid.is_null() {
                    FreeSid(created_sid);
                }
                if chr >= 0 || chr == 0x8007_00B7_u32 as i32 {
                    return Ok(Sid(sid));
                }
                FreeSid(sid);
                if is_transient_profile_race(chr) && attempt < 7 {
                    thread::sleep(Duration::from_millis(15 << attempt));
                    continue;
                }
                return Err(io::Error::from_raw_os_error(chr));
            }
            let hr = CreateAppContainerProfile(
                name.as_ptr(),
                name.as_ptr(),
                name.as_ptr(),
                null(),
                0,
                &mut sid,
            );
            if hr == 0x8007_00B7_u32 as i32 {
                let dhr = DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid);
                if dhr < 0 {
                    if is_transient_profile_race(dhr) && attempt < 7 {
                        thread::sleep(Duration::from_millis(15 << attempt));
                        continue;
                    }
                    return Err(io::Error::from_raw_os_error(dhr));
                }
                return Ok(Sid(sid));
            } else if hr < 0 {
                if is_transient_profile_race(hr) && attempt < 7 {
                    thread::sleep(Duration::from_millis(15 << attempt));
                    continue;
                }
                return Err(io::Error::from_raw_os_error(hr));
            }
            return Ok(Sid(sid));
        }
    }
    Err(io::Error::other("exhausted AppContainer profile retries"))
}

/// What one confined process may use.
pub(crate) struct Limits {
    pub cpu_seconds: u64,
    pub memory_bytes: usize,
}

const DECODE: Limits = Limits {
    cpu_seconds: 15,
    memory_bytes: 640 * 1024 * 1024,
};

fn job(allowed: Limits) -> io::Result<OwnedHandle> {
    unsafe {
        // NULL SECURITY_ATTRIBUTES produces a non-inheritable, unnamed job.
        let raw = CreateJobObjectW(null(), null());
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let handle = OwnedHandle::from_raw_handle(raw);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_PROCESS_TIME;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.BasicLimitInformation.PerProcessUserTimeLimit =
            (allowed.cpu_seconds * 10_000_000) as i64;
        limits.ProcessMemoryLimit = allowed.memory_bytes;
        check(SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        ))?;
        Ok(handle)
    }
}

struct Attributes(Vec<usize>);
impl Attributes {
    fn new() -> io::Result<Self> {
        let mut bytes = 0;
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 3, 0, &mut bytes);
        }
        if bytes == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        unsafe {
            check(InitializeProcThreadAttributeList(
                storage.as_mut_ptr().cast(),
                3,
                0,
                &mut bytes,
            ))?;
        }
        Ok(Self(storage))
    }
    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }
    // All pointed-to data must remain alive until the list is destroyed.
    unsafe fn add<T>(&mut self, key: u32, value: &T) -> io::Result<()> {
        unsafe {
            check(UpdateProcThreadAttribute(
                self.ptr(),
                0,
                key as usize,
                (value as *const T).cast(),
                size_of::<T>(),
                null_mut(),
                null(),
            ))
        }
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe {
            DeleteProcThreadAttributeList(self.ptr());
        }
    }
}

/// Asked from outside, because the program in the process may not check its own confinement.
fn check_confined(process: &OwnedHandle, job: &OwnedHandle) -> io::Result<()> {
    // SAFETY: both handles are open, and the out parameters have the indicated sizes.
    unsafe {
        let mut in_job = 0;
        check(IsProcessInJob(
            process.as_raw_handle(),
            job.as_raw_handle(),
            &mut in_job,
        ))?;
        let mut token = null_mut();
        check(OpenProcessToken(
            process.as_raw_handle(),
            TOKEN_QUERY,
            &mut token,
        ))?;
        let token = OwnedHandle::from_raw_handle(token);
        let (mut app_container, mut size) = (0u32, 0);
        check(GetTokenInformation(
            token.as_raw_handle(),
            TokenIsAppContainer,
            (&mut app_container as *mut u32).cast(),
            size_of::<u32>() as u32,
            &mut size,
        ))?;
        if in_job == 0 || app_container != 1 {
            return Err(io::Error::other("the process is not confined"));
        }
    }
    Ok(())
}

/// The environment of a confined process: only what Windows itself needs, so that no variable
/// changes what a tool does. Windows refuses to start an AppContainer process without the
/// folders, and points them at the container's own.
fn environment() -> Vec<u16> {
    let mut block = Vec::new();
    for name in ["LOCALAPPDATA", "SystemDrive", "SystemRoot", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(name) {
            block.extend(name.encode_utf16());
            block.extend("=".encode_utf16());
            block.extend(wide(&value));
        }
    }
    // An empty block needs both terminators as well.
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// Starts a program with no access to files, the network or other processes, beyond its
/// standard handles. `suspended` runs before its first instruction.
pub(crate) fn start_confined(
    executable: &Path,
    command_line: &str,
    stdin: OwnedHandle,
    limits: Limits,
    suspended: impl FnOnce(u32) -> io::Result<()>,
) -> io::Result<(Process, PipeReader)> {
    // lpApplicationName explicitly identifies the trusted image. argv[0] is a fixed display name.
    let exe = wide(executable.as_os_str());
    let mut command = wide(OsStr::new(command_line));
    let environment = environment();
    let sid = profile()?;
    let caps = SECURITY_CAPABILITIES {
        // SECURITY_CAPABILITIES is input-only. PROFILE lives for the process lifetime.
        AppContainerSid: sid.0.as_ptr().cast_mut().cast(),
        Capabilities: null_mut(),
        CapabilityCount: 0,
        Reserved: 0,
    };
    let job = job(limits)?;
    let jobs = [job.as_raw_handle()];
    let (output, stdout) = io::pipe()?;
    let (_errors, stderr) = io::pipe()?;
    let handles = [
        stdin.as_raw_handle(),
        stdout.as_raw_handle(),
        stderr.as_raw_handle(),
    ];
    let spawn_guard = SPAWN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        for h in handles {
            check(SetHandleInformation(
                h,
                HANDLE_FLAG_INHERIT,
                HANDLE_FLAG_INHERIT,
            ))?;
        }
        let mut attrs = Attributes::new()?;
        attrs.add(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &caps)?;
        attrs.add(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)?;
        attrs.add(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
        let mut startup: STARTUPINFOEXW = zeroed();
        startup.StartupInfo.cb = size_of_val(&startup) as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = handles[0];
        startup.StartupInfo.hStdOutput = handles[1];
        startup.StartupInfo.hStdError = handles[2];
        startup.lpAttributeList = attrs.ptr();
        let mut info: PROCESS_INFORMATION = zeroed();
        check(CreateProcessW(
            exe.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_SUSPENDED
                | EXTENDED_STARTUPINFO_PRESENT
                | CREATE_NO_WINDOW
                | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            null(),
            &startup.StartupInfo,
            &mut info,
        ))?;
        // Close the child ends while still serialized so no later spawn can inherit them.
        drop(stdin);
        drop(stdout);
        drop(stderr);
        drop(spawn_guard);
        let process = Process {
            job,
            handle: OwnedHandle::from_raw_handle(info.hProcess),
            #[cfg(test)]
            pid: info.dwProcessId,
        };
        let thread = OwnedHandle::from_raw_handle(info.hThread);
        check_confined(&process.handle, &process.job)?;
        suspended(info.dwProcessId)?;
        if ResumeThread(thread.as_raw_handle()) == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        Ok((process, output))
    }
}

pub(super) struct Launcher(PathBuf);
impl Launcher {
    pub(super) fn new(executable: PathBuf) -> io::Result<Self> {
        Ok(Self(executable))
    }

    pub(super) fn spawn(&self, self_test: bool) -> io::Result<Worker> {
        self.start(self_test, |_| Ok(()))
    }

    pub(super) fn start(
        &self,
        self_test: bool,
        suspended: impl FnOnce(u32) -> io::Result<()>,
    ) -> io::Result<Worker> {
        let command = if self_test {
            "worker --require-sandbox --self-test"
        } else {
            "worker --require-sandbox"
        };
        let (stdin, input) = io::pipe()?;
        let (process, output) = start_confined(&self.0, command, stdin.into(), DECODE, suspended)?;
        Ok(Worker {
            ready: false,
            process,
            input: Box::new(input),
            output: Box::new(output),
        })
    }
}

#[cfg(test)]
#[test]
fn profile_reuses_owned_sid() {
    assert!(std::ptr::eq(profile().unwrap(), profile().unwrap()));
}
