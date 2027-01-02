//! DevTools protocol calls made by the host (`pip`, `page_tools`, `popup`,
//! `identity`, `error_page`, `edit_menu`, `nav_list`). The protocol reaches
//! what `ExecuteScript` cannot: a script world of Taser's own, where the
//! page's scripts cannot replace what is called, and a script run with or
//! without a user gesture, as asked (`ExecuteScript` always has one).
//! Elsewhere (no WebView2) every call fails.
//!
//! Self-test checks: `pip-shortcut-puts-the-video-in-picture-in-picture`,
//! `leaving-page-fullscreen-lends-no-gesture`,
//! `hung-page-is-back-after-a-reload`,
//! `ext-popup-measured-without-a-gesture`.

use serde_json::{Value, json};
use wry::WebView;

/// Runs `js` in the page's own world without a user gesture. With
/// `evaluate_script` the page gets one, and could open a pop-up with it.
/// `done` gets the script's value, or `None` if it threw, could not run or
/// answered more than `VALUE_MAX` (at most once, on the UI thread, as
/// `DevTools::call`).
pub fn run_without_gesture(view: &WebView, js: &str, done: impl FnOnce(Option<Value>) + 'static) {
    devtools(view).run_without_gesture(js, done);
}

/// Ends the renderer of `view`'s page, one that hangs too: the engine does
/// that off the thread the page keeps busy. Every page that shares the
/// renderer goes with it. WebView2 then reports the renderer's exit.
pub fn end_page(view: &WebView) {
    devtools(view).call("Page.crash", "{}", |_| {});
}

impl DevTools {
    /// `run_without_gesture`, for one who holds the protocol, not the view.
    pub fn run_without_gesture(&self, js: &str, done: impl FnOnce(Option<Value>) + 'static) {
        // By value: else DevTools keeps a handle to an object that comes back.
        let params = json!({ "expression": js, "userGesture": false, "returnByValue": true });
        self.call("Runtime.evaluate", &params.to_string(), |reply| done(reply.as_deref().and_then(value)));
    }
}

/// Longest reply to a script taken (bytes of JSON). The page can change what
/// a script of ours answers, and the reply is read on the UI thread.
const VALUE_MAX: usize = 64 * 1024;

/// The value in a `Runtime.evaluate` reply; `None` for a thrown one, or one
/// too long.
pub(super) fn value(reply: &str) -> Option<Value> {
    if reply.len() > VALUE_MAX {
        return None;
    }
    let mut reply: Value = serde_json::from_str(reply).ok()?;
    if reply.get("exceptionDetails").is_some() {
        return None;
    }
    reply.pointer_mut("/result/value").map(Value::take)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::native::once;
    use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;
    use windows::core::HSTRING;
    use wry::WebViewExtWindows;

    /// Longest reply taken (bytes of JSON); a longer one counts as failed.
    /// `Page.getFrameTree` lists every frame's address, which a page chooses.
    const REPLY_MAX: usize = 4 * 1024 * 1024;

    /// One webview's DevTools protocol, to keep for calls made one after
    /// another from their completion handlers (UI thread only).
    #[derive(Clone)]
    pub struct DevTools(ICoreWebView2);

    pub fn devtools(view: &WebView) -> DevTools {
        DevTools(view.webview())
    }

    /// For a WebView2 handler, which is given the interface and no `WebView`.
    impl From<ICoreWebView2> for DevTools {
        fn from(webview: ICoreWebView2) -> Self {
            DevTools(webview)
        }
    }

    impl DevTools {
        /// The protocol of the webview a WebView2 handler was given.
        pub(in crate::native) fn of(webview: ICoreWebView2) -> Self {
            DevTools(webview)
        }

        /// Calls `method` with `params` (JSON). `done` gets the reply's JSON,
        /// or `None` if the call failed or the reply is too long. It is
        /// called at most once, on the UI thread (never, if WebView2 drops
        /// the call with its webview).
        pub fn call(&self, method: &str, params: &str, done: impl FnOnce(Option<String>) + 'static) {
            self.call_up_to(REPLY_MAX, method, params, done);
        }

        /// `call`, taking a reply of at most `max` bytes: a picture
        /// (`full_page`) is far longer than anything else asked for.
        pub fn call_up_to(&self, max: usize, method: &str, params: &str, done: impl FnOnce(Option<String>) + 'static) {
            let (cell, finish) = once(done);
            let (name, params) = (HSTRING::from(method), HSTRING::from(params));
            let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json| {
                finish(result.ok().map(|()| json).filter(|j| j.len() <= max));
                Ok(())
            }));
            // SAFETY: UI thread, owned interfaces and handlers (module docs);
            // both HSTRINGs outlive the call.
            let started = unsafe { self.0.CallDevToolsProtocolMethod(&name, &params, &handler) };
            if let Err(e) = started {
                log!("cannot call {method}: {e}");
                if let Some(done) = cell.take() {
                    done(None);
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    #[derive(Clone)]
    pub struct DevTools;

    pub fn devtools(_: &WebView) -> DevTools {
        DevTools
    }

    impl DevTools {
        pub fn call(&self, _: &str, _: &str, done: impl FnOnce(Option<String>) + 'static) {
            done(None);
        }

        pub fn call_up_to(&self, _: usize, _: &str, _: &str, done: impl FnOnce(Option<String>) + 'static) {
            done(None);
        }
    }
}

pub use imp::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_comes_back_and_a_thrown_one_does_not() {
        assert_eq!(value(r#"{"result":{"type":"object","value":[216,90]}}"#), Some(json!([216, 90])));
        assert_eq!(value(r#"{"result":{"type":"object","subtype":"null","value":null}}"#), Some(Value::Null));
        for none in [
            r#"{"result":{"type":"undefined"}}"#,
            r#"{"result":{"type":"number","value":1},"exceptionDetails":{"text":"Uncaught"}}"#,
            "{}",
            "[]",
            "",
        ] {
            assert_eq!(value(none), None, "{none}");
        }
    }

    #[test]
    fn a_reply_too_long_has_no_value() {
        let reply = |n: usize| format!(r#"{{"result":{{"value":"{}"}}}}"#, "a".repeat(n));
        let around = reply(0).len();
        assert!(value(&reply(VALUE_MAX - around)).is_some());
        assert_eq!(value(&reply(VALUE_MAX - around + 1)), None);
    }
}
