//! Best-effort background priority scoped to the calling blocking thread.
#[cfg(windows)]
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END,
};

#[must_use]
pub struct BackgroundIoGuard {
    #[cfg(windows)]
    entered: bool,
    // The thread that entered background mode must also leave it.
    _thread: std::marker::PhantomData<*const ()>,
}

impl BackgroundIoGuard {
    pub fn enter_if(enabled: bool) -> Self {
        #[cfg(not(windows))]
        let _ = enabled;
        Self {
            #[cfg(windows)]
            // SAFETY: the pseudo-handle refers to this thread and is used immediately.
            entered: enabled && unsafe {
                SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) != 0
            },
            _thread: std::marker::PhantomData,
        }
    }

    pub fn enter_from_settings() -> Self {
        Self::enter_if(crate::qol::background_io_priority_enabled())
    }
}

#[cfg(windows)]
impl Drop for BackgroundIoGuard {
    fn drop(&mut self) {
        if self.entered {
            // SAFETY: this guard cannot move to another thread and BEGIN succeeded.
            unsafe {
                SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_background_priority() {
        for enabled in [false, true] {
            let _guard = BackgroundIoGuard::enter_if(enabled);
            let _nested = BackgroundIoGuard::enter_from_settings();
        }
    }
}
