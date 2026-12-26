use std::{
    io,
    mem::size_of,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::{Path, PathBuf},
};

fn checked(value: libc::c_long) -> io::Result<libc::c_long> {
    if value < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(value)
    }
}

/// What one job may use.
pub struct Limits {
    address_space: u64,
    cpu_seconds: u64,
    open_files: u64,
}

pub const DECODE: Limits = Limits {
    address_space: 640 * 1024 * 1024,
    cpu_seconds: 15,
    open_files: 16,
};

pub fn tool(cpu_seconds: u64) -> Limits {
    Limits {
        address_space: bindiggity_video_job::MEMORY_BYTES,
        cpu_seconds,
        open_files: 32,
    }
}

pub fn lockdown(parent: libc::pid_t, limits: &Limits, tool: Option<&Path>) -> io::Result<()> {
    // SAFETY: scalar prctl arguments. Check the parent immediately after arming the signal.
    unsafe {
        checked(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0).into())?;
        if libc::getppid() != parent {
            libc::_exit(1);
        }
        checked(libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32))?;
    }
    for (resource, limit) in [
        (libc::RLIMIT_AS, limits.address_space),
        (libc::RLIMIT_CPU, limits.cpu_seconds),
        (libc::RLIMIT_FSIZE, 0),
        (libc::RLIMIT_NOFILE, limits.open_files),
    ] {
        let mut cap = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: cap is valid for the duration of both calls.
        unsafe {
            checked(libc::getrlimit(resource, &mut cap).into())?;
            let limit = limit.min(cap.rlim_cur).min(cap.rlim_max);
            cap = libc::rlimit {
                rlim_cur: limit,
                rlim_max: limit,
            };
            checked(libc::setrlimit(resource, &cap).into())?;
        }
    }
    // SAFETY: scalar prctl arguments.
    unsafe {
        checked(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0).into())?;
    }
    landlock(tool)?;
    seccomp(tool.is_some())
}

const EXECUTE: u64 = 1;
const READ_FILE: u64 = 1 << 2;

/// Lets the process read, and when asked execute, one file or everything below one directory.
fn allow(ruleset: &OwnedFd, target: i32, access: u64) -> io::Result<()> {
    #[repr(C, packed)]
    struct PathBeneath {
        allowed_access: u64,
        parent_fd: i32,
    }
    let rule = PathBeneath {
        allowed_access: access,
        parent_fd: target,
    };
    // SAFETY: rule matches landlock_path_beneath_attr and outlives the call.
    unsafe {
        checked(libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset.as_raw_fd(),
            1u32,
            &rule,
            0u32,
        ))?;
    }
    Ok(())
}

fn allow_path(ruleset: &OwnedFd, path: &Path, access: u64) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let target = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH)
        .open(path)?;
    allow(ruleset, target.as_raw_fd(), access)
}

/// The program loader that a dynamically linked executable names, if it has one.
fn loader(executable: &Path) -> io::Result<Option<PathBuf>> {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::ffi::OsStringExt;
    let mut file = std::fs::File::open(executable)?;
    let mut header = [0u8; 64];
    file.read_exact(&mut header)?;
    if header[..6] != *b"\x7fELF\x02\x01" {
        return Err(io::Error::other("not a 64-bit Linux executable"));
    }
    let word = |bytes: &[u8]| u64::from_le_bytes(bytes.try_into().expect("eight bytes"));
    let table = word(&header[32..40]);
    let (size, count) = (
        u16::from_le_bytes([header[54], header[55]]),
        u16::from_le_bytes([header[56], header[57]]),
    );
    if size != 56 {
        return Err(io::Error::other("unexpected executable layout"));
    }
    for index in 0..u64::from(count) {
        let mut entry = [0u8; 56];
        file.seek(SeekFrom::Start(table + index * 56))?;
        file.read_exact(&mut entry)?;
        if entry[..4] == 3u32.to_le_bytes() {
            let length = word(&entry[32..40]).min(4096) as usize;
            let mut path = vec![0; length];
            file.seek(SeekFrom::Start(word(&entry[8..16])))?;
            file.read_exact(&mut path)?;
            path.retain(|byte| *byte != 0);
            return Ok(Some(std::ffi::OsString::from_vec(path).into()));
        }
    }
    Ok(None)
}

/// A tool may be read and executed, and its input read. A dynamically linked one also needs its
/// loader and the system libraries. Nothing else on the disk is reachable.
fn allow_tool(ruleset: &OwnedFd, tool: &Path) -> io::Result<()> {
    allow_path(ruleset, tool, READ_FILE | EXECUTE)?;
    if let Some(loader) = loader(tool)? {
        allow_path(ruleset, &loader, READ_FILE | EXECUTE)?;
        for library in [
            "/lib",
            "/lib64",
            "/usr/lib",
            "/usr/lib64",
            "/etc/ld.so.cache",
        ] {
            match allow_path(ruleset, Path::new(library), READ_FILE) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                other => other?,
            }
        }
    }
    match allow(ruleset, 0, READ_FILE) {
        // An anonymous memory file has no path to protect and needs no rule.
        Err(e) if e.raw_os_error() == Some(libc::EBADFD) => Ok(()),
        other => other,
    }
}

