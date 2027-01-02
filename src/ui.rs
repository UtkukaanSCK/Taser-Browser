//! The UI webview: embedded assets served over a private `xb://` protocol,
//! a strict CSP, and the only IPC channel the app listens to.

use crate::app::UserEvent;
use crate::commands::{ReaderCmd, UiCommand};
use crate::native::Proxy;
use crate::overlay::OverlayCmd;
use crate::settings::SettingsCmd;
#[cfg(windows)]
use crate::settings::WebRtc;
use crate::tabs::TabId;
use crate::win::WinId;
use std::borrow::Cow;
use tao::window::Window;
use wry::http::{Request, Response, header};
use wry::{Rect, WebContext, WebView, WebViewBuilder};

const PROTOCOL: &str = "xb";
pub const START_URL: &str = "xb://ui/index.html";
/// The popup surface's page (see `overlay`).
pub const OVERLAY_URL: &str = "xb://ui/overlay.html";
/// The settings tab's page (see `settings`; the tab's address is `url::SETTINGS_URL`).
pub const SETTINGS_URL: &str = "xb://ui/settings.html";
/// The reader view's page (see `reader`).
pub const READER_URL: &str = "xb://ui/reader.html";

const INDEX_HTML: &str = include_str!("../ui/index.html");
const I18N_JS: &str = include_str!("../ui/js/i18n.js");
const CORE_JS: &str = include_str!("../ui/js/core.js");
const STRIP_JS: &str = include_str!("../ui/js/strip.js");
const SUGGEST_JS: &str = include_str!("../ui/js/suggest.js");
const OVERLAY_HTML: &str = include_str!("../ui/overlay.html");
const SETTINGS_HTML: &str = include_str!("../ui/settings.html");
const READER_HTML: &str = include_str!("../ui/reader.html");
const READER_JS: &str = include_str!("../ui/js/reader.js");
const OVERLAY_JS: &str = include_str!("../ui/js/overlay.js");
const BOOKMARKS_JS: &str = include_str!("../ui/js/bookmarks.js");
const BAR_JS: &str = include_str!("../ui/js/bar.js");
const MENU_JS: &str = include_str!("../ui/js/menu.js");
const READING_JS: &str = include_str!("../ui/js/reading.js");
const SPACES_JS: &str = include_str!("../ui/js/spaces.js");
const SETTINGS_JS: &str = include_str!("../ui/js/settings.js");
const WALLPAPERS_JS: &str = include_str!("../ui/js/wallpapers.js");
const SECURITY_JS: &str = include_str!("../ui/js/security.js");
const WEBSTORE_JS: &str = include_str!("../ui/js/webstore.js");
const EXTASK_JS: &str = include_str!("../ui/js/extask.js");
const EXTENSIONS_JS: &str = include_str!("../ui/js/extensions.js");
const EXT_BUTTON_JS: &str = include_str!("../ui/js/ext-button.js");
const SITE_JS: &str = include_str!("../ui/js/site.js");
const UPDATE_JS: &str = include_str!("../ui/js/update.js");
const DOWNLOADS_JS: &str = include_str!("../ui/js/downloads.js");
const CUSTOMIZE_JS: &str = include_str!("../ui/js/customize.js");
const APP_CSS: &str = include_str!("../ui/dist/app.css");

/// No network, no inline script, no eval, no frames, no forms, no plugins.
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; \
                       connect-src 'none'; font-src 'none'; media-src 'none'; object-src 'none'; \
                       frame-src 'none'; worker-src 'none'; base-uri 'none'; form-action 'none'; \
                       frame-ancestors 'none'";

/// The UI page's real origin. wry maps `xb://ui/` to `http://xb.ui/` on
/// Windows and Android (`https` only with `with_https_scheme(true)`, which we
/// do not use); elsewhere it stays as is.
#[cfg(any(windows, target_os = "android"))]
const UI_ORIGIN: &str = "http://xb.ui/";
#[cfg(not(any(windows, target_os = "android")))]
const UI_ORIGIN: &str = "xb://ui/";

/// Whether `url` is on the UI page's origin (exactly; no other scheme).
pub fn is_ui_origin(url: &str) -> bool {
    url.starts_with(UI_ORIGIN)
}

/// URLs a content tab must never load: the UI origin, and host `xb.ui` under
/// any scheme (in a content webview that is a real network request, in the
/// profile the UI shares).
pub fn is_ui_url(url: &str) -> bool {
    is_ui_origin(url) || crate::url::host_of(url).as_deref() == Some("xb.ui")
}

/// WebView2 browser arguments for the one environment every webview shares.
/// wry's default is `--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection`
/// plus `--autoplay-policy=no-user-gesture-required`; we keep the two UI
/// tweaks (no "mini menu" on text selection) but leave SmartScreen on and
/// Chromium's default autoplay policy in place.
///
/// Keyboard Lock (`navigator.keyboard.lock()`) would let a fullscreen page
/// take Esc and F11 from the app, and Alt+Tab or the Windows key from the
/// system, while the strip is hidden. `SystemKeyboardLock` off keeps the
/// system keys out of its reach (Chromium then uses no OS keyboard hook);
/// the API itself has no switch (it is not a Blink runtime feature, so
/// `--disable-blink-features=KeyboardLock` does nothing), and content tabs
/// remove it with a script instead (`page_tools::NO_KEYBOARD_LOCK`).
///
/// `ParallelDownloading` fetches one large file over several connections;
/// without it the runtime uses one. Tried with runtime 159.0.4402.78 over
/// HTTP/1.1: a file of 50 MiB or more is split into three requests when the
/// server takes ranges and names the file's version, and the feature's
/// parameters changed nothing, so none are passed. Only the last
/// `--enable-features` of a command line counts, so another feature to turn
/// on goes into this list.
///
/// One setting adds a switch of its own to these: `webrtc_switch`.
#[cfg(windows)]
pub const BROWSER_ARGS: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,SystemKeyboardLock --enable-features=ParallelDownloading";

