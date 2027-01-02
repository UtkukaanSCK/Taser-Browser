//! Puts the browser identity (`crate::identity`: Chromium and Taser, not
//! Microsoft Edge) on the webviews that show web content.
//!
//! Three things are set on each, before its first navigation: the user agent
//! setting, which also reaches requests the DevTools protocol does not; the
//! protocol's override, which alone changes `navigator.userAgentData` and
//! what `Sec-CH-UA` the engine writes; and a request hook that puts right the
//! headers still naming Edge. A window a page opens gets the last two only,
//! the override as it starts to navigate (`set_as_it_navigates`). A frame of another site and a
//! dedicated worker are protocol targets of their own, so each is attached to
//! as it appears and given the override too. None is paused for that: pausing
//! (or attaching to service workers) left pages waiting forever. What such a
//! frame's HTML names is asked for before the override is there, which is
//! what the hook is for.
//!
//! What still says Microsoft Edge: scripts in shared and service workers; a
//! script of a frame of another site or of a worker that reads the brands as
//! it starts, now and then; and the hints of requests the hook is not told
//! of, as of what a frame inside a frame of another site loads before the
//! override reaches it (docs/privacy-and-security.md).
//!
//! The engine is asked what it is by a hidden page of Taser's own in the UI's
//! profile, and the override is tried on that page first: an engine that
//! refuses it keeps its own identity on every content view. The page has no
//! IPC handler, is served by us and reaches no network. The first tab has to
//! wait for the answer, so it is kept (`identity::Kept`) and the engine only
//! asked again once it or Windows is another (`engine_name`).
//!
//! Self-test checks: `identity-headers-name-taser-not-edge`,
//! `identity-seen-by-pages`, `identity-seen-by-a-cross-site-frame`,
//! `identity-seen-by-a-worker`, `identity-headers-of-a-cross-site-frame`,
//! `identity-headers-of-what-a-cross-site-frame-names`,
//! `identity-headers-of-a-window-a-page-opens`,
//! `identity-seen-by-a-window-a-page-opens`,
//! `identity-seen-by-a-frame-in-that-window`,
//! `identity-seen-in-a-private-tab`, `identity-kept-for-the-next-start`.

