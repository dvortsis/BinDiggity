//! Opens downloaded files, their folder and web pages with Windows, as a double-click in Explorer
//! does.
use bindiggity_server::saved_files_api::FileOpener;
use std::{
    io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::null,
    sync::mpsc::{RecvTimeoutError, channel},
    thread,
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::ERROR_NO_ASSOCIATION,
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::{
            Shell::{
                ILCreateFromPathW, ILFree, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC,
                SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems, ShellExecuteExW,
            },
            WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, SW_SHOWNORMAL},
        },
    },
    core::{PCWSTR, w},
};

/// Windows can wait for the user, for example to choose a program. The page does not.
const PATIENCE: Duration = Duration::from_secs(5);

pub struct WindowsShell;

impl FileOpener for WindowsShell {
    fn open(&self, file: &Path) -> io::Result<()> {
        on_shell_thread(file, |file| match execute(w!("open"), file) {
            // Lets the user choose a program for this type.
            Err(err) if err.raw_os_error() == Some(ERROR_NO_ASSOCIATION as i32) => {
                execute(w!("openas"), file)
            }
            result => result,
        })
    }

    fn show(&self, path: &Path) -> io::Result<()> {
        on_shell_thread(path, |path| {
            if path.is_dir() {
                execute(w!("open"), path)
            } else {
                select(path)
            }
        })
    }
}

/// Opens a page in the user's web browser. Only for addresses that this program knows.
pub(crate) fn open_page(address: &str) -> io::Result<()> {
    on_shell_thread(Path::new(address), |address| execute(w!("open"), address))
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// The shell needs a thread with an apartment of its own.
fn on_shell_thread(
    path: &Path,
    action: impl FnOnce(&Path) -> io::Result<()> + Send + 'static,
) -> io::Result<()> {
    let path = PathBuf::from(path);
    let (done, result) = channel();
    thread::Builder::new()
        .name("open-file".into())
        .spawn(move || {
            // SAFETY: balanced below on the same thread.
            let hr = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
            let outcome = if hr < 0 {
                Err(io::Error::from_raw_os_error(hr))
            } else {
                // The click was in this application, so the other one may come to the front.
                // SAFETY: takes no pointers. If it is refused, the window only stays behind.
                unsafe { AllowSetForegroundWindow(ASFW_ANY) };
                let outcome = action(&path);
                // SAFETY: follows a successful CoInitializeEx on this thread.
                unsafe { CoUninitialize() };
                outcome
            };
            let _ = done.send(outcome);
        })?;
    match result.recv_timeout(PATIENCE) {
        Ok(outcome) => outcome,
        Err(RecvTimeoutError::Timeout) => Ok(()),
        Err(RecvTimeoutError::Disconnected) => Err(io::Error::other("the shell thread ended")),
    }
}

/// `path` is one whole file name or address to Windows here. Nothing in it is read as an argument.
fn execute(verb: PCWSTR, path: &Path) -> io::Result<()> {
    let file = wide(path);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: verb,
        lpFile: file.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: the texts end with a zero and live until the call returns.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Opens the folder of a file with the file selected.
fn select(file: &Path) -> io::Result<()> {
    let path = wide(file);
    // SAFETY: the path ends with a zero. The list is freed once, after its last use.
    unsafe {
        let item = ILCreateFromPathW(path.as_ptr());
        if item.is_null() {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        let hr = SHOpenFolderAndSelectItems(item, 0, null(), 0);
        ILFree(item);
        if hr < 0 {
            return Err(io::Error::from_raw_os_error(hr));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opens nothing, so that it can run on a desktop.
    #[test]
    fn a_file_that_is_gone_is_an_error_and_not_a_dialog() {
        let gone = std::env::temp_dir().join("BinDiggity test, no such file.txt");
        assert!(WindowsShell.open(&gone).is_err());
        assert!(WindowsShell.show(&gone).is_err());
    }
}
