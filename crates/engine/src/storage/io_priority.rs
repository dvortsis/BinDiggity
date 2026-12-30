//! Best-effort background priority scoped to the calling blocking thread.
#[cfg(windows)]
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
    THREAD_MODE_BACKGROUND_END, THREAD_PRIORITY_BELOW_NORMAL,
};

#[cfg(windows)]
const THREAD_PRIORITY_ERROR_RETURN: i32 = i32::MAX;

#[cfg(windows)]
enum Restore {
    None,
    BackgroundEnd,
    Priority(i32),
}

#[must_use]
pub struct BackgroundIoGuard {
    #[cfg(windows)]
    restore: Restore,
    // The thread that entered background mode or lowered priority must also restore it.
    _thread: std::marker::PhantomData<*const ()>,
}

impl BackgroundIoGuard {
    /// Enter Windows background mode (`THREAD_MODE_BACKGROUND_BEGIN`) for lock-free
    /// background I/O. Avoid on threads that hold locks shared with interactive callers.
    pub fn enter_if(enabled: bool) -> Self {
        #[cfg(not(windows))]
        let _ = enabled;
        Self {
            #[cfg(windows)]
            // SAFETY: the pseudo-handle refers to this thread and is used immediately.
            restore: if enabled
                && unsafe {
                    SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) != 0
                } {
                Restore::BackgroundEnd
            } else {
                Restore::None
            },
            _thread: std::marker::PhantomData,
        }
    }

    pub fn enter_from_settings() -> Self {
        Self::enter_if(crate::qol::background_io_priority_enabled())
    }

    /// Lower CPU scheduling priority to `THREAD_PRIORITY_BELOW_NORMAL` without entering
    /// `THREAD_MODE_BACKGROUND_BEGIN`, avoiding `IoPriorityVeryLow`/`THREAD_PRIORITY_IDLE`
    /// priority inversion on threads holding catalog locks.
    pub fn enter_below_normal_if(enabled: bool) -> Self {
        #[cfg(not(windows))]
        let _ = enabled;
        Self {
            #[cfg(windows)]
            restore: if enabled {
                // SAFETY: the pseudo-handle refers to this thread and is used immediately.
                let prev = unsafe { GetThreadPriority(GetCurrentThread()) };
                if prev != THREAD_PRIORITY_ERROR_RETURN
                    && prev > THREAD_PRIORITY_BELOW_NORMAL
                    && unsafe {
                        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) != 0
                    }
                {
                    Restore::Priority(prev)
                } else {
                    Restore::None
                }
            } else {
                Restore::None
            },
            _thread: std::marker::PhantomData,
        }
    }

    pub fn enter_below_normal_from_settings() -> Self {
        Self::enter_below_normal_if(crate::qol::background_io_priority_enabled())
    }
}

#[cfg(windows)]
impl Drop for BackgroundIoGuard {
    fn drop(&mut self) {
        match self.restore {
            Restore::None => {}
            Restore::BackgroundEnd => {
                // SAFETY: this guard cannot move to another thread and BEGIN succeeded.
                unsafe {
                    SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
                }
            }
            Restore::Priority(prev) => {
                // SAFETY: this guard cannot move to another thread and `prev` came from GetThreadPriority.
                unsafe {
                    SetThreadPriority(GetCurrentThread(), prev);
                }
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
        #[cfg(windows)]
        let before = unsafe { GetThreadPriority(GetCurrentThread()) };
        for enabled in [false, true] {
            let _guard = BackgroundIoGuard::enter_below_normal_if(enabled);
            #[cfg(windows)]
            if enabled
                && before != THREAD_PRIORITY_ERROR_RETURN
                && before > THREAD_PRIORITY_BELOW_NORMAL
            {
                assert_eq!(
                    unsafe { GetThreadPriority(GetCurrentThread()) },
                    THREAD_PRIORITY_BELOW_NORMAL
                );
            }
            let _nested = BackgroundIoGuard::enter_below_normal_from_settings();
        }
        #[cfg(windows)]
        assert_eq!(unsafe { GetThreadPriority(GetCurrentThread()) }, before);
    }
}
