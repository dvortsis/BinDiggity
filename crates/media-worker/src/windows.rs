use std::{
    io,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Security::{GetTokenInformation, TOKEN_QUERY, TokenIsAppContainer},
    System::{
        JobObjects::IsProcessInJob,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

pub fn lockdown() -> io::Result<()> {
    // SAFETY: pseudo-process handle is valid, out parameters have the indicated sizes.
    unsafe {
        let process = GetCurrentProcess();
        let mut job = 0;
        if IsProcessInJob(process, null_mut(), &mut job) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut token = null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut app_container = 0u32;
        let mut size = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenIsAppContainer,
            (&mut app_container as *mut u32).cast(),
            size_of::<u32>() as u32,
            &mut size,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        if job == 0 || app_container != 1 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "worker requires AppContainer and Job Object",
            ));
        }
    }
    Ok(())
}
