//! The windows and the WebView2 browsers inside them.
use super::{TITLE, Theme, UserEvent, Window, WindowId, limit, origin};
use crate::{
    allows_webview_request,
    app::AppResult,
    file_opener::open_page,
    shell_state::{Place, ShellState, is_dark, parse_colour},
};
use bindiggity_server::about_api::is_link;
use std::{cell::RefCell, collections::HashMap, path::Path, rc::Rc, thread};
use tao::{
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event_loop::{EventLoopProxy, EventLoopWindowTarget},
    platform::windows::IconExtWindows,
    window::{Icon, WindowBuilder},
};
use webview2_com::{
    ContainsFullScreenElementChangedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED, ICoreWebView2,
    },
    ProcessFailedEventHandler, WindowCloseRequestedEventHandler,
};
use windows_sys::Win32::{
    Foundation::RECT,
    UI::WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW},
};
use wry::{
    NewWindowFeatures, NewWindowResponse, PageLoadEvent, WebContext, WebView, WebViewBuilder,
    WebViewBuilderExtWindows, WebViewExtWindows,
};

/// The first two groups are wry's own defaults: no hover menu, no SmartScreen lookups, and
/// playback without a click, because a detached viewer goes on playing. The rest keeps the
/// browser from contacting anything except this computer. `msOneAuthWAM` is Edge's sign-in to
/// Microsoft accounts: it opens a connection a few seconds after every start, and it does not
/// use the browser's network code, so the switches below do not reach it.
const BROWSER_ARGUMENTS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,\
     msOneAuthWAM \
     --autoplay-policy=no-user-gesture-required \
     --disable-background-networking --disable-component-update --disable-domain-reliability \
     --no-pings --no-proxy-server \
     --host-resolver-rules=\"MAP * ~NOTFOUND, EXCLUDE 127.0.0.1\"";

/// Tells the window the skin's background colour, for the title bar and the next start.
const REPORT_BACKGROUND: &str = r#"addEventListener("DOMContentLoaded", () => {
    let last;
    const tell = () => {
        const colour = getComputedStyle(document.body).backgroundColor;
        if (colour !== last) window.ipc.postMessage(last = colour);
    };
    new MutationObserver(() => setTimeout(tell)).observe(document.documentElement, { attributes: true });
    tell();
});"#;

pub(super) type Viewers = Rc<RefCell<HashMap<WindowId, Viewer>>>;
pub(super) type Opener = Box<dyn Fn(String, NewWindowFeatures) -> NewWindowResponse>;

/// Fields drop in this order: the browser goes before its window.
pub(super) struct Viewer {
    pub web: WebView,
    pub window: Window,
}

pub(super) struct Browser {
    pub web: WebView,
    _context: WebContext,
}

/// The skins' own colours are not known before the first page.
fn first_background() -> [u8; 3] {
    [0xf2, 0xf3, 0xf8]
}

pub(super) fn theme(background: [u8; 3]) -> Theme {
    if is_dark(background) {
        Theme::Dark
    } else {
        Theme::Light
    }
}

fn icon() -> Option<Icon> {
    Icon::from_resource(1, None).ok()
}

fn work_area() -> Option<Place> {
    let mut area = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: this action writes one RECT.
    let known = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut area).cast(), 0) };
    (known != 0).then(|| Place {
        x: area.left,
        y: area.top,
        width: (area.right - area.left).max(0) as u32,
        height: (area.bottom - area.top).max(0) as u32,
    })
}

/// Not visible yet: it appears with its first page.
pub(super) fn main_window(
    target: &EventLoopWindowTarget<UserEvent>,
    state: &ShellState,
) -> AppResult<Window> {
    let screens: Vec<Place> = target
        .available_monitors()
        .map(|screen| Place {
            x: screen.position().x,
            y: screen.position().y,
            width: screen.size().width,
            height: screen.size().height,
        })
        .collect();
    let scale = target
        .primary_monitor()
        .map_or(1.0, |screen| screen.scale_factor());
    let area = work_area().or(screens.first().copied()).unwrap_or(Place {
        x: 0,
        y: 0,
        width: 1280,
        height: 720,
    });
    let place = state.place_on(&screens, area, scale);
    let [red, green, blue] = state.background.unwrap_or_else(first_background);
    Ok(WindowBuilder::new()
        .with_title(TITLE)
        .with_window_icon(icon())
        .with_visible(false)
        .with_position(PhysicalPosition::new(place.x, place.y))
        .with_inner_size(PhysicalSize::new(place.width, place.height))
        .with_min_inner_size(LogicalSize::new(480.0, 480.0))
        .with_background_color((red, green, blue, 255))
        .with_theme(state.background.map(theme))
        .build(target)?)
}

