//! DevTools protocol calls made by the host (`pip`, `page_tools`). The
//! protocol reaches what `ExecuteScript` cannot: a script world of Taser's
//! own, where the page's scripts cannot replace what is called, and a script
//! run with or without a user gesture, as asked (`ExecuteScript` always has
//! one). Elsewhere (no WebView2) every call fails.
//!
//! Self-test checks: `pip-shortcut-puts-the-video-in-picture-in-picture`,
//! `leaving-page-fullscreen-lends-no-gesture`.

use wry::WebView;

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

    impl DevTools {
        /// Calls `method` with `params` (JSON). `done` gets the reply's JSON,
        /// or `None` if the call failed or the reply is too long. It is
        /// called at most once, on the UI thread (never, if WebView2 drops
        /// the call with its webview).
        pub fn call(&self, method: &str, params: &str, done: impl FnOnce(Option<String>) + 'static) {
            let (cell, finish) = once(done);
            let (name, params) = (HSTRING::from(method), HSTRING::from(params));
            let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json| {
                finish(result.ok().map(|()| json).filter(|j| j.len() <= REPLY_MAX));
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
    }
}

pub use imp::*;
