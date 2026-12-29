//! The Windows app: the server and a WebView2 window in one program (ADR-001).
//!
//! The window is an ordinary browser for the application's own address. Nothing here is a
//! second way to give the application commands: that stays HTTP.
mod check;
mod limit;
mod tray;
mod view;

use crate::{
    app::{self, AppResult},
    bootstrap::{self, RootProblem, TITLE, message},
    logging, self_check,
    shell_state::{Place, ShellState},
};
use bindiggity_engine::storage::{DriveWatch, PrivateRootManager};
use bindiggity_server::{AuthManager, StopHandle, serve_until_stopped};
use std::{
    env,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    process::ExitCode,
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop, EventLoopBuilder, EventLoopProxy},
    window::{Fullscreen, Theme, Window, WindowId},
};
use tray::{Command, Instance, Tray};
use view::{Browser, Viewers};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDCONTINUE, IDTRYAGAIN, IDYES, MB_CANCELTRYCONTINUE, MB_DEFBUTTON2, MB_ICONERROR,
    MB_ICONWARNING, MB_OK, MB_YESNO,
};

/// The window appears with its first page, or after this long if the start takes longer.
const SHOW_ANYWAY: Duration = Duration::from_millis(1500);
/// The server gives its own parts about 20 seconds to end.
const QUIT_TIMEOUT: Duration = Duration::from_secs(30);
/// When the session ends, Windows waits about 5 seconds.
const LAST_WAIT: Duration = Duration::from_secs(4);

/// `Clone` is what makes the event loop's handle for opening windows cloneable.
#[derive(Clone)]
enum UserEvent {
    Tray(Command),
    Ready(Arc<AuthManager>),
    ServerEnded(Option<String>),
    DriveGone(String),
    PageLoaded,
    ShowAnyway,
    Background([u8; 3]),
    SignedOut,
    BrowserEnded,
    Fullscreen(WindowId, bool),
    PlaceChanged,
    ViewerTitle(WindowId, String),
    ViewerClosed(WindowId),
    Check(check::Event),
    GiveUp,
}

fn has_flag(flag: &str) -> bool {
    env::args_os().skip(1).any(|arg| arg == flag)
}

/// `--background` starts without showing the window. `--quit` ends a running copy.
/// `--window-check` tests the real window on the folder in `BINDIGGITY_DATA_ROOT`.
pub fn run() -> ExitCode {
    let report = |result: AppResult<()>| match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error: {err}");
            ExitCode::FAILURE
        }
    };
    if has_flag("--self-check") {
        logging::to_stderr();
        return report(self_check::run(&mut std::io::stdout()));
    }
    // A copy with a data folder of its own runs beside the usual one.
    let name = match env::var_os("BINDIGGITY_DATA_ROOT") {
        Some(root) => {
            let digest = blake3::hash(root.as_encoded_bytes()).to_hex();
            format!("BinDiggity.App.{}", &digest[..16])
        }
        None => "BinDiggity.App".into(),
    };
    let instance = match Instance::claim(&name) {
        Ok(instance) => instance,
        Err(err) => return report(Err(err.into())),
    };
    match (instance, has_flag("--quit")) {
        (Some(_), true) => ExitCode::SUCCESS,
        (None, quit) => report(tray::ask_running(&name, quit).map_err(Into::into)),
        (Some(instance), false) => match start(&name, instance) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) if has_flag("--window-check") => report(Err(err)),
            Err(err) => {
                message(
                    &format!("BinDiggity could not start.\n\n{err}"),
                    MB_OK | MB_ICONERROR,
                );
                ExitCode::FAILURE
            }
        },
    }
}

/// The data folder. On the first start the user chooses it. `None` if they cancel.
fn open_root() -> AppResult<Option<PrivateRootManager>> {
    if env::var_os("BINDIGGITY_DATA_ROOT").is_some() {
        return app::open_data_root(false).map(Some);
    }
    let mut pick = has_flag("--pick-root");
    loop {
        match bootstrap::open_configured_root(pick) {
            Ok(Some(root)) => return Ok(Some(root)),
            Ok(None) => pick = true,
            Err(err) => {
                match err.downcast_ref() {
                    Some(RootProblem::Cancelled) => return Ok(None),
                    Some(RootProblem::DriveMissing(drive)) => {
                        match ask_for_drive(drive) {
                            IDTRYAGAIN => pick = false,
                            IDCONTINUE => pick = true,
                            _ => return Ok(None),
                        }
                        continue;
                    }
                    None => {}
                }
                let text = err.to_string();
                if text.contains("exclusive engine lock") {
                    return Err("Another program is using the data folder. If \
                                bindiggity-app is running, close it first."
                        .into());
                }
                let question = format!(
                    "BinDiggity can't open its data folder.\n\n{text}\n\nChoose another folder?"
                );
                if message(&question, MB_YESNO | MB_ICONWARNING) != IDYES {
                    return Ok(None);
                }
                pick = true;
            }
        }
    }
}