fn send(proxy: &EventLoopProxy<UserEvent>, event: UserEvent) {
    let _ = proxy.send_event(event);
}

/// What the main window and the viewers have in common.
fn configure<'a>(
    builder: WebViewBuilder<'a>,
    port: u16,
    background: [u8; 3],
) -> WebViewBuilder<'a> {
    let [red, green, blue] = background;
    builder
        .with_navigation_handler(move |uri| {
            let allowed = allows_webview_request(&uri, port);
            if !allowed {
                tracing::warn!("the window refused to leave the application");
            }
            allowed
        })
        .with_background_color((red, green, blue, 255))
        .with_general_autofill_enabled(false)
        .with_hotkeys_zoom(true)
        .with_devtools(cfg!(debug_assertions))
        .with_additional_browser_args(BROWSER_ARGUMENTS)
}

fn follow_fullscreen(
    web: &ICoreWebView2,
    id: WindowId,
    proxy: &EventLoopProxy<UserEvent>,
) -> AppResult<()> {
    let proxy = proxy.clone();
    let handler = ContainsFullScreenElementChangedEventHandler::create(Box::new(move |web, _| {
        if let Some(web) = web {
            let mut on = Default::default();
            // SAFETY: `on` outlives the call.
            unsafe { web.ContainsFullScreenElement(&mut on)? };
            send(&proxy, UserEvent::Fullscreen(id, on.as_bool()));
        }
        Ok(())
    }));
    // SAFETY: called on the browser's own thread.
    unsafe { web.add_ContainsFullScreenElementChanged(&handler, &mut Default::default())? };
    Ok(())
}

impl Browser {
    pub fn open(
        window: &Window,
        profile: &Path,
        port: u16,
        code: &str,
        background: Option<[u8; 3]>,
        proxy: &EventLoopProxy<UserEvent>,
        opener: Opener,
    ) -> AppResult<Self> {
        // The browser keeps its data inside the private data folder.
        let _limit = limit::opening("main window");
        let mut context = WebContext::new(Some(profile.to_owned()));
        let (loaded, colours) = (proxy.clone(), proxy.clone());
        let web = configure(
            WebViewBuilder::new_with_web_context(&mut context),
            port,
            background.unwrap_or_else(first_background),
        )
        .with_url(start_address(port, code))
        .with_initialization_script_for_main_only(REPORT_BACKGROUND, true)
        .with_ipc_handler(move |request| {
            if let Some(colour) = parse_colour(request.body()) {
                send(&colours, UserEvent::Background(colour));
            }
        })
        .with_on_page_load_handler(move |event, _| {
            if matches!(event, PageLoadEvent::Finished) {
                send(&loaded, UserEvent::PageLoaded);
            }
        })
        .with_new_window_req_handler(opener)
        .build(window)
        .map_err(|err| {
            format!(
                "The window needs Microsoft Edge WebView2, which is part of Windows 11. If it is \
                 missing, get the Evergreen Runtime from \
                 https://developer.microsoft.com/microsoft-edge/webview2.\n\n{err}"
            )
        })?;
        let core = web.webview();
        follow_fullscreen(&core, window.id(), proxy)?;
        let failed = proxy.clone();
        let handler = ProcessFailedEventHandler::create(Box::new(move |web, args| {
            let mut kind = Default::default();
            if let Some(args) = args {
                // SAFETY: `kind` outlives the call.
                unsafe { args.ProcessFailedKind(&mut kind)? };
            }
            if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                send(&failed, UserEvent::BrowserEnded);
            } else if let (COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED, Some(web)) =
                (kind, web)
            {
                // SAFETY: called on the browser's own thread.
                unsafe { web.Reload()? };
            }
            Ok(())
        }));
        // SAFETY: called on the browser's own thread.
        unsafe { core.add_ProcessFailed(&handler, &mut Default::default())? };
        Ok(Self {
            web,
            _context: context,
        })
    }

    pub fn show(&self, visible: bool) {
        let _ = self.web.set_visible(visible);
        if visible {
            let _ = self.web.focus();
        }
    }

    /// A hidden window must not go on playing sound.
    pub fn pause_media(&self) {
        let _ = self.web.evaluate_script(
            "document.querySelectorAll('video, audio').forEach(media => media.pause())",
        );
    }

    pub fn report_signed_out(&self, proxy: &EventLoopProxy<UserEvent>) {
        let proxy = proxy.clone();
        let _ = self.web.evaluate_script_with_callback(
            "!!document.querySelector('.auth-gate form')",
            move |answer| {
                if answer == "true" {
                    send(&proxy, UserEvent::SignedOut);
                }
            },
        );
    }

    pub fn sign_in(&self, port: u16, code: &str) {
        // Only the fragment differs from the address on show, which alone would load nothing.
        let _ = self.web.evaluate_script(&format!(
            "location.replace({:?}); location.reload()",
            start_address(port, code)
        ));
    }
}

