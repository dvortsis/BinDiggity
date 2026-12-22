//! The icon in the notification area, and the messages of a second start.
use std::{
    cell::Cell,
    ffi::OsStr,
    io,
    mem::{size_of, zeroed},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{CreateMutexW, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Open,
    Quit,
    KeepRunning(bool),
}

const CLASS: *const u16 = w!("BinDiggity.Tray");
const FROM_ICON: u32 = WM_APP + 1;
/// From a second start. `wparam` is 0 to open the window and 1 to quit.
const FROM_START: u32 = WM_APP + 2;
/// Enter or Space on the icon. The bindings leave it out.
const NIN_KEYSELECT: u32 = NIN_SELECT + 1;
const ICON_ID: u32 = 1;
const QUIT_TIMEOUT_MS: u32 = 45_000;

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

/// Copies as much as fits and keeps the terminating zero.
fn fill(target: &mut [u16], text: &str) {
    let room = target.len() - 1;
    for (to, from) in target[..room].iter_mut().zip(text.encode_utf16()) {
        *to = from;
    }
}

/// Held while the application runs. Copies with another data folder have another name.
pub struct Instance {
    _mutex: OwnedHandle,
}

impl Instance {
    /// `None` if the application is running already.
    pub fn claim(name: &str) -> io::Result<Option<Self>> {
        let name = wide(&format!("Local\\{name}"));
        // SAFETY: `name` is terminated. The handle is owned from here on.
        unsafe {
            let mutex = CreateMutexW(null(), 0, name.as_ptr());
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            if mutex.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mutex = OwnedHandle::from_raw_handle(mutex);
            Ok((!exists).then_some(Self { _mutex: mutex }))
        }
    }
}

/// Asks the running application to show its window, or to quit and waits until it has.
pub fn ask_running(name: &str, quit: bool) -> io::Result<()> {
    let title = wide(name);
    let started = Instant::now();
    // SAFETY: the strings are terminated, and a window that has gone is only an error.
    unsafe {
        let window = loop {
            let window = FindWindowW(CLASS, title.as_ptr());
            if !window.is_null() {
                break window;
            }
            // It may still be starting.
            if started.elapsed() > Duration::from_secs(5) {
                return Err(io::Error::other("the running application does not answer"));
            }
            thread::sleep(Duration::from_millis(100));
        };
        let mut id = 0;
        GetWindowThreadProcessId(window, &mut id);
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, id);
        let process = (!process.is_null()).then(|| OwnedHandle::from_raw_handle(process));
        AllowSetForegroundWindow(id);
        if PostMessageW(window, FROM_START, usize::from(quit), 0) == 0 {
            return Err(io::Error::last_os_error());
        }
        if let (true, Some(process)) = (quit, process)
            && WaitForSingleObject(process.as_raw_handle(), QUIT_TIMEOUT_MS) != WAIT_OBJECT_0
        {
            return Err(io::Error::other("the running application does not end"));
        }
    }
    Ok(())
}

struct State {
    send: Box<dyn Fn(Command)>,
    keep_running: Cell<bool>,
    shown: Cell<bool>,
    icon: HICON,
    taskbar_created: u32,
}

pub struct Tray {
    window: HWND,
    state: Box<State>,
}

impl Tray {
    pub fn new(
        name: &str,
        keep_running: bool,
        send: impl Fn(Command) + 'static,
    ) -> io::Result<Self> {
        let title = wide(name);
        // SAFETY: the class outlives the window, whose user data points to the boxed state
        // until `drop` takes it away.
        unsafe {
            let module = GetModuleHandleW(null());
            let icon = LoadImageW(
                module,
                1 as _,
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_SHARED,
            );
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: module,
                lpszClassName: CLASS,
                ..zeroed()
            };
            RegisterClassW(&class);
            // Not a message-only window: those get no broadcasts and cannot be found.
            let window = CreateWindowExW(
                0,
                CLASS,
                title.as_ptr(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                module,
                null(),
            );
            if window.is_null() {
                return Err(io::Error::last_os_error());
            }
            let state = Box::new(State {
                send: Box::new(send),
                keep_running: Cell::new(keep_running),
                shown: Cell::new(false),
                icon,
                taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            });
            SetWindowLongPtrW(window, GWLP_USERDATA, &raw const *state as isize);
            state.show(window);
            Ok(Self { window, state })
        }
    }

    /// Without the icon, nobody could bring a hidden window back.
    pub fn is_shown(&self) -> bool {
        self.state.shown.get()
    }

