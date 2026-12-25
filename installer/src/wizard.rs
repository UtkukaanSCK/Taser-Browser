//! The wizard window: one tao window with one webview showing
//! installer/ui/setup.html. As in Taser, Rust decides and the page draws:
//! `page::Wizard` holds every answer, the page gets it as JSON
//! (`xbSetup.show(view)`) and sends back short commands (`page::Cmd`).
//!
//! The page is served from memory on its own `setup://` protocol with the
//! same strict CSP as Taser's UI, may not leave that origin, and its
//! WebView2 data lives in a temporary folder removed on exit.

use crate::browsers;
use crate::i18n;
use crate::install::{self, Failure};
use crate::page::{Cmd, Effect, Wizard};
use crate::paths::Paths;
use crate::system;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::{Window, WindowBuilder};
use wry::http::{Request, Response, header};
use wry::{WebContext, WebView, WebViewBuilder};

const PROTOCOL: &str = "setup";
const START_URL: &str = "setup://ui/setup.html";
/// wry serves `setup://ui/` as `http://setup.ui/` on Windows.
const ORIGIN: &str = "http://setup.ui/";

const SETUP_HTML: &str = include_str!("../ui/setup.html");
const SETUP_JS: &str = include_str!("../ui/setup.js");
/// Taser's own `xbT` (see `i18n.rs`), served as it is.
const I18N_JS: &str = include_str!("../../ui/js/i18n.js");
const APP_CSS: &str = include_str!("../../ui/dist/app.css");
const LOGO_PNG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/logo.png"));

/// Taser's UI policy: no network, no inline script, no eval, no frames.
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
                   connect-src 'none'; font-src 'none'; media-src 'none'; object-src 'none'; \
                   frame-src 'none'; worker-src 'none'; base-uri 'none'; form-action 'none'; \
                   frame-ancestors 'none'";

/// Windows' Default apps page, opened at Taser's entry.
const DEFAULT_APPS: &str = "ms-settings:defaultapps?registeredAppUser=Taser";

#[derive(Debug)]
enum UserEvent {
    Cmd(Cmd),
    Progress(usize),
    Installed(Result<Vec<install::Note>, Failure>),
}

const HTML: &str = "text/html; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";

/// The body and type of what the page may ask for; the page and its strings
/// are made when asked, in the language in use.
fn asset(path: &str) -> Option<(Cow<'static, [u8]>, &'static str)> {
    Some(match path {
        "/setup.html" => (i18n::render_page(SETUP_HTML).into_bytes().into(), HTML),
        "/strings.js" => (i18n::script().into_bytes().into(), JS),
        "/i18n.js" => (Cow::Borrowed(I18N_JS.as_bytes()), JS),
        "/setup.js" => (Cow::Borrowed(SETUP_JS.as_bytes()), JS),
        "/app.css" => (Cow::Borrowed(APP_CSS.as_bytes()), "text/css; charset=utf-8"),
        "/logo.png" => (Cow::Borrowed(LOGO_PNG), "image/png"),
        _ => return None,
    })
}

fn serve(req: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let builder = Response::builder()
        .header(header::CONTENT_SECURITY_POLICY, CSP)
        .header("X-Content-Type-Options", "nosniff")
        .header(header::CACHE_CONTROL, "no-store");
    let found = (req.method() == "GET").then(|| asset(req.uri().path())).flatten();
    match found {
        Some((body, mime)) => builder.header(header::CONTENT_TYPE, mime).body(body),
        None => builder.status(404).body(Cow::Borrowed(&b""[..])),
    }
    .unwrap_or_else(|_| Response::new(Cow::Borrowed(&b""[..])))
}

/// The command a message from page `origin` asks for, if it may.
fn ipc_command(origin: &str, body: &str) -> Option<Cmd> {
    if !origin.starts_with(ORIGIN) {
        return None;
    }
    Cmd::parse(body)
}

/// The wizard's own WebView2 data folder (cookies, caches): per process,
/// under %TEMP%, removed when the wizard closes.
fn data_dir() -> PathBuf {
    std::env::temp_dir().join(format!("TaserSetup-{}", std::process::id()))
}