use crate::identity::{BRANDS_HEADER, Identity, Kept, PROBE_JS, attached_session, has_edge_token, names_edge};
use crate::native::DevTools;
use crate::native::devtools::value;
use crate::store::Store;
use std::cell::{Cell, OnceCell};
use std::rc::Rc;
use std::sync::Once;
use std::time::{Duration, Instant};
use tao::window::Window;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2_11, ICoreWebView2Environment, ICoreWebView2HttpRequestHeaders, ICoreWebView2Settings2,
};
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, DevToolsProtocolEventReceivedEventHandler,
    NavigationCompletedEventHandler, NavigationStartingEventHandler, WebResourceRequestedEventHandler, take_pwstr,
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::{BOOL, HSTRING, Interface, PWSTR, w};
use wry::{WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

/// The probe's page. `.invalid` never resolves, so should the request not
/// be answered by us it still goes nowhere.
const SCHEME: &str = "xbid";
const PROBE_URL: &str = "https://xbid.probe.invalid/";

/// How long after it was asked a content view waits for the engine.
const WAIT: Duration = Duration::from_secs(3);

/// The protocol's call that changes what a page is told.
const OVERRIDE: &str = "Emulation.setUserAgentOverride";

/// Frames and dedicated workers only, never paused.
const AUTO_ATTACH: &str = r#"{"autoAttach":true,"waitForDebuggerOnStart":false,"flatten":true,"filter":[{"type":"iframe"},{"type":"worker"}]}"#;

/// Longest `Target.attachedToTarget` event read (bytes of JSON); it holds
/// the target's address, which the page chooses.
const EVENT_MAX: usize = 4 * 1024 * 1024;

/// The engine's answer, once it has given it (`None` if unusable): the
/// identity made of it, and the answer itself to keep.
type Answer = Rc<OnceCell<Option<(Rc<Identity>, serde_json::Value)>>>;

enum State {
    Asking { _probe: WebView, answer: Answer, deadline: Instant, engine: Option<String> },
    Known(Rc<Identity>),
    Unknown,
}

/// The identity content views are given, once the engine has said what it
/// is.
pub struct BrowserIdentity(State);

impl BrowserIdentity {
    /// The answer kept from an earlier start, else asks the engine, without
    /// waiting for it.
    pub fn ask(window: &Window, context: &mut WebContext, environment: &ICoreWebView2Environment) -> Self {
        let engine = engine_name(environment);
        if let Some(identity) = engine.as_deref().and_then(|engine| kept_file()?.load().value.identity(engine)) {
            return Self(State::Known(Rc::new(identity)));
        }
        match probe(window, context, environment) {
            Ok((_probe, answer)) => Self(State::Asking { _probe, answer, deadline: Instant::now() + WAIT, engine }),
            Err(e) => {
                log!("cannot ask the engine what it is, pages see Microsoft Edge: {e}");
                Self(State::Unknown)
            }
        }
    }

    /// Sets the identity on a new content view, before its first
    /// navigation; `window` if it will be handed to a page as the window it
    /// asked for (`NewWindowTicket`). Waits for the engine's answer, at most
    /// until `WAIT` after it was asked. A failure is logged: the view loads
    /// either way.
    pub fn apply(&mut self, view: &WebView, window: bool) {
        if let Some(identity) = self.known()
            && let Err(e) = set(&view.webview(), identity, window)
        {
            log!("the browser identity was not set, the page may see Microsoft Edge: {e}");
        }
    }

    fn known(&mut self) -> Option<Rc<Identity>> {
        if let State::Asking { answer, deadline, engine, .. } = &self.0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if !crate::native::pump_until(left, &|| answer.get().is_some()) {
                // A later view takes the answer, should one still come.
                log!("the engine has not said what it is yet");
                return None;
            }
            // The probe's webview goes with the state.
            self.0 = match answer.get().cloned().flatten() {
                Some((identity, reply)) => {
                    if let (Some(engine), Some(mut file)) = (engine, kept_file()) {
                        // Read first, as a file of a newer version is not written over.
                        file.load();
                        file.save(&Kept::new(engine, reply));
                    }
                    State::Known(identity)
                }
                None => State::Unknown,
            };
        }
        match &self.0 {
            State::Known(identity) => Some(identity.clone()),
            State::Asking { .. } | State::Unknown => None,
        }
    }

    /// Whether the next start finds the identity in use on the disk.
    #[cfg(feature = "selftest")]
    pub fn is_kept(&self, environment: &ICoreWebView2Environment) -> bool {
        let kept = engine_name(environment).and_then(|engine| kept_file()?.load().value.identity(&engine));
        matches!((&self.0, kept), (State::Known(used), Some(kept)) if **used == kept)
    }
}

fn kept_file() -> Option<Store<Kept>> {
    crate::store::data_dir().map(|dir| Store::new(&dir))
}

/// What the engine's answer depends on: the runtime's version, Windows'
/// build number (`platformVersion` follows it) and the processor Taser was
/// built for. `None` if one cannot be told: then nothing is kept.
fn engine_name(environment: &ICoreWebView2Environment) -> Option<String> {
    let mut version = PWSTR::null();
    // SAFETY: UI thread, an owned interface; `version` is the out parameter
    // (module docs of `native`).
    unsafe { environment.BrowserVersionString(&mut version) }.ok()?;
    let version = take_pwstr(version);
    let build = windows_build()?;
    (!version.is_empty()).then(|| format!("{version} {build} {}", std::env::consts::ARCH))
}

fn windows_build() -> Option<String> {
    let mut buf = [0u16; 16];
    let mut bytes = size_of_val(&buf) as u32;
    // SAFETY: both names are literals ending in NUL; `bytes` is the size of
    // `buf`, which the call writes no further than.
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    read.ok().ok()?;
    let build = String::from_utf16_lossy(buf.split(|&c| c == 0).next()?);
    (!build.is_empty()).then_some(build)
}

