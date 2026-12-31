//! Puts the browser identity (`crate::identity`: Chromium and Taser, not
//! Microsoft Edge) on the webviews that show web content.
//!
//! Three things are set on each, before its first navigation: the user agent
//! setting, which also reaches requests the DevTools protocol does not; the
//! protocol's override, which alone changes `navigator.userAgentData` and
//! what `Sec-CH-UA` the engine writes; and a request hook that puts right the
//! client hint headers still naming Edge. A frame of another site and a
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
//! The engine is asked what it is once a run, by a hidden page of Taser's own
//! in the UI's profile, and the override is tried on that page first: an
//! engine that refuses it keeps its own identity on every content view. The
//! page has no IPC handler, is served by us and reaches no network.
//!
//! Self-test checks: `identity-headers-name-taser-not-edge`,
//! `identity-seen-by-pages`, `identity-seen-by-a-cross-site-frame`,
//! `identity-seen-by-a-worker`, `identity-headers-of-a-cross-site-frame`,
//! `identity-headers-of-what-a-cross-site-frame-names`,
//! `identity-headers-of-a-window-a-page-opens`,
//! `identity-seen-by-a-window-a-page-opens`,
//! `identity-seen-by-a-frame-in-that-window`,
//! `identity-seen-in-a-private-tab`.

use crate::identity::{BRANDS_HEADER, Identity, PROBE_JS, attached_session, names_edge};
use crate::native::DevTools;
use crate::native::devtools::value;
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Once;
use std::time::{Duration, Instant};
use tao::window::Window;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT, ICoreWebView2, ICoreWebView2_11,
    ICoreWebView2Deferral, ICoreWebView2Environment, ICoreWebView2HttpRequestHeaders, ICoreWebView2Settings2,
};
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, DevToolsProtocolEventReceivedEventHandler,
    NavigationCompletedEventHandler, NavigationStartingEventHandler, WebResourceRequestedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};