/// Microsoft's link to the WebView2 Runtime's Evergreen Bootstrapper (about
/// 2 MB, signed by Microsoft), the one its download page gives. Setup never
/// fetches it: it is opened in the browser only when the user says Yes.
const RUNTIME_DOWNLOAD: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";

/// The privacy section of Taser's docs, linked from the Privacy page and
/// opened in the browser.
pub const PRIVACY_DOC: &str =
    "https://github.com/UtkukaanSCK/Taser-Browser/blob/master/docs/privacy-and-security.md#privacy";

/// What the WebView2 Runtime version check said.
#[derive(Debug, PartialEq)]
enum Runtime {
    Found,
    /// Not installed: Setup stops before any window.
    Missing,
    /// The check itself failed (access, policy…): Setup tries the webview
    /// anyway, and offers the download only if that fails too.
    Unknown,
}

/// Reads `GetAvailableCoreWebView2BrowserVersionString` (through
/// `wry::webview_version`). Microsoft: an empty version, 0.0.0.0 or
/// `HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)` means not installed.
fn runtime(version: &wry::Result<String>) -> Runtime {
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    match version {
        Ok(v) if v.trim().is_empty() || v.trim() == "0.0.0.0" => Runtime::Missing,
        Ok(_) => Runtime::Found,
        Err(wry::Error::WebView2Error(webview2_com::Error::WindowsError(e)))
            if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() =>
        {
            Runtime::Missing
        }
        Err(_) => Runtime::Unknown,
    }
}

/// The WebView2 Runtime is or may be missing (`why` says what showed it):
/// says so and offers Microsoft's download in the browser.
fn offer_runtime(why: &str) {
    let text = i18n::tf("runtime.offer", &[("why", why)]);
    if system::ask(&text, false) && !system::open(RUNTIME_DOWNLOAD) {
        log!("could not open {RUNTIME_DOWNLOAD}");
        system::tell_error(&i18n::tf("runtime.link-failed", &[("link", RUNTIME_DOWNLOAD)]));
    }
}