/// The code is in the fragment, which is never sent. The page removes it.
fn start_address(port: u16, code: &str) -> String {
    format!("{}/#bootstrap={code}", origin(port))
}

/// Opens the application's detached viewer in a window of its own, and the links of the About
/// page in the web browser. Nothing else opens.
pub(super) fn viewer_opener(
    target: &EventLoopWindowTarget<UserEvent>,
    proxy: &EventLoopProxy<UserEvent>,
    viewers: &Viewers,
    port: u16,
) -> Opener {
    let (target, proxy, viewers) = (target.clone(), proxy.clone(), viewers.clone());
    Box::new(move |uri, features| {
        if is_link(&uri) {
            // Windows can take seconds to start a browser, and the window must not wait for it.
            thread::spawn(move || {
                if let Err(err) = open_page(&uri) {
                    tracing::warn!(error = %err, "Windows could not open a page in the browser");
                }
            });
            return NewWindowResponse::Deny;
        }
        if !uri.starts_with(&format!("{}/viewer#", origin(port))) {
            return NewWindowResponse::Deny;
        }
        match open_viewer(&target, &proxy, port, features) {
            Ok(viewer) => {
                let webview = viewer.web.webview();
                viewers.borrow_mut().insert(viewer.window.id(), viewer);
                NewWindowResponse::Create { webview }
            }
            Err(err) => {
                tracing::warn!(error = %err, "unable to open a viewer window");
                NewWindowResponse::Deny
            }
        }
    })
}

fn open_viewer(
    target: &EventLoopWindowTarget<UserEvent>,
    proxy: &EventLoopProxy<UserEvent>,
    port: u16,
    features: NewWindowFeatures,
) -> AppResult<Viewer> {
    let background = [0, 0, 0];
    let window = WindowBuilder::new()
        .with_title(TITLE)
        .with_window_icon(icon())
        .with_inner_size(features.size.unwrap_or(LogicalSize::new(1100.0, 760.0)))
        .with_min_inner_size(LogicalSize::new(320.0, 240.0))
        .with_background_color((0, 0, 0, 255))
        .with_theme(Some(theme(background)))
        .build(target)?;
    let id = window.id();
    let _limit = limit::opening("viewer");
    let titles = proxy.clone();
    let web = configure(WebViewBuilder::new(), port, background)
        .with_environment(features.opener.environment)
        .with_document_title_changed_handler(move |title| {
            send(&titles, UserEvent::ViewerTitle(id, title));
        })
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .build(&window)?;
    let core = web.webview();
    follow_fullscreen(&core, id, proxy)?;
    let closed = proxy.clone();
    let handler = WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
        send(&closed, UserEvent::ViewerClosed(id));
        Ok(())
    }));
    // SAFETY: called on the browser's own thread.
    unsafe { core.add_WindowCloseRequested(&handler, &mut Default::default())? };
    Ok(Viewer { web, window })
}
