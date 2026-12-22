//! `--window-check`: drives the real window, for CI and for a new installation.
use super::{
    UserEvent, send_later,
    view::{Browser, Viewers},
};
use crate::shell_state::Place;
use std::{
    thread,
    time::{Duration, Instant},
};
use tao::{event_loop::EventLoopProxy, platform::windows::WindowExtWindows, window::Window};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, SC_MAXIMIZE, WM_SYSCOMMAND};

const TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Clone, Copy)]
pub(super) enum Event {
    Tick,
    Answer(bool),
    Maximised,
    TimedOut,
}

struct Step {
    in_viewer: bool,
    /// Asked again until it is true.
    script: &'static str,
    done: &'static str,
}

const STEPS: [Step; 4] = [
    Step {
        in_viewer: false,
        script: r#"!!document.querySelector(".app-shell")"#,
        done: "ok: window and sign-in",
    },
    Step {
        in_viewer: false,
        script: r#"location.href = "http://example.invalid/";
            !!window.open("/viewer#" + "0".repeat(32), "_blank", "popup,width=600,height=400")"#,
        done: "ok: a second window opens",
    },
    Step {
        in_viewer: true,
        script: r#"location.pathname === "/viewer" && !!document.querySelector("main")
            && (setTimeout(() => window.close(), 200), true)"#,
        done: "ok: the viewer loads in it",
    },
    Step {
        in_viewer: false,
        script: r#"!!document.querySelector(".app-shell")"#,
        done: "ok: it closes, and the first window has not left the application",
    },
];

pub(super) struct Check {
    step: usize,
    waiting: Option<Instant>,
    normal_place: Option<Place>,
    proxy: EventLoopProxy<UserEvent>,
}

impl Check {
    pub fn start(proxy: &EventLoopProxy<UserEvent>) -> Self {
        send_later(proxy, TIMEOUT, UserEvent::Check(Event::TimedOut));
        let ticks = proxy.clone();
        thread::spawn(move || {
            while ticks.send_event(UserEvent::Check(Event::Tick)).is_ok() {
                thread::sleep(Duration::from_millis(300));
            }
        });
        Self {
            step: 0,
            waiting: None,
            normal_place: None,
            proxy: proxy.clone(),
        }
    }

    /// The last step. Maximises the window the way its title bar does, because Windows reports
    /// that in another order than a call from inside the program.
    pub fn maximise(&mut self, window: &Window, normal_place: Option<Place>) {
        self.normal_place = normal_place;
        // SAFETY: an ordinary message for this program's own window.
        unsafe {
            PostMessageW(window.hwnd() as _, WM_SYSCOMMAND, SC_MAXIMIZE as usize, 0);
        }
        let later = Duration::from_secs(2);
        send_later(&self.proxy, later, UserEvent::Check(Event::Maximised));
    }

    /// `place` is what is remembered now, or `None` if the window did not count as maximised.
    pub fn place_is_kept(&self, place: Option<Option<Place>>) -> bool {
        let kept = place == Some(self.normal_place);
        if kept {
            println!("ok: the maximised window remembers its normal size");
        } else {
            println!("Error: {:?} became {place:?}", self.normal_place);
        }
        kept
    }

    /// `Some` when the pages are done, with whether they worked.
    pub fn advance(
        &mut self,
        event: Event,
        browser: Option<&Browser>,
        viewers: &Viewers,
    ) -> Option<bool> {
        let step = STEPS.get(self.step)?;
        match event {
            Event::TimedOut => {
                println!("Error: timed out before \"{}\"", step.done);
                return Some(false);
            }
            Event::Answer(true) => {
                println!("{}", step.done);
                self.step += 1;
                self.waiting = None;
                return (self.step == STEPS.len()).then_some(true);
            }
            Event::Answer(false) => self.waiting = None,
            // An answer that never comes belongs to a page that has gone.
            Event::Tick
                if self
                    .waiting
                    .is_none_or(|since| since.elapsed() > Duration::from_secs(5)) =>
            {
                let viewers = viewers.borrow();
                let web = if step.in_viewer {
                    viewers.values().next().map(|viewer| &viewer.web)
                } else if self.step + 1 == STEPS.len() && !viewers.is_empty() {
                    None
                } else {
                    browser.map(|browser| &browser.web)
                };
                if let Some(web) = web {
                    let proxy = self.proxy.clone();
                    let asked = web.evaluate_script_with_callback(step.script, move |answer| {
                        let _ = proxy.send_event(UserEvent::Check(Event::Answer(answer == "true")));
                    });
                    self.waiting = asked.is_ok().then(Instant::now);
                }
            }
            Event::Tick | Event::Maximised => {}
        }
        None
    }
}