/// Runs the wizard until it closes; the process exit code.
pub fn run(paths: Paths) -> i32 {
    // Before any window: the wizard's pages need the runtime too.
    let version = wry::webview_version();
    match runtime(&version) {
        Runtime::Found => {}
        Runtime::Missing => {
            log!("no WebView2 Runtime: {version:?}");
            offer_runtime(i18n::t("runtime.missing"));
            return 5;
        }
        Runtime::Unknown => log!("WebView2 Runtime version check failed, trying anyway: {version:?}"),
    }
    let browsers = browsers::local_app_data().map(|d| browsers::found(&d)).unwrap_or_default();
    let mut wizard = Wizard::new(install::current_choices(&paths), install::installed(&paths)).with_browsers(browsers);
    let dir = paths.dir.display().to_string();

    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = match WindowBuilder::new()
        .with_title(i18n::t("app.title"))
        .with_inner_size(LogicalSize::new(600.0, 520.0))
        .with_resizable(false)
        .with_maximizable(false)
        .with_visible(false)
        .with_window_icon(icon())
        .build(&event_loop)
    {
        Ok(w) => w,
        Err(e) => {
            system::tell_error(&i18n::tf("error.window", &[("reason", &e.to_string())]));
            return 5;
        }
    };
    center(&window);

    let data = data_dir();
    let mut context = WebContext::new(Some(data.clone()));
    let webview = match build_webview(&window, &mut context, &proxy) {
        Ok(w) => w,
        Err(e) => {
            offer_runtime(&i18n::tf("runtime.unusable", &[("reason", &e.to_string())]));
            return 5;
        }
    };
    window.set_visible(true);

    let mut code = 0;
    let mut launch = None;
    event_loop.run_return(|event, _, flow| {
        *flow = ControlFlow::Wait;
        let draw = |w: &Wizard| {
            if let Ok(json) = serde_json::to_string(&w.view(&dir, install::VERSION)) {
                let _ = webview.evaluate_script(&format!("window.xbSetup && xbSetup.show({json})"));
            }
        };
        match event {
            Event::NewEvents(StartCause::Init) => {}
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                if wizard.may_close() {
                    *flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(UserEvent::Progress(step)) => {
                wizard.progressed(step);
                draw(&wizard);
            }
            Event::UserEvent(UserEvent::Installed(result)) => {
                if let Err(f) = &result {
                    eprintln!("taser-setup: install failed: {f:?}");
                    code = 5;
                }
                wizard.finished(result);
                draw(&wizard);
            }
            Event::UserEvent(UserEvent::Cmd(cmd)) => match wizard.apply(cmd) {
                Effect::None => {}
                Effect::Redraw => draw(&wizard),
                Effect::StartInstall(choices) => {
                    draw(&wizard);
                    start_install(paths.clone(), choices, proxy.clone());
                }
                Effect::Close => {
                    code = 1;
                    *flow = ControlFlow::Exit;
                }
                Effect::Finish { launch: l } => {
                    launch = l.then(|| paths.exe());
                    *flow = ControlFlow::Exit;
                }
                Effect::OpenDefaultApps => {
                    if !cfg!(feature = "selftest") && !system::open(DEFAULT_APPS) {
                        log!("could not open {DEFAULT_APPS}");
                    }
                }
                Effect::OpenPrivacyDoc => {
                    if !cfg!(feature = "selftest") && !system::open(PRIVACY_DOC) {
                        log!("could not open {PRIVACY_DOC}");
                        system::tell_error(&i18n::tf("runtime.link-failed", &[("link", PRIVACY_DOC)]));
                    }
                }
            },
            _ => {}
        }
    });
    drop(webview);
    drop(window);
    drop(context);
    if let Some(exe) = launch
        && !cfg!(feature = "selftest")
    {
        start_taser(&exe);
    }
    let _ = install::remove_dir_retrying(&data);
    code
}

fn build_webview(window: &Window, context: &mut WebContext, proxy: &EventLoopProxy<UserEvent>) -> wry::Result<WebView> {
    let p = proxy.clone();
    let background = if window.theme() == tao::window::Theme::Dark { (38, 38, 38, 255) } else { (255, 255, 255, 255) };
    let builder = WebViewBuilder::new_with_web_context(context)
        .with_custom_protocol(PROTOCOL.into(), |_, req| serve(&req))
        .with_url(START_URL)
        .with_background_color(background)
        .with_ipc_handler(move |req: Request<String>| {
            if let Some(cmd) = ipc_command(&req.uri().to_string(), req.body()) {
                let _ = p.send_event(UserEvent::Cmd(cmd));
            }
        })
        .with_navigation_handler(|url| url.starts_with(ORIGIN))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_hotkeys_zoom(false);
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        builder.with_browser_accelerator_keys(false).with_default_context_menus(cfg!(debug_assertions))
    };
    builder.build(window)
}

fn start_install(paths: Paths, choices: crate::choices::Choices, proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        let result = install::install(&paths, &choices, |step| {
            let _ = proxy.send_event(UserEvent::Progress(step));
        });
        let _ = proxy.send_event(UserEvent::Installed(result));
    });
}

fn start_taser(exe: &Path) {
    let mut cmd = std::process::Command::new(exe);
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    if let Err(e) = cmd.spawn() {
        eprintln!("taser-setup: could not start {}: {e}", exe.display());
    }
}

/// The window icon: the exe's own (resource 1, from assets/taser.ico).
fn icon() -> Option<tao::window::Icon> {
    #[cfg(windows)]
    {
        use tao::platform::windows::IconExtWindows;
        tao::window::Icon::from_resource(1, None).ok()
    }
    #[cfg(not(windows))]
    None
}

fn center(window: &Window) {
    let Some(monitor) = window.current_monitor().or_else(|| window.primary_monitor()) else { return };
    let (area, size) = (monitor.size(), window.outer_size());
    let origin = monitor.position();
    let x = origin.x + (i64::from(area.width) - i64::from(size.width)).max(0) as i32 / 2;
    let y = origin.y + (i64::from(area.height) - i64::from(size.height)).max(0) as i32 / 2;
    window.set_outer_position(PhysicalPosition::new(x, y));
}

