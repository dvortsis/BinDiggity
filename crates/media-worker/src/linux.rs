use std::{
    io,
    mem::size_of,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
};

fn checked(value: libc::c_long) -> io::Result<libc::c_long> {
    if value < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(value)
    }
}

pub fn lockdown(parent: libc::pid_t) -> io::Result<()> {
    // SAFETY: scalar prctl arguments. Check the parent immediately after arming the signal.
    unsafe {
        checked(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0).into())?;
        if libc::getppid() != parent {
            libc::_exit(1);
        }
        checked(libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32))?;
    }
    for (resource, limit) in [
        (libc::RLIMIT_AS, 640 * 1024 * 1024),
        (libc::RLIMIT_CPU, 15),
        (libc::RLIMIT_FSIZE, 0),
        (libc::RLIMIT_NOFILE, 16),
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
    landlock()?;
    seccomp()
}

fn landlock() -> io::Result<()> {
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
        checked(libc::syscall(
            libc::SYS_landlock_restrict_self,
            fd.as_raw_fd(),
            0u32,
        ))?;
    }
    Ok(())
}

fn seccomp() -> io::Result<()> {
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
    for syscall in [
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
    ] {
        code.extend([eq(syscall as u32), stmt(0x06, 0x7fff_0000)]); // ALLOW
    }
    code.push(stmt(0x06, 0x0005_0000 | libc::EPERM as u32));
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