use windows::core::{BOOL, HSTRING, Interface, PWSTR, w};
use wry::{WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

/// The probe's page. `.invalid` never resolves, so should the request not
/// be answered by us it still goes nowhere.
const SCHEME: &str = "xbid";
const PROBE_URL: &str = "https://xbid.probe.invalid/";

/// How long after it was asked a content view waits for the engine.
const WAIT: Duration = Duration::from_secs(3);

/// Frames and dedicated workers only, never paused.
const AUTO_ATTACH: &str = r#"{"autoAttach":true,"waitForDebuggerOnStart":false,"flatten":true,"filter":[{"type":"iframe"},{"type":"worker"}]}"#;

/// Longest `Target.attachedToTarget` event read (bytes of JSON); it holds
/// the target's address, which the page chooses.
const EVENT_MAX: usize = 4 * 1024 * 1024;

/// The engine's answer, once it has given it (`None` if unusable).
type Answer = Rc<OnceCell<Option<Rc<Identity>>>>;

enum State {
    Asking { _probe: WebView, answer: Answer, deadline: Instant },
    Known(Rc<Identity>),
    Unknown,
}

/// The identity content views are given, once the engine has said what it
/// is.
pub struct BrowserIdentity(State);

impl BrowserIdentity {
    /// Asks the engine, without waiting for it.
    pub fn ask(window: &Window, context: &mut WebContext, environment: &ICoreWebView2Environment) -> Self {
        match probe(window, context, environment) {
            Ok((_probe, answer)) => Self(State::Asking { _probe, answer, deadline: Instant::now() + WAIT }),
            Err(e) => {
                log!("cannot ask the engine what it is, pages see Microsoft Edge: {e}");
                Self(State::Unknown)
            }
        }
    }

    /// Sets the identity on a new content view, before its first
    /// navigation. Waits for the engine's answer, at most until `WAIT`
    /// after it was asked. A failure is logged: the view loads either way.
    pub fn apply(&mut self, view: &WebView, window: bool) {
        if let Some(identity) = self.known()
            && let Err(e) = set(&view.webview(), identity, window)
        {
            log!("the browser identity was not set, the page may see Microsoft Edge: {e}");
        }
    }

    /// Sets the override again on a view just handed to a page as the window
    /// it opened. WebView2 then replaces what is in the view, and the new
    /// contents have neither the override nor, after their first request, the
    /// user agent setting. The hooks `apply` made stay.
    pub fn apply_again(&mut self, view: &WebView) {
        if let Some(identity) = self.known()
            && let Err(e) = set_in_window(&view.webview(), identity)
        {
            log!("a window a page opened may see Microsoft Edge: {e}");
        }
    }

    fn known(&mut self) -> Option<Rc<Identity>> {
        if let State::Asking { answer, deadline, .. } = &self.0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if !crate::native::pump_until(left, &|| answer.get().is_some()) {
                // A later view takes the answer, should one still come.
                log!("the engine has not said what it is yet");
                return None;
            }
            // The probe's webview goes with the state.
            self.0 = match answer.get().cloned().flatten() {
                Some(identity) => State::Known(identity),
                None => State::Unknown,
            };
        }
        match &self.0 {
            State::Known(identity) => Some(identity.clone()),
            State::Asking { .. } | State::Unknown => None,
        }
    }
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
            Some(reply) => Identity::from_engine(reply).map_err(|why| why.to_string()),
            None => Err("it gave no answer".to_owned()),
        };
        // A second load of the page would answer the same: `found` keeps the
        // first.
        match identity {
            Ok(identity) => try_override(&tools, Rc::new(identity), found),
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
fn try_override(tools: &DevTools, identity: Rc<Identity>, found: Answer) {
    let tried = identity.clone();
    tools.call("Emulation.setUserAgentOverride", tried.params(), move |reply| {
        if reply.is_none() {
            log!("Emulation.setUserAgentOverride is refused, pages see Microsoft Edge");
        }
        let _ = found.set(reply.map(|_| identity));
    });
}

thread_local! { static NTH: Cell<u32> = const { Cell::new(0) }; }

/// DIAG: the window variants whose old contents get no protocol call.
fn quiet(window: bool) -> bool {
    window && matches!(NTH.get(), 2 | 4 | 5)
}

/// DIAG: a session of our own on the page, with the override in it.
fn own_session(
    tools: DevTools,
    webview: ICoreWebView2,
    method: &'static str,
    params: String,
    done: impl FnOnce(String) + 'static,
) {
    let t = tools.clone();
    tools.call("Target.getTargetInfo", "{}", move |r| {
        let id = r.as_deref().and_then(|r| serde_json::from_str::<serde_json::Value>(r).ok());
        let id = id.and_then(|v| v.pointer("/targetInfo/targetId").and_then(|v| v.as_str()).map(str::to_owned));
        let Some(id) = id else { return done(format!("no target {r:?}")) };
        let ask = serde_json::json!({ "targetId": id, "flatten": true }).to_string();
        t.call("Target.attachToTarget", &ask, move |r| {
            let Some(session) = r.as_deref().and_then(attached_session) else {
                return done(format!("no session {r:?}"));
            };
            let (cell, finish) = crate::native::once(done);
            drop(cell);
            let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json| {
                finish(format!("{result:?} {json}"));
                Ok(())
            }));
            let Ok(webview) = webview.cast::<ICoreWebView2_11>() else { return };
            // SAFETY: as elsewhere here.
            let _ = unsafe {
                webview.CallDevToolsProtocolMethodForSession(
                    &HSTRING::from(session),
                    &HSTRING::from(method),
                    &HSTRING::from(params),
                    &handler,
                )
            };
        });
    });
}

fn set(webview: &ICoreWebView2, identity: Rc<Identity>, window: bool) -> windows::core::Result<()> {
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
    let refused = Rc::new(Cell::new(false));
    if !quiet(window) {
        tools.call("Emulation.setUserAgentOverride", identity.params(), put_back(settings, own, refused.clone()));
    }
    rewrite_hints(webview, identity.clone(), refused.clone())?;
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
    if !quiet(window) {
        tools.call("Target.setAutoAttach", AUTO_ATTACH, report("Target.setAutoAttach"));
    }
    Ok(())
}