fn ask_for_drive(drive: &str) -> i32 {
    let text = format!(
        "BinDiggity's data folder is on {drive}, which is not there.\n\n\
         Mount or connect the drive, then choose Try Again.\n\n\
         Choose Continue to use another data folder."
    );
    message(&text, MB_CANCELTRYCONTINUE | MB_ICONWARNING | MB_DEFBUTTON2)
}

struct Shell {
    drive: Arc<DriveWatch>,
    port: u16,
    proxy: EventLoopProxy<UserEvent>,
    browser: Option<Browser>,
    profile: PathBuf,
    window: Window,
    viewers: Viewers,
    tray: Tray,
    state: ShellState,
    config: PathBuf,
    auth: Option<Arc<AuthManager>>,
    stop: StopHandle,
    server: JoinHandle<()>,
    check: Option<check::Check>,
    shown: bool,
    quitting: bool,
    _instance: Instance,
}

fn start(name: &str, instance: Instance) -> AppResult<()> {
    // First, because it also makes the dialogs below sharp on a scaled display.
    let event_loop: EventLoop<UserEvent> = EventLoopBuilder::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let checking = has_flag("--window-check");
    if checking && env::var_os("BINDIGGITY_DATA_ROOT").is_none() {
        return Err("--window-check needs a temporary folder in BINDIGGITY_DATA_ROOT".into());
    }

    let Some(root) = open_root()? else {
        return Ok(());
    };
    let drive = app::watch_drive(&root, {
        let proxy = proxy.clone();
        move |text| {
            let _ = proxy.send_event(UserEvent::DriveGone(text));
        }
    })?;
    let folder = root.path().to_owned();
    if logging::to_files(&folder.join("logs")).is_err() {
        logging::to_stderr();
    }
    let ui = app::static_dir()?.ok_or(
        "The interface is missing. Install BinDiggity again, or unpack the whole archive.",
    )?;

    let config = folder.join("config");
    let mut state = ShellState::load(&config);
    let listener = state.listen()?;
    let addr = listener.local_addr()?;
    let mode = app::loopback_mode(addr, root.path())?;
    let bindiggity_server::DeploymentMode::WindowsLoopback {
        bootstrap_nonce: code,
        ..
    } = mode.clone()
    else {
        return Err("The window signs in with a one-time code.".into());
    };

    let window = view::main_window(&event_loop, &state)?;
    let viewers = Viewers::default();
    let profile = folder.join("runtime").join("webview2");
    let browser = Browser::open(
        &window,
        &profile,
        addr.port(),
        &code,
        state.background,
        &proxy,
        view::viewer_opener(&event_loop, &proxy, &viewers, addr.port()),
    )?;
    let tray = Tray::new(name, !state.quit_on_close, {
        let proxy = proxy.clone();
        move |command| {
            let _ = proxy.send_event(UserEvent::Tray(command));
        }
    })?;

    let stop = StopHandle::default();
    let server = thread::spawn({
        let (proxy, stop) = (proxy.clone(), stop.clone());
        move || {
            let ready = proxy.clone();
            let ended = catch_unwind(AssertUnwindSafe(|| {
                serve_until_stopped(
                    listener,
                    Some(ui),
                    move |_| {
                        let state = app::initialize_host(root, mode, true)?;
                        state.attach_storage_locations(std::sync::Arc::new(
                            bootstrap::Win32RootFolderPicker,
                        ));
                        let _ = ready.send_event(UserEvent::Ready(state.auth.clone()));
                        Ok(state)
                    },
                    stop,
                )
                .map_err(|err| err.to_string())
            }))
            .unwrap_or_else(|_| Err("The server stopped unexpectedly.".into()));
            let _ = proxy.send_event(UserEvent::ServerEnded(ended.err()));
        }
    });
    if !has_flag("--background") {
        send_later(&proxy, SHOW_ANYWAY, UserEvent::ShowAnyway);
    }
    let check = checking.then(|| check::Check::start(&proxy));

    let mut shell = Shell {
        drive,
        port: addr.port(),
        proxy,
        browser: Some(browser),
        profile,
        window,
        viewers,
        tray,
        state,
        config,
        auth: None,
        stop,
        server,
        check,
        shown: false,
        quitting: false,
        _instance: instance,
    };
    shell.save();
    event_loop.run(move |event, target, control_flow| {
        if !matches!(*control_flow, ControlFlow::ExitWithCode(_)) {
            *control_flow = ControlFlow::Wait;
        }
        match event {
            // Its files are on the same drive, so it ends too. The drive's own event follows.
            Event::UserEvent(UserEvent::BrowserEnded) if shell.drive.is_gone() => {}
            Event::UserEvent(UserEvent::BrowserEnded) if !shell.quitting => {
                let opener = view::viewer_opener(target, &shell.proxy, &shell.viewers, shell.port);
                shell.reopen_browser(opener);
            }
            Event::UserEvent(event) => {
                if let Some(code) = shell.handle(event) {
                    *control_flow = ControlFlow::ExitWithCode(code);
                }
            }
            Event::WindowEvent {
                window_id, event, ..
            } => shell.window_event(window_id, &event),
            Event::LoopDestroyed => shell.finish(),
            _ => {}
        }
    })
}