/// The switch for a choice of `WebRtc`; the standard one needs none. The
/// text is always one of these two, never anything read from a file. Tried
/// with runtime 159.0.4402.78: the first leaves a page only the public
/// address, the second no address and no UDP outside a proxy, both also after
/// the microphone was allowed and in a private window's profile. A value the
/// runtime does not know acts like no switch at all.
#[cfg(windows)]
fn webrtc_switch(webrtc: WebRtc) -> Option<&'static str> {
    match webrtc {
        WebRtc::Standard => None,
        WebRtc::HideLocal => Some("--webrtc-ip-handling-policy=default_public_interface_only"),
        WebRtc::ProxyOnly => Some("--webrtc-ip-handling-policy=disable_non_proxied_udp"),
    }
}

/// `BROWSER_ARGS` with the switch of the WebRTC setting.
#[cfg(windows)]
fn release_args(webrtc: WebRtc) -> String {
    match webrtc_switch(webrtc) {
        Some(switch) => format!("{BROWSER_ARGS} {switch}"),
        None => BROWSER_ARGS.to_string(),
    }
}

/// The WebView2 profile of the UI strip and the overlay. Content tabs use the
/// default profile, the only one extensions are ever added to: an extension
/// in the UI's profile could run a content script in the UI page and reach
/// its IPC (see `extensions`).
#[cfg(windows)]
pub const UI_PROFILE: &str = "XbUi";
/// The reader view's WebView2 profile, always InPrivate.
pub const READER_PROFILE: &str = "XbReader";

/// An embedded asset's text and type. The two pages are filled in with the
/// text of the language in use, and `strings.js` is that text itself
/// (`i18n`); the rest is served as it is.
fn asset(path: &str) -> Option<(Cow<'static, str>, &'static str)> {
    const HTML: &str = "text/html; charset=utf-8";
    const JS: &str = "text/javascript; charset=utf-8";
    Some(match path {
        "/" | "/index.html" => (crate::i18n::render_page(INDEX_HTML).into(), HTML),
        "/overlay.html" => (crate::i18n::render_page(OVERLAY_HTML).into(), HTML),
        "/settings.html" => (crate::i18n::render_page(SETTINGS_HTML).into(), HTML),
        "/reader.html" => (crate::i18n::render_page(READER_HTML).into(), HTML),
        "/js/reader.js" => (READER_JS.into(), JS),
        "/js/strings.js" => (crate::i18n::script().into(), JS),
        "/js/i18n.js" => (I18N_JS.into(), JS),
        "/js/core.js" => (CORE_JS.into(), JS),
        "/js/strip.js" => (STRIP_JS.into(), JS),
        "/js/suggest.js" => (SUGGEST_JS.into(), JS),
        "/js/overlay.js" => (OVERLAY_JS.into(), JS),
        "/js/bookmarks.js" => (BOOKMARKS_JS.into(), JS),
        "/js/bar.js" => (BAR_JS.into(), JS),
        "/js/menu.js" => (MENU_JS.into(), JS),
        "/js/reading.js" => (READING_JS.into(), JS),
        "/js/spaces.js" => (SPACES_JS.into(), JS),
        "/js/settings.js" => (SETTINGS_JS.into(), JS),
        "/js/wallpapers.js" => (WALLPAPERS_JS.into(), JS),
        "/js/security.js" => (SECURITY_JS.into(), JS),
        "/js/webstore.js" => (WEBSTORE_JS.into(), JS),
        "/js/extask.js" => (EXTASK_JS.into(), JS),
        "/js/extensions.js" => (EXTENSIONS_JS.into(), JS),
        "/js/ext-button.js" => (EXT_BUTTON_JS.into(), JS),
        "/js/site.js" => (SITE_JS.into(), JS),
        "/js/update.js" => (UPDATE_JS.into(), JS),
        "/js/downloads.js" => (DOWNLOADS_JS.into(), JS),
        "/js/customize.js" => (CUSTOMIZE_JS.into(), JS),
        "/app.css" => (APP_CSS.into(), "text/css; charset=utf-8"),
        // The theme colour and corners, over app.css; empty by default.
        "/theme.css" => (crate::theme::current().app_css().into(), "text/css; charset=utf-8"),
        _ => return None,
    })
}

fn serve(req: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let builder = Response::builder()
        .header(header::CONTENT_SECURITY_POLICY, CSP)
        .header("X-Content-Type-Options", "nosniff")
        // The reader's page is `http` and holds a stranger's links: their
        // names are not looked up before one is followed.
        .header("X-DNS-Prefetch-Control", "off")
        .header(header::CACHE_CONTROL, "no-store");
    let path = req.uri().path();
    let text = |(body, mime): (Cow<'static, str>, &'static str)| {
        let body = match body {
            Cow::Borrowed(text) => Cow::Borrowed(text.as_bytes()),
            Cow::Owned(text) => Cow::Owned(text.into_bytes()),
        };
        (body, mime)
    };
    // The pages of this folder, or the background's image (`/wall/`).
    let found =
        (req.method() == "GET").then(|| asset(path).map(text).or_else(|| crate::wallpaper::asset(path))).flatten();
    match found {
        Some((body, mime)) => builder.header(header::CONTENT_TYPE, mime).body(body),
        None => builder.status(404).body(Cow::Borrowed(&b""[..])),
    }
    .unwrap_or_else(|_| Response::new(Cow::Borrowed(&b""[..])))
}