/// The hidden webview that asks.
fn probe(
    window: &Window,
    context: &mut WebContext,
    environment: &ICoreWebView2Environment,
) -> wry::Result<(WebView, Answer)> {
    let view = WebViewBuilder::new_with_web_context(context)
        .with_environment(environment.clone())
        .with_profile_name(crate::ui::UI_PROFILE)
        .with_custom_protocol(SCHEME.into(), |_, _| {
            wry::http::Response::new(std::borrow::Cow::Borrowed(&b"<!doctype html>"[..]))
        })
        // Client hints exist in secure contexts only.
        .with_https_scheme(true)
        .with_navigation_handler(|url| url == PROBE_URL)
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_download_started_handler(|_, _| false)
        .with_visible(false)
        .with_focused(false)
        .build_as_child(window)?;
    let answer = Answer::default();
    let found = answer.clone();
    let handler = NavigationCompletedEventHandler::create(Box::new(move |sender, _| {
        let Some(webview) = sender else { return Ok(()) };
        let mut url = PWSTR::null();
        // SAFETY: UI thread, the handler's own sender; `url` is the out
        // parameter (module docs of `native`).
        unsafe { webview.Source(&mut url)? };
        if take_pwstr(url) == PROBE_URL {
            ask_page(webview, found.clone());
        }
        Ok(())
    }));
    let mut token = 0i64;
    // SAFETY: UI thread, owned interfaces and handlers (module docs of
    // `native`); `token` is a local out parameter. The handler goes with
    // the webview.
    unsafe { view.webview().add_NavigationCompleted(&handler, &mut token) }.map_err(webview2_com::Error::from)?;
    view.load_url(PROBE_URL)?;
    Ok((view, answer))
}

fn ask_page(webview: ICoreWebView2, found: Answer) {
    let params = serde_json::json!({ "expression": PROBE_JS, "awaitPromise": true, "returnByValue": true });
    let tools = DevTools::of(webview.clone());
    DevTools::of(webview).call("Runtime.evaluate", &params.to_string(), move |reply| {
        let identity = match reply.as_deref().and_then(value) {
            Some(reply) => Identity::from_engine(reply.clone()).map(|i| (i, reply)).map_err(|why| why.to_string()),
            None => Err("it gave no answer".to_owned()),
        };
        // A second load of the page would answer the same: `found` keeps the
        // first.
        match identity {
            Ok((identity, reply)) => try_override(&tools, Rc::new(identity), reply, found),
            Err(why) => {
                log!("the engine's identity is left as it is: {why}");
                let _ = found.set(None);
            }
        }
    });
}

/// Tries the override on the probe's own page, before any content view is
/// touched. Refused, the identity is not used at all, so the user agent
/// string, the headers and the page's scripts keep agreeing on Edge.
fn try_override(tools: &DevTools, identity: Rc<Identity>, answer: serde_json::Value, found: Answer) {
    let tried = identity.clone();
    tools.call(OVERRIDE, tried.params(), move |reply| {
        if reply.is_none() {
            log!("Emulation.setUserAgentOverride is refused, pages see Microsoft Edge");
        }
        let _ = found.set(reply.map(|_| (identity, answer)));
    });
}

fn set(webview: &ICoreWebView2, identity: Rc<Identity>, window: bool) -> windows::core::Result<()> {
    let refused = Rc::new(Cell::new(false));
    // First, as an old runtime without sessions fails here with nothing set.
    hook_targets(webview, identity.clone(), refused.clone())?;
    rewrite_headers(webview, identity.clone(), refused.clone())?;
    if window {
        return set_as_it_navigates(webview, identity, refused);
    }
    // SAFETY: UI thread, owned interfaces (module docs of `native`).
    let settings = unsafe { webview.Settings()?.cast::<ICoreWebView2Settings2>()? };
    let mut own = PWSTR::null();
    // SAFETY: UI thread, an owned interface; `own` is the out parameter.
    unsafe { settings.UserAgent(&mut own)? };
    let own = HSTRING::from(take_pwstr(own));
    let user_agent = HSTRING::from(identity.user_agent());
    // SAFETY: UI thread, an owned interface; the HSTRING outlives the call.
    unsafe { settings.SetUserAgent(&user_agent)? };
    let tools = DevTools::of(webview.clone());
    tools.call(OVERRIDE, identity.params(), put_back(settings, own, refused));
    tools.call("Target.setAutoAttach", AUTO_ATTACH, report("Target.setAutoAttach"));
    Ok(())
}