/// The override once more for a window a page opened: as its navigation
/// starts, when the new contents are there, and again on its document's
/// request, which is held until the engine has answered. Without the hold the
/// page's first script still read Edge's brands.
fn set_in_window(webview: &ICoreWebView2, identity: Rc<Identity>) -> windows::core::Result<()> {
    const OVERRIDE: &str = "Emulation.setUserAgentOverride";
    let tools = DevTools::of(webview.clone());
    let nth = NTH.replace(NTH.get() + 1);
    let t0 = Instant::now();
    #[cfg(feature = "selftest")]
    let say = move |m: String| crate::selftest::trace(&format!("DIAG w{nth} +{}us {m}", t0.elapsed().as_micros()));
    #[cfg(not(feature = "selftest"))]
    let say = move |m: String| drop((m, t0));
    say("set_in_window".into());
    let (now, ours) = (tools.clone(), identity.clone());
    let starting = NavigationStartingEventHandler::create(Box::new(move |_, args| {
        let mut uri = PWSTR::null();
        if let Some(args) = args {
            // SAFETY: as elsewhere here.
            unsafe { args.Uri(&mut uri)? };
        }
        say(format!("starting {}", take_pwstr(uri)));
        if matches!(nth, 2 | 5) {
            now.call(OVERRIDE, ours.params(), move |r| say(format!("starting override {r:?}")));
        }
        now.call("Target.setAutoAttach", AUTO_ATTACH, report("Target.setAutoAttach"));
        Ok(())
    }));
    let held = Cell::new(false);
    let webview2 = webview.clone();
    let settings = {
        // SAFETY: as elsewhere here.
        unsafe { webview.Settings()?.cast::<ICoreWebView2Settings2>()? }
    };
    let requested = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
        // SAFETY: UI thread, the handler's own arguments; `context` is the
        // out parameter (module docs of `native`).
        unsafe { args.ResourceContext(&mut context)? };
        let mut uri = PWSTR::null();
        // SAFETY: as above.
        unsafe { args.Request()?.Uri(&mut uri)? };
        say(format!("request {} {}", context.0, take_pwstr(uri)));
        if context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT && !held.replace(true) {
            // SAFETY: as above.
            let id = hold(unsafe { args.GetDeferral()? });
            let _ = &settings;
            let params = identity.params().to_owned();
            let look = tools.clone();
            let done = move |r: String| {
                say(format!("held {r}"));
                let_go(id);
                look.call(
                    "Runtime.evaluate",
                    r#"{"expression":"location.href+' '+navigator.userAgent+JSON.stringify(navigator.userAgentData)"}"#,
                    move |r| say(format!("page says {r:?}")),
                );
            };
            match nth {
                0 | 4 => own_session(tools.clone(), webview2.clone(), OVERRIDE, params, done),
                3 => own_session(tools.clone(), webview2.clone(), "Network.setUserAgentOverride", params, done),
                1 => {
                    let again = tools.clone();
                    tools.call(OVERRIDE, r#"{"userAgent":""}"#, move |r| {
                        say(format!("cleared {r:?}"));
                        again.call(OVERRIDE, &params, move |r| done(format!("{r:?}")));
                    });
                }
                2 => tools.call(OVERRIDE, &params, move |r| done(format!("{r:?}"))),
                _ => done("not held".into()),
            }
        }
        Ok(())
    }));
    let mut token = 0i64;
    // SAFETY: UI thread, owned interfaces and handlers (module docs of
    // `native`); `token` is a local out parameter. The handlers go with the
    // webview, and the filter for the requests is `rewrite_hints`'s.
    unsafe {
        webview.add_NavigationStarting(&starting, &mut token)?;
        webview.add_WebResourceRequested(&requested, &mut token)
    }
}

/// Longest a window's first request waits for the engine's answer, in
/// milliseconds. The answer comes from the page's process, which another page
/// can keep busy.
const HOLD_MS: u32 = 1000;

thread_local! {
    /// The requests held, by their timer. Only the UI thread uses it.
    static HELD: RefCell<Vec<(usize, ICoreWebView2Deferral)>> = const { RefCell::new(Vec::new()) };
}

/// Holds a request until `let_go`, or `HOLD_MS`. With no timer to be had it is
/// not held (0, which no timer has).
fn hold(deferral: ICoreWebView2Deferral) -> usize {
    // SAFETY: a timer of this thread with no window; `late` is a function.
    let id = unsafe { SetTimer(None, 0, HOLD_MS, Some(late)) };
    HELD.with_borrow_mut(|held| held.push((id, deferral)));
    if id == 0 {
        let_go(id);
    }
    id
}

/// Lets the request held as `id` go on; nothing if it has already.
fn let_go(id: usize) {
    let held = HELD.with_borrow_mut(|held| held.iter().position(|(h, _)| *h == id).map(|i| held.remove(i)));
    let Some((_, deferral)) = held else { return };
    // SAFETY: UI thread, a timer and an owned interface of its own. Both can
    // fail only for a timer or a webview that is gone.
    unsafe {
        let _ = KillTimer(None, id);
        let _ = deferral.Complete();
    }
}

/// # Safety
///
/// Only Windows calls it, for a timer of `hold`, on the thread that set it.
unsafe extern "system" fn late(_: HWND, _: u32, id: usize, _: u32) {
    log!("a window a page opened did not wait for its identity");
    let_go(id);
}

/// Hooks the view's requests, those of its frames and workers too, and puts
/// right the client hint headers that still name Edge. A frame of another
/// site asks for what its HTML names before the override has reached it.
fn rewrite_hints(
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
    let brands = HSTRING::from(BRANDS_HEADER);
    if !has(&brands)? {
        return Ok(());
    }
    let mut value = PWSTR::null();
    // SAFETY: as above; `value` is the out parameter.
    unsafe { headers.GetHeader(&brands, &mut value)? };
    if !names_edge(&take_pwstr(value)) {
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