    /// Windows keeps the icon of a process that ends without this until the mouse is over it.
    pub fn remove_icon(&self) {
        self.state.shown.set(false);
        // SAFETY: at worst there is no such icon.
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &icon_data(self.window));
        }
    }

    pub fn notify(&self, title: &str, text: &str) {
        let mut data = icon_data(self.window);
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_INFO;
        fill(&mut data.szInfoTitle, title);
        fill(&mut data.szInfo, text);
        // SAFETY: `data` is complete for a balloon.
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove_icon();
        // SAFETY: the window belongs to this thread, and the state is unlinked first.
        unsafe {
            SetWindowLongPtrW(self.window, GWLP_USERDATA, 0);
            DestroyWindow(self.window);
        }
    }
}

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    // SAFETY: every field may be zero.
    let mut data: NOTIFYICONDATAW = unsafe { zeroed() };
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = window;
    data.uID = ICON_ID;
    data
}

impl State {
    fn show(&self, window: HWND) {
        let mut data = icon_data(window);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = FROM_ICON;
        data.hIcon = self.icon;
        fill(&mut data.szTip, "BinDiggity");
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: `data` is complete for both calls.
        unsafe {
            self.shown.set(Shell_NotifyIconW(NIM_ADD, &data) != 0);
            Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
    }

    fn menu(&self, window: HWND, x: i32, y: i32) {
        const OPEN: usize = 1;
        const KEEP: usize = 2;
        const QUIT: usize = 3;
        let keep = self.keep_running.get();
        // SAFETY: the menu lives until it is destroyed below.
        let chosen = unsafe {
            let menu = CreatePopupMenu();
            AppendMenuW(menu, MF_STRING, OPEN, w!("Open BinDiggity"));
            SetMenuDefaultItem(menu, OPEN as u32, 0);
            let checked = if keep { MF_CHECKED } else { MF_UNCHECKED };
            AppendMenuW(
                menu,
                MF_STRING | checked,
                KEEP,
                w!("Keep running when the window is closed"),
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, QUIT, w!("Quit"));
            // Otherwise a click elsewhere does not close the menu.
            SetForegroundWindow(window);
            let chosen = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                x,
                y,
                0,
                window,
                null(),
            );
            PostMessageW(window, WM_NULL, 0, 0);
            DestroyMenu(menu);
            chosen as usize
        };
        match chosen {
            OPEN => (self.send)(Command::Open),
            KEEP => {
                self.keep_running.set(!keep);
                (self.send)(Command::KeepRunning(!keep));
            }
            QUIT => (self.send)(Command::Quit),
            _ => {}
        }
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the pointer is null or the state of the live `Tray`, which is on this thread.
    unsafe {
        let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *const State;
        let Some(state) = state.as_ref() else {
            return DefWindowProcW(window, message, wparam, lparam);
        };
        match message {
            FROM_ICON => match lparam as u32 & 0xffff {
                NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK => (state.send)(Command::Open),
                WM_CONTEXTMENU => {
                    let (x, y) = (wparam as i16, (wparam >> 16) as i16);
                    state.menu(window, x.into(), y.into());
                }
                _ => {}
            },
            FROM_START if wparam == 1 => (state.send)(Command::Quit),
            FROM_START => (state.send)(Command::Open),
            // Explorer started again and has forgotten every icon.
            _ if message == state.taskbar_created => state.show(window),
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_start_finds_the_first_and_reaches_its_icon() {
        let name = format!("BinDiggity.Test.{}", uuid::Uuid::new_v4());
        let first = Instance::claim(&name).unwrap().unwrap();
        assert!(Instance::claim(&name).unwrap().is_none());

        let (sent, received) = std::sync::mpsc::channel();
        let tray = Tray::new(&name, true, move |command| sent.send(command).unwrap()).unwrap();
        thread::scope(|scope| {
            let asked = scope.spawn(|| ask_running(&name, false));
            // SAFETY: an ordinary message loop for this thread's window.
            unsafe {
                let mut message = zeroed();
                while received.try_recv() != Ok(Command::Open) {
                    assert!(GetMessageW(&mut message, null_mut(), 0, 0) > 0);
                    DispatchMessageW(&message);
                }
            }
            asked.join().unwrap().unwrap();
        });
        drop((tray, first));
        assert!(Instance::claim(&name).unwrap().is_some());
    }

    #[test]
    fn long_texts_are_cut_and_stay_terminated() {
        let mut target = [0u16; 4];
        fill(&mut target, "abcdef");
        assert_eq!(target, [97, 98, 99, 0]);
    }
}
