//! Time limits for WebView2. The window's own thread waits for it, and nothing in WebView2 or
//! `wry` ends that wait, so without these a window could stay frozen for good.
use super::{TITLE, has_flag};
use crate::bootstrap::message;
use bindiggity_server::StopHandle;
use std::{
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    System::Threading::{GetCurrentProcess, TerminateProcess},
    UI::WindowsAndMessaging::{IDYES, MB_ICONWARNING, MB_YESNO},
};

const OPENING: Duration = Duration::from_secs(60);
/// Closing the browsers takes well under a second. After this the server is told to end anyway.
const CLOSING: Duration = Duration::from_secs(5);
/// Longer than `QUIT_TIMEOUT` and `LAST_WAIT` together, and with `CLOSING` shorter than the
/// 45 seconds that `--quit` waits.
const ENDING: Duration = Duration::from_secs(36);

/// Dropped as soon as WebView2 has answered.
pub(super) struct Opening {
    window: &'static str,
    since: Instant,
    _answered: Sender<()>,
}

pub(super) fn opening(window: &'static str) -> Opening {
    tracing::info!(window, "opening a browser");
    let (answered, answer) = mpsc::channel();
    thread::spawn(move || {
        if !wait(&answer, OPENING, || keep_waiting(window)) {
            end();
        }
    });
    Opening {
        window,
        since: Instant::now(),
        _answered: answered,
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        let milliseconds = self.since.elapsed().as_millis() as u64;
        tracing::info!(window = self.window, milliseconds, "WebView2 answered");
    }
}

/// `false` if there is no answer and `late` does not want to wait another `limit`.
fn wait(answer: &Receiver<()>, limit: Duration, mut late: impl FnMut() -> bool) -> bool {
    while answer.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
        // The answer can come while the question is on the screen.
        if !late() && answer.recv_timeout(Duration::ZERO) == Err(RecvTimeoutError::Timeout) {
            return false;
        }
    }
    true
}

fn keep_waiting(window: &str) -> bool {
    tracing::error!(window, "WebView2 does not answer");
    if has_flag("--window-check") {
        println!("Error: WebView2 did not answer while opening the {window}");
        return false;
    }
    let text = format!(
        "{TITLE} can't open its window yet. Microsoft Edge WebView2, the part of Windows that \
         draws it, has not answered for {} seconds.\n\nKeep waiting? Choose No to close \
         {TITLE}, then start it again.",
        OPENING.as_secs()
    );
    message(&text, MB_YESNO | MB_ICONWARNING) == IDYES
}

/// Ends the process if closing the browsers, or anything after it, takes too long.
pub(super) fn quitting(stop: StopHandle) {
    tracing::info!("closing the browsers");
    thread::spawn(move || {
        thread::sleep(CLOSING);
        stop.stop();
        thread::sleep(ENDING);
        tracing::error!("the application did not end in time; ending it anyway");
        end();
    });
}

/// An ordinary exit could wait for the thread that is stuck.
fn end() {
    // SAFETY: ends this process, and nothing after it runs.
    unsafe { TerminateProcess(GetCurrentProcess(), 1) };
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(20);

    #[test]
    fn an_answer_in_time_asks_nothing() {
        let (answered, answer) = mpsc::channel();
        drop(answered);
        assert!(wait(&answer, SHORT, || panic!("asked")));
    }

    #[test]
    fn it_asks_again_until_the_user_stops_waiting() {
        let (_answered, answer) = mpsc::channel();
        let mut questions = 0;
        let waited = wait(&answer, SHORT, || {
            questions += 1;
            questions < 3
        });
        assert_eq!((waited, questions), (false, 3));
    }

    #[test]
    fn an_answer_during_the_question_keeps_the_application_open() {
        let (answered, answer) = mpsc::channel();
        let mut answered = Some(answered);
        assert!(wait(&answer, SHORT, || {
            answered = None;
            false
        }));
    }
}