/// The command an IPC message from page `origin` asks for, if it may. The
/// handler is only installed on our own webviews; the message must also
/// come from our own page, in case it was navigated. The launch and close
/// questions are answered from the overlay (`overlay`) only. The settings page has a channel
/// of its own (`settings_command`): nothing it sends is a `UiCommand`. The
/// one `UiCommand` that changes settings is the "Customize" panel's, a closed
/// part of the look's, from the overlay only (`customize`).
fn ipc_command(origin: &str, body: &str, overlay: bool) -> Option<UiCommand> {
    if !is_ui_origin(origin) {
        return None;
    }
    // The launch answer, the Web Store question's answers, the extensions
    // page's own commands and the update page's come from the overlay only;
    // the strip sends the store button's and its extensions button's.
    UiCommand::parse(body).filter(|cmd| match cmd {
        UiCommand::Launch(_) | UiCommand::CloseAsk(_) | UiCommand::Update(_) => overlay,
        UiCommand::Store(c) => overlay == c.is_answer(),
        UiCommand::Customize(c) => overlay == c.sent_by_overlay(),
        UiCommand::Ext(x) => overlay || x.strip_may_send(),
        // The tab column's grip and button are in the strip, and so is the
        // address bar's Alt+Enter, with the list closed or open.
        UiCommand::Side(_) | UiCommand::NavigateTab(_) | UiCommand::Overlay(OverlayCmd::EnterTab(_)) => !overlay,
        _ => true,
    })
}

/// The settings command an IPC message from page `origin` of the settings tab
/// asks for, if it is one and comes from the settings page itself (not the
/// strip or the overlay, which share the origin).
fn settings_command(origin: &str, body: &str) -> Option<SettingsCmd> {
    if !is_settings_page(origin) {
        return None;
    }
    SettingsCmd::parse_message(body)
}

/// Whether `url` is the settings page itself, the one place the settings
/// tab's webview may be.
pub fn is_settings_page(url: &str) -> bool {
    url.strip_prefix(UI_ORIGIN) == Some("settings.html")
}

/// The command an IPC message from the reader page `origin` asks for, if it
/// may: `ReaderCmd` only, and from that page only.
fn reader_command(origin: &str, body: &str) -> Option<ReaderCmd> {
    if !is_reader_page(origin) {
        return None;
    }
    ReaderCmd::parse(body)
}

/// The reader view's page itself (exactly: no query, no other page).
fn is_reader_page(url: &str) -> bool {
    url.strip_prefix(UI_ORIGIN) == Some("reader.html")
}

/// Which of a window's or tab's pages a UI webview is. It holds the window or
/// tab its messages are for, so a page never names one (see `win::Origin`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Surface {
    /// A window's strip.
    Strip(WinId),
    /// A window's overlay.
    Overlay(WinId),
    /// A settings tab's page: in a tab, so it moves with it to another
    /// window.
    Settings(TabId),
    /// A tab's reader view.
    Reader(TabId),
}

/// Whether the webview of `surface` may load `url`: its own page, and no
/// other, of the UI origin or elsewhere.
fn may_load(surface: Surface, url: &str) -> bool {
    match surface {
        Surface::Strip(_) => url.strip_prefix(UI_ORIGIN) == Some("index.html"),
        Surface::Overlay(_) => url.strip_prefix(UI_ORIGIN) == Some("overlay.html"),
        Surface::Settings(_) => is_settings_page(url),
        Surface::Reader(_) => is_reader_page(url),
    }
}

/// What the UI webviews share: our assets on the `xb` protocol, the one IPC
/// handler, and no way off its own page (no download either, for the settings
/// and reader pages). `surface` says which webview this
/// is: an answer to the launch question is taken from the overlay only, where
/// the question is, the settings page speaks `SettingsCmd` only and the
/// reader page `ReaderCmd` only. The window or tab it names is held here,
/// never read from a page.
fn ui_builder<'a>(
    context: &'a mut WebContext,
    proxy: &Proxy,
    surface: Surface,
    url: &str,
    bounds: Rect,
    background: (u8, u8, u8, u8),
) -> WebViewBuilder<'a> {
    let p = proxy.clone();
    let builder = WebViewBuilder::new_with_web_context(context)
        .with_custom_protocol(PROTOCOL.into(), |_, req| serve(req))
        .with_url(url)
        .with_bounds(bounds)
        .with_background_color(background)
        .with_ipc_handler(move |req: Request<String>| {
            let origin = req.uri().to_string();
            match surface {
                Surface::Strip(win) | Surface::Overlay(win) => {
                    let overlay = matches!(surface, Surface::Overlay(_));
                    if let Some(cmd) = ipc_command(&origin, req.body(), overlay) {
                        let _ = p.send_event(UserEvent::Ui(win, cmd));
                    }
                }
                Surface::Settings(tab) => {
                    if let Some(cmd) = settings_command(&origin, req.body()) {
                        let _ = p.send_event(UserEvent::SettingsPage(tab, cmd));
                    }
                }
                Surface::Reader(tab) => {
                    if let Some(cmd) = reader_command(&origin, req.body()) {
                        let _ = p.send_event(UserEvent::Reader(tab, crate::reader::Event::Command(cmd)));
                    }
                }
            }
        })
        // A UI webview never leaves its own page; links can't open windows.
        .with_navigation_handler(move |url| may_load(surface, &url))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_hotkeys_zoom(false);
    let builder = match surface {
        Surface::Settings(_) | Surface::Reader(_) => builder.with_download_started_handler(|_, _| false),
        Surface::Strip(_) | Surface::Overlay(_) => builder,
    };
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        // F5/Ctrl+R etc. must never reload the UI itself; our accelerator
        // handler still sees every key. The reader view keeps the browser's
        // own keys (Ctrl+F, Ctrl+P) and menu (copy): ours are taken before
        // them, and it reloads into the same article. Its profile is in
        // memory only, as it shows private pages too.
        let reader = matches!(surface, Surface::Reader(_));
        // The other UI webviews get theirs once built: the edit menu of
        // their text boxes (`edit_menu`).
        let builder = builder
            .with_browser_accelerator_keys(reader)
            .with_default_context_menus(reader || cfg!(debug_assertions))
            .with_incognito(reader)
            .with_profile_name(if reader { READER_PROFILE } else { UI_PROFILE });
        // Light or dark as chosen in the settings, before the first paint.
        match crate::settings::ui_build_theme() {
            Some(theme) => builder.with_theme(theme),
            None => builder,
        }
    };
    builder
}