/// WebView2's processes may hold files for a moment after the webview is
/// gone: a few tries, then leave it (it is under %TEMP%).
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_runtime_is_found_only_by_a_real_version() {
        use windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_FILE_NOT_FOUND};
        let failed = |code: windows::core::HRESULT| -> wry::Result<String> {
            Err(webview2_com::Error::WindowsError(windows::core::Error::from_hresult(code)).into())
        };
        assert_eq!(runtime(&Ok("158.0.4370.61".into())), Runtime::Found);
        for none in ["", "  ", "0.0.0.0"] {
            assert_eq!(runtime(&Ok(none.into())), Runtime::Missing, "{none:?}");
        }
        assert_eq!(runtime(&failed(ERROR_FILE_NOT_FOUND.to_hresult())), Runtime::Missing);
        // Any other failure lets Setup try the webview.
        assert_eq!(runtime(&failed(E_ACCESSDENIED)), Runtime::Unknown);
        // Needs a machine with the WebView2 Runtime installed, as Taser's
        // development and CI machines have.
        let here = wry::webview_version();
        assert_eq!(runtime(&here), Runtime::Found, "this machine has no WebView2 Runtime: {here:?}");
    }

    #[test]
    fn serves_its_assets_with_the_csp_only() {
        for (path, mime) in [
            ("/setup.html", "text/html; charset=utf-8"),
            ("/setup.js", "text/javascript; charset=utf-8"),
            ("/strings.js", "text/javascript; charset=utf-8"),
            ("/i18n.js", "text/javascript; charset=utf-8"),
            ("/app.css", "text/css; charset=utf-8"),
            ("/logo.png", "image/png"),
        ] {
            let req = Request::builder().uri(format!("setup://ui{path}")).body(Vec::new()).unwrap();
            let res = serve(&req);
            assert_eq!(res.status(), 200, "{path}");
            assert_eq!(res.headers()[header::CONTENT_TYPE], mime);
            assert_eq!(res.headers()[header::CONTENT_SECURITY_POLICY], CSP);
            assert!(!res.body().is_empty(), "{path}");
        }
        let req = Request::builder().uri("setup://ui/../Cargo.toml").body(Vec::new()).unwrap();
        assert_eq!(serve(&req).status(), 404);
        let req = Request::builder().method("POST").uri("setup://ui/setup.html").body(Vec::new()).unwrap();
        assert_eq!(serve(&req).status(), 404);
        assert!(LOGO_PNG.starts_with(b"\x89PNG"));
    }

    #[test]
    fn the_page_is_served_in_its_language_with_its_strings_first() {
        let (html, _) = asset("/setup.html").expect("served");
        let html = String::from_utf8(html.into_owned()).unwrap();
        assert!(!html.contains("{{"), "a place is left over");
        assert!(html.contains("<title>Taser Setup</title>"));
        // The scripts run in this order (all `defer`): the strings, `xbT`, the page.
        let order: Vec<usize> =
            ["/strings.js", "/i18n.js", "/setup.js"].iter().map(|s| html.find(s).unwrap()).collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
        let (strings, _) = asset("/strings.js").expect("served");
        assert!(String::from_utf8_lossy(&strings).contains("\"app.title\":\"Taser Setup\""));
    }

    #[test]
    fn only_its_own_page_is_heard() {
        assert_eq!(ipc_command("http://setup.ui/setup.html", "next"), Some(Cmd::Next));
        assert_eq!(ipc_command("https://setup.ui/setup.html", "next"), None);
        assert_eq!(ipc_command("http://setup.ui.evil.example/", "next"), None);
        assert_eq!(ipc_command("http://xb.ui/index.html", "next"), None);
        assert_eq!(ipc_command("http://setup.ui/setup.html", "rm -rf"), None);
    }

    #[test]
    fn the_page_sends_only_known_commands() {
        // Every command string in setup.js parses (the `+ value` forms are
        // checked with each value the page can send).
        for cmd in ["ready", "next", "back", "cancel", "install", "finish", "default-apps"] {
            assert!(SETUP_JS.contains(&format!("\"{cmd}\"")), "{cmd} not in setup.js");
            assert!(Cmd::parse(cmd).is_some(), "{cmd}");
        }
    }
}