/// The override for a window a page opened. WebView2 replaces what is in the
/// view as it hands it over, so an override set before is gone; the new
/// contents are there as the first navigation starts. The user agent setting
/// is left alone: WebView2 gives it to the new contents some 20 ms later, and
/// that took the override's brands away again (measured on runtimes 158 and
/// 159). The first request, which the override comes too late for, is
/// `rewrite_headers`'s.
fn set_as_it_navigates(
    webview: &ICoreWebView2,
    identity: Rc<Identity>,
    refused: Rc<Cell<bool>>,
) -> windows::core::Result<()> {
    let tools = DevTools::of(webview.clone());
    let started = Cell::new(false);
    let handler = NavigationStartingEventHandler::create(Box::new(move |_, _| {
        if !started.replace(true) {
            let refused = refused.clone();
            tools.call(OVERRIDE, identity.params(), move |reply| {
                if reply.is_none() {
                    refused.set(true);
                    log!("{OVERRIDE} failed, a window a page opened sees Microsoft Edge");
                }
            });
            tools.call("Target.setAutoAttach", AUTO_ATTACH, report("Target.setAutoAttach"));
        }
        Ok(())
    }));
    let mut token = 0i64;
    // SAFETY: UI thread, owned interfaces and handlers (module docs of
    // `native`); `token` is a local out parameter. The handler goes with the
    // webview.
    unsafe { webview.add_NavigationStarting(&handler, &mut token) }
}

/// Gives every frame and worker attached to the override.
fn hook_targets(webview: &ICoreWebView2, identity: Rc<Identity>, refused: Rc<Cell<bool>>) -> windows::core::Result<()> {
    // Without sessions there is no override to give an attached target,
    // and attaching alone would make workers say Edge.
    webview.cast::<ICoreWebView2_11>()?;
    let handler = DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |sender, args| {
        let (Some(webview), Some(args)) = (sender, args) else {
            return Ok(());
        };
        let mut event = PWSTR::null();
        // SAFETY: UI thread, the handler's own arguments; `event` is the
        // out parameter (module docs of `native`).
        unsafe { args.ParameterObjectAsJson(&mut event)? };
        let event = take_pwstr(event);
        if !refused.get()
            && event.len() <= EVENT_MAX
            && let Some(session) = attached_session(&event)
            && let Err(e) = set_in_session(&webview.cast()?, &session, identity.params())
        {
            log!("a frame or worker may see Microsoft Edge: {e}");
        }
        Ok(())
    }));
    let mut token = 0i64;
    // SAFETY: UI thread, owned interfaces and handlers (module docs of
    // `native`); the name is a literal and `token` a local out parameter.
    // The handler goes with the webview.
    unsafe {
        webview
            .GetDevToolsProtocolEventReceiver(w!("Target.attachedToTarget"))?
            .add_DevToolsProtocolEventReceived(&handler, &mut token)?;
    }
    Ok(())
}

/// Hooks the view's requests, those of its frames and workers too, and puts
/// right the headers that still name Edge. A window a page opened asks for its
/// page, and a frame of another site for what its HTML names, before the
/// override has reached it.
fn rewrite_headers(
    webview: &ICoreWebView2,
    identity: Rc<Identity>,
    refused: Rc<Cell<bool>>,
) -> windows::core::Result<()> {
    let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
        if !refused.get()
            && let Some(args) = args
        {
            // SAFETY: UI thread, the handler's own arguments.
            let headers = unsafe { args.Request()?.Headers()? };
            rewrite(&headers, &identity)?;
        }
        Ok(())
    }));
    let mut token = 0i64;
    // SAFETY: UI thread, owned interfaces and handlers (module docs of
    // `native`); `token` is a local out parameter. The handler goes with the
    // webview.
    unsafe { webview.add_WebResourceRequested(&handler, &mut token)? };
    // A filter of its own beside GPC's: each is removed only by who added it.
    crate::native::filter_every_request(webview, true)
}

