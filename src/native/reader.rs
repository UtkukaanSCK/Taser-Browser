//! The reader view's extraction (`crate::reader`): a script run in an isolated
//! world of a page, through the DevTools protocol, so the page's own scripts
//! cannot change what it runs on. There is no fallback to the page's world.
//! Elsewhere (no WebView2) there is no answer.

use wry::WebView;

#[cfg(windows)]
mod imp {
    use super::*;
    use serde_json::{Value, json};
    use std::{cell::Cell, rc::Rc};
    use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;
    use windows::core::HSTRING;
    use wry::WebViewExtWindows;

    /// The isolated world's name.
    const WORLD: &str = "taser-reader";
    /// How long the script may run before WebView2 stops it, in milliseconds.
    const TIME_LIMIT_MS: u32 = 3_000;

    /// What runs when the chain of calls ends, once.
    type Done = Rc<Cell<Option<Box<dyn FnOnce(Option<String>)>>>>;

    fn finish(done: &Done, answer: Option<String>) {
        if let Some(f) = done.take() {
            f(answer);
        }
    }

    /// Calls `method`; `then` gets the answer's JSON. A call that cannot start
    /// or that WebView2 reports as failed ends the chain.
    fn call(wv: &ICoreWebView2, method: &str, params: &Value, done: Done, then: impl FnOnce(String, Done) + 'static) {
        let (method_w, params_w) = (HSTRING::from(method), HSTRING::from(params.to_string()));
        let (next, failed) = (done.clone(), done);
        // SAFETY: UI thread, owned interfaces and handlers (module docs); both
        // HSTRINGs outlive the call.
        let started = unsafe {
            wv.CallDevToolsProtocolMethod(
                &method_w,
                &params_w,
                &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, answer| {
                    match result {
                        Ok(()) => then(answer, next),
                        Err(_) => finish(&next, None),
                    }
                    Ok(())
                })),
            )
        };
        if let Err(e) = started {
            log!("reader: {method} did not start: {e}");
            finish(&failed, None);
        }
    }

    /// The string or number at `path` (a JSON pointer) of `answer`.
    fn field(answer: &str, path: &str) -> Option<Value> {
        serde_json::from_str::<Value>(answer).ok()?.pointer(path).cloned()
    }

    /// Runs `script` in an isolated world of `view`'s page and gives `done`
    /// DevTools' answer to `Runtime.evaluate`, or None.
    pub fn extract_article(view: &WebView, script: &'static str, done: impl FnOnce(Option<String>) + 'static) {
        let wv = view.webview();
        let done: Done = Rc::new(Cell::new(Some(Box::new(done))));
        let (a, b) = (wv.clone(), wv.clone());
        call(&wv, "Page.getFrameTree", &json!({}), done, move |answer, done| {
            let Some(frame) = field(&answer, "/frameTree/frame/id").filter(Value::is_string) else {
                return finish(&done, None);
            };
            let params = json!({ "frameId": frame, "worldName": WORLD });
            call(&a, "Page.createIsolatedWorld", &params, done, move |answer, done| {
                let Some(context) = field(&answer, "/executionContextId").filter(Value::is_i64) else {
                    return finish(&done, None);
                };
                let params = json!({
                    "expression": script,
                    "contextId": context,
                    "returnByValue": true,
                    "silent": true,
                    "timeout": TIME_LIMIT_MS,
                });
                call(&b, "Runtime.evaluate", &params, done, |answer, done| finish(&done, Some(answer)));
            });
        });
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn reads_the_ids_it_needs_and_nothing_else() {
            let tree = r#"{"frameTree":{"frame":{"id":"F1","url":"https://example.com/"}}}"#;
            assert_eq!(field(tree, "/frameTree/frame/id"), Some(json!("F1")));
            assert_eq!(field(r#"{"executionContextId":7}"#, "/executionContextId"), Some(json!(7)));
            for bad in ["", "{}", "[]", "nonsense"] {
                assert_eq!(field(bad, "/frameTree/frame/id"), None, "{bad}");
            }
        }

        #[test]
        fn a_chain_ends_once() {
            let got = Rc::new(Cell::new(0));
            let g = got.clone();
            let done: Done = Rc::new(Cell::new(Some(Box::new(move |_| g.set(g.get() + 1)))));
            finish(&done, None);
            finish(&done, Some(String::new()));
            assert_eq!(got.get(), 1);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn extract_article(_: &WebView, _: &'static str, done: impl FnOnce(Option<String>) + 'static) {
        done(None);
    }
}

pub use imp::extract_article;