fn send_later(proxy: &EventLoopProxy<UserEvent>, after: Duration, event: UserEvent) {
    let proxy = proxy.clone();
    thread::spawn(move || {
        thread::sleep(after);
        let _ = proxy.send_event(event);
    });
}

impl Shell {
    /// Returns the exit code when the application is done.
    fn handle(&mut self, event: UserEvent) -> Option<i32> {
        match event {
            UserEvent::Tray(Command::Open) if !self.quitting => self.open(),
            UserEvent::Tray(Command::Quit) => self.quit(),
            UserEvent::Tray(Command::KeepRunning(keep)) => {
                self.state.quit_on_close = !keep;
                self.save();
            }
            UserEvent::Ready(auth) => self.auth = Some(auth),
            UserEvent::PageLoaded if !has_flag("--background") => self.show_first(),
            UserEvent::ShowAnyway => self.show_first(),
            UserEvent::Background(colour) => {
                self.state.background = Some(colour);
                let theme = view::theme(colour);
                self.window.set_theme(Some(theme));
                for viewer in self.viewers.borrow().values() {
                    viewer.window.set_theme(Some(theme));
                }
            }
            UserEvent::SignedOut => self.sign_in(),
            UserEvent::Fullscreen(id, on) => {
                let screen = || on.then_some(Fullscreen::Borderless(None));
                if id == self.window.id() {
                    self.window.set_fullscreen(screen());
                } else if let Some(viewer) = self.viewers.borrow().get(&id) {
                    viewer.window.set_fullscreen(screen());
                }
            }
            UserEvent::PlaceChanged => self.remember_place(),
            UserEvent::ViewerTitle(id, title) => {
                if let Some(viewer) = self.viewers.borrow().get(&id) {
                    viewer.window.set_title(&title);
                }
            }
            UserEvent::ViewerClosed(id) => self.close_viewer(id),
            UserEvent::Check(check::Event::Maximised) => {
                let place = self.state.maximised.then_some(self.state.place);
                if self
                    .check
                    .as_ref()
                    .is_some_and(|check| check.place_is_kept(place))
                {
                    self.quit();
                } else {
                    return Some(1);
                }
            }
            UserEvent::Check(event) => {
                let browser = self.browser.as_ref();
                let done = self
                    .check
                    .as_mut()
                    .and_then(|check| check.advance(event, browser, &self.viewers));
                match done {
                    Some(true) => {
                        if let Some(check) = &mut self.check {
                            check.maximise(&self.window, self.state.place);
                        }
                    }
                    Some(false) => return Some(1),
                    None => {}
                }
            }
            UserEvent::ServerEnded(None) if self.quitting => return Some(0),
            UserEvent::DriveGone(_) if self.quitting => return Some(1),
            UserEvent::DriveGone(text) => {
                if self.check.is_some() {
                    println!("Error: {text}");
                } else {
                    message(
                        &format!("BinDiggity has to close.\n\n{text}"),
                        MB_OK | MB_ICONERROR,
                    );
                }
                return Some(1);
            }
            // The drive's own event follows and says what happened.
            UserEvent::ServerEnded(_) if self.drive.is_gone() => {}
            UserEvent::ServerEnded(reason) => {
                let reason = reason.unwrap_or_else(|| "The server stopped.".into());
                tracing::error!(reason, "the server ended");
                if self.check.is_some() {
                    println!("Error: {reason}");
                } else {
                    let logs = self.config.with_file_name("logs");
                    let text = format!(
                        "BinDiggity has to close.\n\n{reason}\n\nThe log files are in {}.",
                        logs.display()
                    );
                    message(&text, MB_OK | MB_ICONERROR);
                }
                return Some(1);
            }
            UserEvent::GiveUp => {
                tracing::warn!("the server did not end in time; exiting anyway");
                return Some(0);
            }
            _ => {}
        }
        None
    }