fn landlock(tool: Option<&Path>) -> io::Result<()> {
    // The original ruleset prefix contains one aligned u64 (handled_access_fs).
    // Rulesets without path rules grant none of the handled filesystem rights.
    unsafe {
        let abi = checked(libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<u64>(),
            0usize,
            1u32,
        ))?;
        if abi < 1 {
            return Err(io::Error::other("Landlock ABI 1 required"));
        }
        let mut rights = (1u64 << 13) - 1;
        if abi >= 2 {
            rights |= 1 << 13;
        } // REFER
        if abi >= 3 {
            rights |= 1 << 14;
        } // TRUNCATE
        if abi >= 5 {
            rights |= 1 << 15;
        } // IOCTL_DEV
        let fd = OwnedFd::from_raw_fd(checked(libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &rights,
            size_of::<u64>(),
            0u32,
        ))? as i32);
        if let Some(tool) = tool {
            allow_tool(&fd, tool)?;
        }
        checked(libc::syscall(
            libc::SYS_landlock_restrict_self,
            fd.as_raw_fd(),
            0u32,
        ))?;
    }
    Ok(())
}

/// What a video tool needs beyond [`BASE`]: starting itself, threads, and reading its input.
/// Landlock limits what the file calls can reach, and there is no call that opens a socket.
const TOOL: &[libc::c_long] = &[
    libc::SYS_execve,
    libc::SYS_openat,
    libc::SYS_lseek,
    libc::SYS_pread64,
    libc::SYS_readv,
    libc::SYS_fstat,
    libc::SYS_newfstatat,
    libc::SYS_statx,
    libc::SYS_readlinkat,
    libc::SYS_fcntl,
    libc::SYS_dup,
    libc::SYS_set_tid_address,
    libc::SYS_set_robust_list,
    libc::SYS_rseq,
    libc::SYS_sched_getaffinity,
    libc::SYS_sched_yield,
    libc::SYS_getrusage,
    libc::SYS_sysinfo,
    libc::SYS_uname,
    libc::SYS_getpid,
    libc::SYS_gettid,
    libc::SYS_membarrier,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_arch_prctl,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_access,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_poll,
    libc::SYS_ppoll,
];

const BASE: &[libc::c_long] = &[
    libc::SYS_read,
    libc::SYS_write,
    libc::SYS_writev,
    libc::SYS_close,
    libc::SYS_brk,
    libc::SYS_mmap,
    libc::SYS_mremap,
    libc::SYS_munmap,
    libc::SYS_mprotect,
    libc::SYS_madvise,
    libc::SYS_futex,
    libc::SYS_clock_gettime,
    libc::SYS_clock_nanosleep,
    libc::SYS_nanosleep,
    libc::SYS_rt_sigreturn,
    libc::SYS_rt_sigaction,
    libc::SYS_rt_sigprocmask,
    libc::SYS_sigaltstack,
    libc::SYS_getrandom,
    libc::SYS_exit,
    libc::SYS_exit_group,
];

fn seccomp(tool: bool) -> io::Result<()> {
    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xc000_003e;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xc000_00b7;
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    compile_error!("unsupported seccomp architecture");
    let stmt = |code, k| libc::sock_filter {
        code,
        jt: 0,
        jf: 0,
        k,
    };
    let eq = |k| libc::sock_filter {
        code: 0x15,
        jt: 0,
        jf: 1,
        k,
    };
    let mut code = vec![
        stmt(0x20, 4), // seccomp_data.arch
        libc::sock_filter {
            code: 0x15,
            jt: 1,
            jf: 0,
            k: ARCH,
        },
        stmt(0x06, 0x8000_0000), // KILL_PROCESS on ABI mismatch
        stmt(0x20, 0),           // native syscall number
    ];
    const ALLOW: u32 = 0x7fff_0000;
    const DENY: u32 = 0x0005_0000;
    let extra = if tool { TOOL } else { &[] };
    for &syscall in BASE.iter().chain(extra) {
        code.extend([eq(syscall as u32), stmt(0x06, ALLOW)]);
    }
    if tool {
        // Limits of this process only: another one would be named by the first argument, which
        // the kernel reads as 32 bits.
        code.extend([
            libc::sock_filter {
                code: 0x15,
                jt: 0,
                jf: 4,
                k: libc::SYS_prlimit64 as u32,
            },
            stmt(0x20, 16), // low half of the first argument
            eq(0),
            stmt(0x06, ALLOW),
            stmt(0x06, DENY | libc::EPERM as u32),
        ]);
        // Threads of this process only. clone3 hides its flags behind a pointer, so it is
        // reported as missing and the C library falls back to clone.
        code.extend([
            eq(libc::SYS_clone3 as u32),
            stmt(0x06, DENY | libc::ENOSYS as u32),
            libc::sock_filter {
                code: 0x15,
                jt: 0,
                jf: 4,
                k: libc::SYS_clone as u32,
            },
            stmt(0x20, 16), // low half of the first argument, the flags
            libc::sock_filter {
                code: 0x45, // JSET
                jt: 0,
                jf: 1,
                k: libc::CLONE_THREAD as u32,
            },
            stmt(0x06, ALLOW),
            stmt(0x06, DENY | libc::EPERM as u32),
        ]);
    }
    code.push(stmt(0x06, DENY | libc::EPERM as u32));
    let program = libc::sock_fprog {
        len: code.len() as u16,
        filter: code.as_mut_ptr(),
    };
    // SAFETY: kernel copies the complete filter while both buffers are alive.
    unsafe {
        checked(libc::prctl(libc::PR_SET_SECCOMP, 2, &program, 0, 0).into())?;
    }
    Ok(())
}
