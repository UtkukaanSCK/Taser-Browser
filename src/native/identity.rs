//! Puts the browser identity (`crate::identity`: Chromium and Taser, not
//! Microsoft Edge) on the webviews that show web content.
//!
//! Two things are set on each, before its first navigation: the user agent
//! setting, which also reaches requests the DevTools protocol does not, and
//! the protocol's override, which alone changes `Sec-CH-UA` and
//! `navigator.userAgentData`. A frame of another site and a dedicated worker
//! are protocol targets of their own, so each is attached to as it appears
//! and given the override too. None is paused for that: pausing (or attaching
//! to service workers) left pages waiting forever.
//!
//! What still says Microsoft Edge: shared and service workers, the request
//! for the script of a worker started by a worker, and now and then a worker
//! that asks before the override reaches it (docs/privacy-and-security.md).
//!
//! The engine is asked what it is once a run, by a hidden page of Taser's own
//! in the UI's profile. That page has no IPC handler, is served by us and
//! reaches no network.
//!
//! Self-test checks: `identity-headers-name-taser-not-edge`,
//! `identity-seen-by-pages`.

use crate::identity::{Identity, PROBE_JS, attached_session};
use crate::native::DevTools;
use crate::native::devtools::value;
use std::cell::OnceCell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tao::window::Window;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2_11, ICoreWebView2Environment, ICoreWebView2Settings2,
};
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, DevToolsProtocolEventReceivedEventHandler,
    NavigationCompletedEventHandler, take_pwstr,
};
use windows::core::{HSTRING, Interface, PWSTR, w};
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
    pub fn apply(&mut self, view: &WebView) {
        if let Some(identity) = self.known()
            && let Err(e) = set(&view.webview(), identity)
        {
            log!("the browser identity was not set, the page may see Microsoft Edge: {e}");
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
    DevTools::of(webview).call("Runtime.evaluate", &params.to_string(), move |reply| {
        let identity = match reply.as_deref().and_then(value) {
            Some(reply) => Identity::from_engine(reply).map_err(|why| why.to_string()),
            None => Err("it gave no answer".to_owned()),
        };
        let identity =
            identity.inspect_err(|why| log!("the engine's identity is left as it is: {why}")).ok().map(Rc::new);
        // A second load of the page would answer the same.
        let _ = found.set(identity);
    });
}

fn set(webview: &ICoreWebView2, identity: Rc<Identity>) -> windows::core::Result<()> {
    let user_agent = HSTRING::from(identity.user_agent());
    // SAFETY: UI thread, owned interfaces (module docs of `native`); the
    // HSTRING outlives the call.
    unsafe { webview.Settings()?.cast::<ICoreWebView2Settings2>()?.SetUserAgent(&user_agent)? };
    let tools = DevTools::of(webview.clone());
    tools.call("Emulation.setUserAgentOverride", identity.params(), report("Emulation.setUserAgentOverride"));
    // Without sessions there is no override to give an attached target,
    // and attaching alone would make workers say Edge.
    webview.cast::<ICoreWebView2_11>()?;
    let handler = DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |sender, args| {
        let (Some(webview), Some(args)) = (sender, args) else { return Ok(()) };
        let mut event = PWSTR::null();
        // SAFETY: UI thread, the handler's own arguments; `event` is the
        // out parameter (module docs of `native`).
        unsafe { args.ParameterObjectAsJson(&mut event)? };
        let event = take_pwstr(event);
        if event.len() <= EVENT_MAX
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
    tools.call("Target.setAutoAttach", AUTO_ATTACH, report("Target.setAutoAttach"));
    Ok(())
}

/// The override for an attached frame or worker, and for what it starts.
/// `Network`'s, as a worker has no `Emulation`. A target can be gone by
/// now, so the replies are not looked at.
fn set_in_session(webview: &ICoreWebView2_11, session: &str, params: &str) -> windows::core::Result<()> {
    let session = HSTRING::from(session);
    for (method, params) in [("Network.setUserAgentOverride", params), ("Target.setAutoAttach", AUTO_ATTACH)] {
        let (method, params) = (HSTRING::from(method), HSTRING::from(params));
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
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