    fn window_event(&mut self, id: WindowId, event: &WindowEvent) {
        if id != self.window.id() {
            if matches!(event, WindowEvent::CloseRequested) {
                self.close_viewer(id);
            }
            return;
        }
        match event {
            WindowEvent::CloseRequested => self.close(),
            // Looked at later: when Windows maximises the window, it reports the new place
            // before the window counts as maximised.
            WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
                let _ = self.proxy.send_event(UserEvent::PlaceChanged);
            }
            _ => {}
        }
    }

    fn show_first(&mut self) {
        if !self.shown {
            self.open();
        }
    }

    fn open(&mut self) {
        let first = !std::mem::replace(&mut self.shown, true);
        if let Some(browser) = &self.browser {
            browser.show(true);
        }
        self.window.set_visible(true);
        if first && self.state.maximised {
            self.window.set_maximized(true);
        }
        if self.window.is_minimized() {
            self.window.set_minimized(false);
        }
        self.window.set_focus();
        // Opening it again after signing out signs in again, as a new start does.
        if let (Some(browser), Some(_), false) = (&self.browser, &self.auth, first) {
            browser.report_signed_out(&self.proxy);
        }
    }

    fn close(&mut self) {
        // Without the icon there would be no way back to a hidden window.
        if self.state.quit_on_close || !self.tray.is_shown() {
            self.quit();
            return;
        }
        if let Some(browser) = &self.browser {
            browser.pause_media();
            browser.show(false);
        }
        self.window.set_visible(false);
        if !std::mem::replace(&mut self.state.told_about_tray, true) {
            self.tray.notify(
                "BinDiggity is still running",
                "Crawls and downloads continue. To end it, choose Quit in this icon's menu.",
            );
        }
        self.save();
    }

    fn close_viewer(&mut self, id: WindowId) {
        // Taken out first: closing a browser handles other events meanwhile.
        let viewer = self.viewers.borrow_mut().remove(&id);
        drop(viewer);
    }

    fn quit(&mut self) {
        if std::mem::replace(&mut self.quitting, true) {
            return;
        }
        // First: hiding the window can already wait for a browser that is stuck.
        limit::quitting(self.stop.clone());
        self.save();
        self.window.set_visible(false);
        self.close_browsers();
        tracing::info!("the browsers are closed");
        self.auth = None;
        self.stop.stop();
        send_later(&self.proxy, QUIT_TIMEOUT, UserEvent::GiveUp);
    }

    /// The server waits for open connections, so the pages go first.
    fn close_browsers(&mut self) {
        let viewers = std::mem::take(&mut *self.viewers.borrow_mut());
        drop(viewers);
        self.browser = None;
    }

    fn sign_in(&self) {
        let code = self
            .auth
            .as_ref()
            .and_then(|auth| auth.renew_bootstrap_nonce());
        if let (Some(code), Some(browser)) = (code, &self.browser) {
            browser.sign_in(self.port, &code);
        }
    }

    /// WebView2 runs in processes of its own. If they end, the session cookie is gone too.
    fn reopen_browser(&mut self, opener: view::Opener) {
        tracing::warn!("the browser process ended; opening the window again");
        self.close_browsers();
        let code = self
            .auth
            .as_ref()
            .and_then(|auth| auth.renew_bootstrap_nonce())
            .unwrap_or_default();
        match Browser::open(
            &self.window,
            &self.profile,
            self.port,
            &code,
            self.state.background,
            &self.proxy,
            opener,
        ) {
            Ok(browser) => {
                browser.show(self.window.is_visible());
                self.browser = Some(browser);
            }
            Err(err) => {
                tracing::error!(error = %err, "unable to open the window again");
                self.quit();
            }
        }
    }

    fn remember_place(&mut self) {
        if !self.shown
            || !self.window.is_visible()
            || self.window.is_minimized()
            || self.window.fullscreen().is_some()
        {
            return;
        }
        self.state.maximised = self.window.is_maximized();
        if self.state.maximised {
            return;
        }
        if let Ok(position) = self.window.outer_position() {
            let size = self.window.inner_size();
            self.state.place = Some(Place {
                x: position.x,
                y: position.y,
                width: size.width,
                height: size.height,
            });
        }
    }

    fn save(&self) {
        if let Err(err) = self.state.save(&self.config) {
            tracing::warn!(error = %err, "unable to save the window settings");
        }
    }

    /// Also reached when the user signs out of Windows or shuts it down.
    /// The process then exits without dropping anything.
    fn finish(&mut self) {
        if !std::mem::replace(&mut self.quitting, true) {
            limit::quitting(self.stop.clone());
        }
        self.save();
        self.tray.remove_icon();
        self.close_browsers();
        self.stop.stop();
        let started = Instant::now();
        while !self.server.is_finished() && started.elapsed() < LAST_WAIT {
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Every address that the window may show starts with this.
fn origin(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}
