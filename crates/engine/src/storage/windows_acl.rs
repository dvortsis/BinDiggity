//! Create the directory with its protected DACL in the CreateDirectoryW call.
//! Keeping these Win32 declarations local avoids widening workspace dependency features.
use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::io;
use std::os::windows::{
    ffi::OsStrExt,
    io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use std::path::Path;
use std::ptr::{null_mut, read_unaligned};

type Ptr = *mut c_void;
#[repr(C)]
struct SecurityAttributes {
    length: u32,
    descriptor: Ptr,
    inherit: i32,
}
#[repr(C)]
struct Acl {
    revision: u8,
    reserved: u8,
    size: u16,
    count: u16,
    padding: u16,
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: Ptr, access: u32, token: *mut Ptr) -> i32;
    fn GetTokenInformation(
        token: Ptr,
        class: i32,
        buffer: Ptr,
        length: u32,
        needed: *mut u32,
    ) -> i32;
    fn SetTokenInformation(token: Ptr, class: i32, buffer: *const c_void, length: u32) -> i32;
    fn ConvertSidToStringSidW(sid: Ptr, string: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        string: *const u16,
        version: u32,
        sd: *mut Ptr,
        size: *mut u32,
    ) -> i32;
    fn GetSecurityInfo(
        handle: Ptr,
        kind: i32,
        info: u32,
        owner: *mut Ptr,
        group: *mut Ptr,
        dacl: *mut *mut Acl,
        sacl: *mut Ptr,
        sd: *mut Ptr,
    ) -> u32;
    fn GetAce(acl: *mut Acl, index: u32, ace: *mut Ptr) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn LocalFree(ptr: Ptr) -> Ptr;
    fn GetCurrentProcess() -> Ptr;
    fn CreateDirectoryW(path: *const u16, attributes: *const SecurityAttributes) -> i32;
}

struct Local(Ptr);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

fn sid_string(sid: Ptr) -> io::Result<String> {
    let mut text = null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _storage = Local(text.cast());
    // ConvertSidToStringSidW returns a LocalAlloc-owned, nul-terminated string.
    let mut len = 0;
    unsafe {
        while *text.add(len) != 0 {
            len += 1;
        }
        Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
            text, len,
        )))
    }
}

const TOKEN_QUERY: u32 = 0x8;
const TOKEN_ADJUST_DEFAULT: u32 = 0x80;

fn process_token(access: u32) -> io::Result<OwnedHandle> {
    let mut token = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

/// The process token's TOKEN_USER. It begins with a pointer to the user SID,
/// which is stored later in the same buffer.
fn token_user(token: &OwnedHandle) -> io::Result<Vec<usize>> {
    let mut len = 0;
    unsafe {
        GetTokenInformation(token.as_raw_handle(), 1, null_mut(), 0, &mut len);
    }
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0usize; (len as usize).div_ceil(size_of::<usize>())];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            1,
            buffer.as_mut_ptr().cast(),
            len,
            &mut len,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(buffer)
}

fn current_sid() -> io::Result<String> {
    let user = token_user(&process_token(TOKEN_QUERY)?)?;
    // TOKEN_USER begins with SID_AND_ATTRIBUTES.Sid.
    sid_string(unsafe { *user.as_ptr().cast::<Ptr>() })
}

/// Makes the current user the owner of files this process creates from now on.
///
/// An elevated administrator's token defaults new objects to the Administrators
/// group, so files inside a root it had just created would fail [`verify`].
/// Changing the default keeps that check strict instead of accepting the group.
pub(super) fn own_new_files() -> io::Result<()> {
    let token = process_token(TOKEN_QUERY | TOKEN_ADJUST_DEFAULT)?;
    let user = token_user(&token)?;
    // TOKEN_OWNER (class 4) is a single SID pointer, the first field of TOKEN_USER.
    let set = unsafe {
        SetTokenInformation(
            token.as_raw_handle(),
            4,
            user.as_ptr().cast(),
            size_of::<Ptr>() as u32,
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn create(path: &Path) -> io::Result<()> {
    let sid = current_sid()?;
    let sddl = format!("O:{sid}D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)");
    let mut descriptor = null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(sddl.as_ref()).as_ptr(),
            1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let descriptor = Local(descriptor);
    let attributes = SecurityAttributes {
        length: size_of::<SecurityAttributes>() as u32,
        descriptor: descriptor.0,
        inherit: 0,
    };
    if unsafe { CreateDirectoryW(wide(path.as_os_str()).as_ptr(), &attributes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn verify(file: &File) -> io::Result<()> {
    let sid = current_sid()?;
    let mut descriptor = null_mut();
    let mut owner = null_mut();
    let mut acl = null_mut();
    // SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION.
    let rc = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            1,
            5,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        )
    };
    if rc != 0 {
        return Err(io::Error::from_raw_os_error(rc as i32));
    }
    let _descriptor = Local(descriptor);
    let denied = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected a current-user and SYSTEM private DACL",
        )
    };
    if acl.is_null() || owner.is_null() || sid_string(owner)? != sid {
        return Err(denied());
    }
    let mut user_access = false;
    for i in 0..unsafe { (*acl).count } {
        let mut ace = null_mut();
        if unsafe { GetAce(acl, u32::from(i), &mut ace) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // Only ordinary ACCESS_ALLOWED_ACE entries. Reject other ACE types
        // rather than guessing how an object-specific or conditional ACE applies.
        let bytes = ace.cast::<u8>();
        if unsafe { *bytes } != 0 {
            return Err(denied());
        }
        let trustee = sid_string(unsafe { bytes.add(8).cast() })?;
        if trustee != sid && trustee != "S-1-5-18" {
            return Err(denied());
        }
        let mask = unsafe { read_unaligned(bytes.add(4).cast::<u32>()) };
        if trustee == sid && unsafe { *bytes.add(1) } & 8 == 0 && mask & 0x1f01ff == 0x1f01ff {
            user_access = true;
        }
    }
    if !user_access {
        return Err(denied());
    }
    Ok(())
}