/// `release_args`, and in a self-test build the arguments that map the test
/// hosts to servers of this process (`testhosts`). A run that cannot map
/// them stops: it would reach live hosts.
#[cfg(all(windows, not(feature = "selftest")))]
fn browser_args(webrtc: WebRtc) -> String {
    release_args(webrtc)
}

#[cfg(all(windows, feature = "selftest"))]
fn browser_args(webrtc: WebRtc) -> String {
    match crate::testhosts::browser_args() {
        Ok(hosts) => format!("{} {hosts}", release_args(webrtc)),
        Err(e) => {
            log!("{e}");
            crate::selftest::test_hosts_failed(&e);
            crate::testhosts::finish();
            std::process::exit(2)
        }
    }
}

/// Gives a UI webview Taser's menu on its text boxes (`native::edit_menu`).
/// Without it the webview keeps its menus off, as built.
#[cfg(windows)]
fn edit_menu(view: &WebView, boxes: crate::native::Boxes) {
    if let Err(e) = crate::native::attach_edit_menu(view, boxes) {
        log!("no edit menu: {e}");
    }
}

/// Where a strip gets the WebView2 environment, the one every webview of the
/// program shares.
#[cfg(windows)]
#[derive(Clone, Copy)]
pub enum Environment<'a> {
    /// The first window's strip makes it, with this choice in its arguments.
    New(WebRtc),
    /// A later window's strip is made in the one there is.
    Shared(&'a webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment),
}

/// The strip of window `win`.
pub fn build(
    window: &Window,
    context: &mut WebContext,
    #[cfg(windows)] environment: Environment,
    proxy: &Proxy,
    win: WinId,
    bounds: Rect,
    background: (u8, u8, u8, u8),
) -> wry::Result<WebView> {
    let builder = ui_builder(context, proxy, Surface::Strip(win), START_URL, bounds, background);
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        match environment {
            Environment::Shared(environment) => builder.with_environment(environment.clone()),
            // This builder creates the environment (content tabs reuse it), so
            // its arguments are the ones every webview runs with. Extensions are
            // an environment option too; only the content profile gets any.
            Environment::New(webrtc) => {
                builder.with_additional_browser_args(browser_args(webrtc)).with_browser_extensions_enabled(true)
            }
        }
    };
    let view = builder.build_as_child(window)?;
    #[cfg(windows)]
    edit_menu(&view, crate::native::Boxes::AddressBar);
    Ok(view)
}

/// The overlay webview of window `win`: the UI's settings on its own page,
/// created hidden and without taking focus (it is shown by `overlay`).
pub fn build_overlay(
    window: &Window,
    context: &mut WebContext,
    #[cfg(windows)] environment: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment,
    proxy: &Proxy,
    win: WinId,
    bounds: Rect,
    background: (u8, u8, u8, u8),
) -> wry::Result<WebView> {
    let builder = ui_builder(context, proxy, Surface::Overlay(win), OVERLAY_URL, bounds, background)
        .with_visible(false)
        .with_focused(false);
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        builder.with_environment(environment.clone())
    };
    let view = builder.build_as_child(window)?;
    #[cfg(windows)]
    edit_menu(&view, crate::native::Boxes::Plain);
    Ok(view)
}

/// Where and how a new settings webview starts.
pub struct Start {
    pub bounds: Rect,
    pub background: (u8, u8, u8, u8),
    /// It takes the keyboard when it is made (a tab opened in the foreground).
    pub focused: bool,
}

/// The webview of settings tab `tab`: the settings page in the UI profile,
/// made hidden (`App::create_view` shows it as it does any tab's). Its
/// messages are the tab's (`UserEvent::SettingsPage`), so it may move to
/// another window.
pub fn build_settings(
    window: &Window,
    context: &mut WebContext,
    #[cfg(windows)] environment: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment,
    proxy: &Proxy,
    tab: TabId,
    start: Start,
) -> wry::Result<WebView> {
    let builder = ui_builder(context, proxy, Surface::Settings(tab), SETTINGS_URL, start.bounds, start.background)
        .with_visible(false)
        .with_focused(start.focused);
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        builder.with_environment(environment.clone())
    };
    let view = builder.build_as_child(window)?;
    #[cfg(windows)]
    edit_menu(&view, crate::native::Boxes::Plain);
    Ok(view)
}