fn rewrite(headers: &ICoreWebView2HttpRequestHeaders, identity: &Identity) -> windows::core::Result<()> {
    let has = |name: &HSTRING| {
        let mut there = BOOL(0);
        // SAFETY: UI thread, an owned interface; the name outlives the call
        // and `there` is a local out parameter.
        unsafe { headers.Contains(name, &mut there) }.map(|()| there.as_bool())
    };
    let value = |name: &HSTRING| -> windows::core::Result<String> {
        if !has(name)? {
            return Ok(String::new());
        }
        let mut value = PWSTR::null();
        // SAFETY: as above; `value` is the out parameter.
        unsafe { headers.GetHeader(name, &mut value)? };
        Ok(take_pwstr(value))
    };
    let user_agent = HSTRING::from("User-Agent");
    if has_edge_token(&value(&user_agent)?) {
        // SAFETY: UI thread, an owned interface; both HSTRINGs outlive the
        // call.
        unsafe { headers.SetHeader(&user_agent, &HSTRING::from(identity.user_agent()))? };
    }
    if !names_edge(&value(&HSTRING::from(BRANDS_HEADER))?) {
        return Ok(());
    }
    for (name, ours) in identity.hints() {
        let name = HSTRING::from(*name);
        if has(&name)? {
            // SAFETY: UI thread, an owned interface; both HSTRINGs outlive
            // the call.
            unsafe { headers.SetHeader(&name, &HSTRING::from(ours.as_str()))? };
        }
    }
    Ok(())
}

/// For the reply to a view's own override, which the probe's page has already
/// accepted. If it was refused after all, the engine's own user agent goes
/// back: the new one alone would name Taser where `Sec-CH-UA` names Edge. A
/// load already on its way keeps the new one. Frames, workers and the request
/// headers are then left alone too.
fn put_back(
    settings: ICoreWebView2Settings2,
    own: HSTRING,
    refused: Rc<Cell<bool>>,
) -> impl FnOnce(Option<String>) + 'static {
    move |reply| {
        if reply.is_some() {
            return;
        }
        refused.set(true);
        // SAFETY: the reply comes on the UI thread, which owns `settings`;
        // `own` lives in this closure.
        match unsafe { settings.SetUserAgent(&own) } {
            Ok(()) => log!("Emulation.setUserAgentOverride failed, pages see Microsoft Edge"),
            Err(e) => {
                log!("Emulation.setUserAgentOverride failed, and the user agent stays changed: {e}")
            }
        }
    }
}

/// The override for an attached frame or worker, and for what it starts.
/// `Network`'s, as a worker has no `Emulation`. The first refused call of a
/// run is logged: a target can simply be gone by now.
fn set_in_session(webview: &ICoreWebView2_11, session: &str, params: &str) -> windows::core::Result<()> {
    static REFUSED: Once = Once::new();
    let session = HSTRING::from(session);
    for (name, params) in [("Network.setUserAgentOverride", params), ("Target.setAutoAttach", AUTO_ATTACH)] {
        let (method, params) = (HSTRING::from(name), HSTRING::from(params));
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, _| {
            if let Err(e) = result {
                // The code only: nothing of the page.
                REFUSED.call_once(|| log!("{name} failed in a frame or worker: {:?}", e.code()));
            }
            Ok(())
        }));
        // SAFETY: UI thread, owned interfaces and handlers (module docs of
        // `native`); the three HSTRINGs outlive the call.
        unsafe { webview.CallDevToolsProtocolMethodForSession(&session, &method, &params, &done)? };
    }
    Ok(())
}

fn report(method: &'static str) -> impl FnOnce(Option<String>) + 'static {
    move |reply| {
        if reply.is_none() {
            log!("{method} failed, the page may see Microsoft Edge");
        }
    }
}