/// The webview of tab `tab`'s reader view, made hidden (`reader` puts it
/// over the page). It takes the keyboard when it is shown.
pub fn build_reader(
    window: &Window,
    context: &mut WebContext,
    #[cfg(windows)] environment: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment,
    proxy: &Proxy,
    tab: TabId,
    start: Start,
) -> wry::Result<WebView> {
    let builder = ui_builder(context, proxy, Surface::Reader(tab), READER_URL, start.bounds, start.background)
        .with_visible(false)
        .with_focused(start.focused);
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        builder.with_environment(environment.clone())
    };
    builder.build_as_child(window)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_surface_loads_its_own_page_only() {
        let win = WinId::FIRST;
        let surfaces = [
            (Surface::Strip(win), START_URL),
            (Surface::Overlay(win), OVERLAY_URL),
            (Surface::Settings(1), SETTINGS_URL),
            (Surface::Reader(1), READER_URL),
        ];
        // As WebView2 reports the address a webview is built with.
        let reported = |url: &str| url.replacen("xb://ui/", UI_ORIGIN, 1);
        for (surface, own) in surfaces {
            let own = reported(own);
            assert!(may_load(surface, &own), "{surface:?} {own}");
            for (_, other) in surfaces.iter().filter(|(s, _)| *s != surface) {
                assert!(!may_load(surface, &reported(other)), "{surface:?} {other}");
            }
            for url in [
                format!("{own}?x"),
                format!("{own}#x"),
                format!("{own}/"),
                own.replacen("xb.ui", "xb.ui.evil.com", 1).replacen("//ui/", "//ui.evil.com/", 1),
                page(""),
                page("js/core.js"),
                "https://xb.ui/index.html".to_string(),
                "https://example.com/".to_string(),
                "about:blank".to_string(),
                String::new(),
            ] {
                assert!(!may_load(surface, &url), "{surface:?} {url}");
            }
        }
    }

    #[test]
    fn only_the_reader_page_speaks_reader_commands() {
        let page = format!("{UI_ORIGIN}reader.html");
        assert_eq!(reader_command(&page, "rd-close"), Some(ReaderCmd::Close));
        for origin in [
            format!("{UI_ORIGIN}index.html"),
            format!("{UI_ORIGIN}settings.html"),
            format!("{page}?x"),
            format!("{page}#x"),
            "https://example.com/reader.html".to_string(),
            "http://xb.ui.evil.com/reader.html".to_string(),
            String::new(),
        ] {
            assert_eq!(reader_command(&origin, "rd-close"), None, "{origin}");
        }
        // And nothing of the other pages' channels is one of its commands.
        for body in ["ready", "close-tab:1", "st-ready", "launch-open", "nav:https://example.com/"] {
            assert_eq!(reader_command(&page, body), None, "{body}");
        }
        assert_eq!(ipc_command(&page, "rd-close", false), None);
        assert_eq!(settings_command(&page, "st-ready"), None);
    }

    /// Every `id="..."` in a page is there once: `getElementById` returns
    /// the first, so a second one is silently left out.
    #[test]
    fn page_ids_are_unique() {
        for (page, html) in [
            ("index.html", INDEX_HTML),
            ("overlay.html", OVERLAY_HTML),
            ("settings.html", SETTINGS_HTML),
            ("reader.html", READER_HTML),
        ] {
            let mut seen = std::collections::HashSet::new();
            let mut rest = html;
            while let Some(at) = rest.find("id=\"") {
                let before = rest[..at].chars().next_back();
                rest = &rest[at + 4..];
                // `data-id`, `aria-...`: not an id.
                if !before.is_some_and(char::is_whitespace) {
                    continue;
                }
                let id = &rest[..rest.find('"').expect("closed")];
                assert!(seen.insert(id), "{page}: id \"{id}\" more than once");
            }
            // (The reader page has only the few parts it fills.)
            let least = if page == "reader.html" { 3 } else { 10 };
            assert!(seen.len() > least, "{page}: {} ids", seen.len());
        }
    }

    /// Every script a page names is served, and the text comes first: the
    /// scripts after it ask `xbT` for their text as they load.
    #[test]
    fn pages_load_their_text_first_and_every_script_is_served() {
        for (page, html) in [
            ("index.html", INDEX_HTML),
            ("overlay.html", OVERLAY_HTML),
            ("settings.html", SETTINGS_HTML),
            ("reader.html", READER_HTML),
        ] {
            let scripts: Vec<&str> =
                html.split("<script src=\"").skip(1).filter_map(|part| part.split('"').next()).collect();
            assert_eq!(scripts.get(..2), Some(&["/js/strings.js", "/js/i18n.js"][..]), "{page}");
            for src in scripts {
                assert!(asset(src).is_some(), "{page}: {src} is not served");
            }
        }
        let (strings, _) = asset("/js/strings.js").expect("served");
        assert!(strings.contains("window.xbStrings"));
        let (index, mime) = asset("/index.html").expect("served");
        assert!(
            mime.starts_with("text/html")
                && !index.contains("{{")
                && index.contains("title=\"New tab\" data-shortcut=\"new-tab\"")
        );
        assert!(asset("/js/nothing.js").is_none());
    }

    #[test]
    fn ui_origin_check() {
        #[cfg(windows)]
        {
            assert!(is_ui_origin("http://xb.ui/index.html"));
            assert!(!is_ui_origin("xb://ui/index.html"), "not the origin on Windows");
        }
        #[cfg(not(any(windows, target_os = "android")))]
        {
            assert!(is_ui_origin("xb://ui/index.html"));
            assert!(!is_ui_origin("http://xb.ui/index.html"));
        }
        assert!(!is_ui_origin("https://xb.ui/index.html"), "https is never the UI origin");
        assert!(!is_ui_origin("http://xb.ui.evil.com/"));
        assert!(!is_ui_origin("https://example.com/?http://xb.ui/"));
        assert!(!is_ui_origin("http://xb.uix/"));
        assert!(!is_ui_origin(""));
    }

    #[test]
    fn only_the_ui_origin_reaches_bookmarks_and_the_launch_question() {
        // How WebView2 reports our pages (custom protocols as http://<name>.<host>).
        let ui = if cfg!(windows) { "http://xb.ui/index.html" } else { START_URL };
        let bm = ["bm-remove", "bm-save:x", "bm-star:1:1", "bm-open:1:0:t", "bm-delete:1:0", "bm-filter:a"];
        for body in bm {
            assert!(matches!(ipc_command(ui, body, false), Some(UiCommand::Bookmark(_))), "{body}");
            for page in ["https://example.com/", "http://xb.ui.evil.com/", "https://xb.ui/", "about:blank", ""] {
                assert_eq!(ipc_command(page, body, false), None, "{page} {body}");
                assert_eq!(ipc_command(page, body, true), None, "{page} {body}");
            }
        }
        assert!(ipc_command(ui, "launch-open", true).is_some(), "the overlay answers the question");
        assert_eq!(ipc_command(ui, "launch-open", false), None, "the strip does not");
        assert_eq!(ipc_command("https://example.com/", "launch-open", true), None);
        for answer in ["ext-yes", "ext-no", "ext-lapse", "ext-press"] {
            assert!(matches!(ipc_command(ui, answer, true), Some(UiCommand::Store(_))), "{answer}");
            assert_eq!(ipc_command(ui, answer, false), None, "the strip does not answer: {answer}");
            assert_eq!(ipc_command("https://chromewebstore.google.com/", answer, true), None);
        }
        assert!(matches!(ipc_command(ui, "ext-store", false), Some(UiCommand::Store(_))), "the strip's button");
        assert_eq!(ipc_command(ui, "ext-store", true), None, "not from the overlay");
        assert_eq!(ipc_command(ui, "ext-yes:1", true), None, "no argument");
        assert!(matches!(ipc_command(ui, "navigate-tab:a", false), Some(UiCommand::NavigateTab(_))));
        assert_eq!(ipc_command(ui, "navigate-tab:a", true), None, "the strip's alone");
        assert!(matches!(
            ipc_command(ui, "suggest-enter-tab:a", false),
            Some(UiCommand::Overlay(OverlayCmd::EnterTab(_)))
        ));
        assert_eq!(ipc_command(ui, "suggest-enter-tab:a", true), None, "the strip's alone");
        for body in ["side-width:300", "side-collapse"] {
            assert!(matches!(ipc_command(ui, body, false), Some(UiCommand::Side(_))), "{body}");
            assert_eq!(ipc_command(ui, body, true), None, "the strip's alone: {body}");
        }
        // The extensions page's commands: the overlay only; the button's: both.
        let id = "mmbkafeccnpmgicaldnppdljpaogpjdm";
        for body in [
            format!("ext-remove:{id}"),
            format!("ext-enable:{id}:0"),
            format!("ext-options:{id}"),
            format!("ext-popup:{id}"),
        ] {
            assert!(ipc_command(ui, &body, true).is_some(), "{body}");
            assert_eq!(ipc_command(ui, &body, false), None, "{body}");
            assert_eq!(ipc_command("https://example.com/", &body, true), None, "{body}");
        }
        // The page's update check: the overlay only.
        assert!(matches!(
            ipc_command(ui, "ext-check-updates", true),
            Some(UiCommand::Ext(crate::ext_ui::ExtCmd::CheckUpdates))
        ));
        assert_eq!(ipc_command(ui, "ext-check-updates", false), None, "not from the strip");
        assert_eq!(ipc_command("https://example.com/", "ext-check-updates", true), None);
        // The page's store link: the overlay only.
        assert!(matches!(ipc_command(ui, "ext-open-store", true), Some(UiCommand::Ext(crate::ext_ui::ExtCmd::Store))));
        assert_eq!(ipc_command(ui, "ext-open-store", false), None, "not from the strip");
        assert_eq!(ipc_command("https://example.com/", "ext-open-store", true), None);
        assert!(ipc_command(ui, "ext-actions:900", false).is_some());
        assert!(ipc_command(ui, "ext-actions:900", true).is_some());
        assert_eq!(ipc_command("chrome-extension://mmbkafeccnpmgicaldnppdljpaogpjdm/", "ext-actions:9", false), None);
        // The update page's buttons: the overlay only.
        for body in ["up-start", "up-cancel", "up-later", "up-page"] {
            assert!(matches!(ipc_command(ui, body, true), Some(UiCommand::Update(_))), "{body}");
            assert_eq!(ipc_command(ui, body, false), None, "not from the strip: {body}");
            assert_eq!(ipc_command("https://example.com/", body, true), None, "{body}");
        }
    }

    #[test]
    fn content_may_not_load_ui_host() {
        assert!(is_ui_url("http://xb.ui/index.html"));
        assert!(is_ui_url("https://xb.ui/"));
        assert!(is_ui_url("http://XB.UI./js/core.js"));
        assert!(is_ui_url("http://user@xb.ui:8080/"));
        assert!(is_ui_url("ws://xb.ui/"));
        assert!(!is_ui_url("http://xb.ui.evil.com/"));
        assert!(!is_ui_url("https://example.com/?http://xb.ui/"));
        assert!(!is_ui_url("about:blank"));
        assert!(!is_ui_url("https://example.com/"));
    }

    #[cfg(windows)]
    #[test]
    fn browser_args_keep_smartscreen_and_default_autoplay() {
        assert!(BROWSER_ARGS.contains("msWebOOUI") && BROWSER_ARGS.contains("msPdfOOUI"));
        assert!(!BROWSER_ARGS.contains("SmartScreen"));
        assert!(!BROWSER_ARGS.contains("autoplay"));
        assert!(BROWSER_ARGS.contains("SystemKeyboardLock"));
    }

    #[cfg(windows)]
    #[test]
    fn browser_args_turn_parallel_downloading_on() {
        let enabled: Vec<_> = BROWSER_ARGS.split(' ').filter_map(|a| a.strip_prefix("--enable-features=")).collect();
        // One list: a second switch would replace the first.
        assert_eq!(enabled, ["ParallelDownloading"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_webrtc_choice_adds_one_fixed_switch_or_none() {
        assert_eq!(release_args(WebRtc::Standard), BROWSER_ARGS, "the standard choice adds nothing");
        let added = |w| release_args(w).strip_prefix(BROWSER_ARGS).map(str::to_string);
        assert_eq!(
            added(WebRtc::HideLocal).as_deref(),
            Some(" --webrtc-ip-handling-policy=default_public_interface_only")
        );
        assert_eq!(added(WebRtc::ProxyOnly).as_deref(), Some(" --webrtc-ip-handling-policy=disable_non_proxied_udp"));
    }

    #[cfg(windows)]
    #[test]
    fn stored_text_never_reaches_the_browser_args() {
        for stored in ["evil", "hide-local --remote-debugging-port=9222", "disable_non_proxied_udp", "--x"] {
            let s: crate::settings::Settings = serde_json::from_str(&format!(r#"{{"webrtc":"{stored}"}}"#)).unwrap();
            assert_eq!(release_args(s.webrtc), BROWSER_ARGS, "{stored}");
        }
    }

    #[test]
    fn serves_assets_with_csp() {
        let get = |p: &str| serve(Request::get(format!("xb://ui{p}")).body(Vec::new()).unwrap());
        let r = get("/index.html");
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()[header::CONTENT_SECURITY_POLICY], CSP);
        assert!(r.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"));
        assert_eq!(get("/js/core.js").status(), 200);
        assert_eq!(get("/js/strip.js").status(), 200);
        assert_eq!(get("/js/suggest.js").status(), 200);
        assert_eq!(get("/js/bookmarks.js").status(), 200);
        assert_eq!(get("/js/bar.js").status(), 200);
        assert_eq!(get("/js/overlay.js").status(), 200);
        assert_eq!(get("/js/menu.js").status(), 200);
        assert_eq!(get("/js/reading.js").status(), 200);
        assert_eq!(get("/js/spaces.js").status(), 200);
        assert_eq!(get("/js/settings.js").status(), 200);
        assert_eq!(get("/js/wallpapers.js").status(), 200);
        // The ready wallpapers are images with the same headers as the rest,
        // and nothing else is under /wall/.
        let r = get("/wall/aurora.svg");
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()[header::CONTENT_TYPE], "image/svg+xml");
        assert_eq!(r.headers()[header::CONTENT_SECURITY_POLICY], CSP);
        for missing in ["/wall/", "/wall/aurora", "/wall/nope.svg", "/wall/../app.css", "/wall/picture.png"] {
            assert_eq!(get(missing).status(), 404, "{missing}");
        }
        assert_eq!(get("/js/security.js").status(), 200);
        assert_eq!(get("/js/extensions.js").status(), 200);
        assert_eq!(get("/js/ext-button.js").status(), 200);
        assert_eq!(get("/js/site.js").status(), 200);
        assert_eq!(get("/js/update.js").status(), 200);
        assert_eq!(get("/js/reader.js").status(), 200);
        let r = get("/reader.html");
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["X-DNS-Prefetch-Control"], "off");
        assert_eq!(r.headers()[header::CONTENT_SECURITY_POLICY], CSP);
        let r = get("/overlay.html");
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()[header::CONTENT_SECURITY_POLICY], CSP);
        assert_eq!(get("/app.js").status(), 404);
        assert_eq!(get("/app.css").status(), 200);
        assert_eq!(get("/theme.css").status(), 200);
        assert_eq!(get("/../Cargo.toml").status(), 404);
        assert_eq!(get("/secret").status(), 404);
        let post = serve(Request::post("xb://ui/index.html").body(Vec::new()).unwrap());
        assert_eq!(post.status(), 404);
    }

    #[test]
    fn csp_forbids_inline_and_network() {
        assert!(!CSP.contains("unsafe-inline"));
        assert!(!CSP.contains("unsafe-eval"));
        assert!(CSP.contains("default-src 'none'"));
        assert!(CSP.contains("connect-src 'none'"));
    }

    #[test]
    fn html_has_no_inline_script_or_handlers() {
        for html in [INDEX_HTML, OVERLAY_HTML, SETTINGS_HTML, READER_HTML] {
            assert!(!html.contains("<script>"), "no inline script");
            assert!(!html.contains("<style"), "no inline style blocks");
            assert!(!html.contains("style="), "no inline styles");
            // No inline event handlers: an attribute ` on<letters>=`.
            let lower = html.to_ascii_lowercase();
            for (i, _) in lower.match_indices(" on") {
                let rest = &lower[i + 3..];
                let name_len = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
                assert!(
                    name_len == 0 || !rest[name_len..].trim_start().starts_with('='),
                    "inline event handler near byte {i}"
                );
            }
        }
    }

    #[test]
    fn scripts_never_write_html() {
        for js in [
            CORE_JS,
            STRIP_JS,
            SUGGEST_JS,
            OVERLAY_JS,
            BOOKMARKS_JS,
            MENU_JS,
            SETTINGS_JS,
            SECURITY_JS,
            WEBSTORE_JS,
            EXTASK_JS,
            EXTENSIONS_JS,
            EXT_BUTTON_JS,
            READER_JS,
            READING_JS,
        ] {
            for bad in [".innerHTML", ".outerHTML", "insertAdjacentHTML", "document.write", "eval("] {
                assert!(!js.contains(bad), "{bad}");
            }
        }
    }

    /// The page's origin as the settings tab sees it, in either platform's form.
    fn page(path: &str) -> String {
        format!("{UI_ORIGIN}{path}")
    }

    #[test]
    fn the_settings_tab_may_stay_on_its_own_page_only() {
        assert!(is_settings_page(&page("settings.html")));
        for url in [
            page("index.html"),
            page("overlay.html"),
            page("settings.html?x=1"),
            page("settings.html#privacy"),
            page("settings.html/"),
            page("settings.htmlx"),
            page("../settings.html"),
            page("js/settings.js"),
            page(""),
            "https://example.com/".to_string(),
            "https://xb.ui/settings.html".to_string(),
            "http://xb.ui.evil.com/settings.html".to_string(),
            "https://example.com/?http://xb.ui/settings.html".to_string(),
            "about:blank".to_string(),
            "taser://settings".to_string(),
            String::new(),
        ] {
            assert!(!is_settings_page(&url), "{url}");
        }
        assert_eq!(SETTINGS_URL, "xb://ui/settings.html");
        assert!(asset("/settings.html").is_some_and(|(html, _)| !html.contains("{{")), "served, with its text");
    }

    #[test]
    fn the_settings_page_has_a_channel_of_its_own() {
        let ui = page("settings.html");
        assert_eq!(settings_command(&ui, "st-ready"), Some(SettingsCmd::Ready));
        assert!(matches!(settings_command(&ui, "st-section:privacy"), Some(SettingsCmd::Section(_))));
        assert!(matches!(settings_command(&ui, "st-engine:google"), Some(SettingsCmd::Engine(_))));
        assert!(matches!(settings_command(&ui, "st-clear:all"), Some(SettingsCmd::ClearData(_))));
        // The strip's and the overlay's pages are of the same origin, and are not heard either.
        for origin in [page("index.html"), page("overlay.html"), "xb://ui/index.html".to_string(), page("")] {
            assert_eq!(settings_command(&origin, "st-ready"), None, "{origin}");
            assert_eq!(settings_command(&origin, "st-clear:all"), None, "{origin}");
        }
        // Only our own page speaks on it; a page that was navigated away is not heard.
        for origin in
            ["https://example.com/", "https://xb.ui/settings.html", "http://xb.ui.evil.com/", "about:blank", ""]
        {
            assert_eq!(settings_command(origin, "st-ready"), None, "{origin}");
            assert_eq!(settings_command(origin, "st-engine:google"), None, "{origin}");
        }
        // It speaks settings only: nothing of the strip's or the overlay's.
        for body in [
            "new-tab",
            "close:1",
            "ov-clear-data",
            "ov-close",
            "menu-pick:Settings",
            "bm-remove",
            "launch-open",
            "up-start",
            "ext-yes",
        ] {
            assert_eq!(settings_command(&ui, body), None, "{body}");
        }
        // And the strip's and the overlay's channel carries no settings command.
        for body in
            ["st-ready", "st-clear:all", "st-section:privacy", "st-engine:google", "st-home:", "st-folder:C:\\x"]
        {
            for overlay in [false, true] {
                assert_eq!(ipc_command(&ui, body, overlay), None, "{body} {overlay}");
            }
        }
    }

    #[test]
    fn the_customize_panels_commands_each_have_one_sender() {
        let ui = page("overlay.html");
        for body in ["cz-set:st-themereset", "cz-set:st-ntwall:aurora", "cz-settings"] {
            assert!(ipc_command(&ui, body, true).is_some(), "{body}: the panel");
            assert_eq!(ipc_command(&ui, body, false), None, "{body}: not the strip");
            assert_eq!(settings_command(&page("settings.html"), body), None, "{body}: not the settings page");
        }
        assert!(ipc_command(&ui, "cz-toggle", false).is_some(), "the strip's button");
        assert_eq!(ipc_command(&ui, "cz-toggle", true), None);
    }

    #[test]
    fn the_settings_page_loads_nothing_but_its_own_scripts() {
        let scripts: Vec<&str> =
            SETTINGS_HTML.split("<script src=\"").skip(1).filter_map(|part| part.split('"').next()).collect();
        assert_eq!(scripts, ["/js/strings.js", "/js/i18n.js", "/js/wallpapers.js", "/js/settings.js"]);
        assert!(!SETTINGS_HTML.contains("http://") && !SETTINGS_HTML.contains("https://"), "no address in the page");
        // Every section of the page is a section Rust knows, and each has its entry in the list.
        for section in crate::settings::Section::ALL {
            let id = section.id();
            assert!(SETTINGS_HTML.contains(&format!("data-section=\"{id}\"")), "{id}: section");
            assert!(SETTINGS_HTML.contains(&format!("data-nav=\"{id}\"")), "{id}: entry");
        }
        assert_eq!(SETTINGS_HTML.matches("data-section=\"").count(), crate::settings::Section::ALL.len());
        assert_eq!(SETTINGS_HTML.matches("data-nav=\"").count(), crate::settings::Section::ALL.len());
    }
}
