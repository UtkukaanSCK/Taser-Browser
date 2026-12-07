//! One site's permissions and data, for the site information panel
//! (`site_info`): the profile's non-default permission settings, setting
//! one, and deleting what one origin stored. Elsewhere (no WebView2) the
//! list is empty and every change fails.

use wry::WebView;

/// A permission setting as the profile keeps it: (kind, origin, state),
/// with `COREWEBVIEW2_PERMISSION_KIND` and `COREWEBVIEW2_PERMISSION_STATE`
/// values.
pub type PermissionSetting = (i32, String, i32);

#[cfg(windows)]
mod imp {
    use super::*;
    use std::{cell::Cell, rc::Rc};
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::*;
    use windows::core::{HSTRING, Interface, PWSTR};
    use wry::WebViewExtWindows;

    fn profile4(view: &WebView) -> windows::core::Result<ICoreWebView2Profile4> {
        // SAFETY: UI thread, owned interfaces (module docs).
        unsafe { view.webview().cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile4>() }
    }

    /// A completion not called yet; taken by whichever comes first.
    type Pending<T> = Rc<Cell<Option<Box<dyn FnOnce(T)>>>>;

    /// Calls `done` once: from the handler with the outcome WebView2
    /// reports, or through the cell if the call could not even start.
    fn once<T: 'static>(done: impl FnOnce(T) + 'static) -> (Pending<T>, impl Fn(T)) {
        let cell: Pending<T> = Rc::new(Cell::new(Some(Box::new(done))));
        let later = cell.clone();
        (cell, move |v| {
            if let Some(done) = later.take() {
                done(v);
            }
        })
    }

    /// Every permission setting of the profile that is not "ask" (the
    /// default); `None` if WebView2 could not list them.
    pub fn site_permissions(view: &WebView, done: impl FnOnce(Option<Vec<PermissionSetting>>) + 'static) {
        let (cell, finish) = once(done);
        // SAFETY: UI thread, owned interfaces and handlers (module docs).
        let started = profile4(view).and_then(|p| unsafe {
            p.GetNonDefaultPermissionSettings(&GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(
                move |r, list| {
                    finish(r.ok().and(list).map(|l| read(&l)));
                    Ok(())
                },
            )))
        });
        if let Err(e) = started {
            log!("cannot list site permissions: {e}");
            if let Some(done) = cell.take() {
                done(None);
            }
        }
    }

    fn read(list: &ICoreWebView2PermissionSettingCollectionView) -> Vec<PermissionSetting> {
        let mut out = Vec::new();
        // SAFETY: UI thread (a handler calls it), owned interfaces, out
        // parameters (module docs); the indices asked for are below the
        // count the list gave.
        unsafe {
            let mut n = 0u32;
            if list.Count(&mut n).is_err() {
                return out;
            }
            for i in 0..n {
                let Ok(s) = list.GetValueAtIndex(i) else { continue };
                let (mut kind, mut state, mut origin) =
                    (COREWEBVIEW2_PERMISSION_KIND(0), COREWEBVIEW2_PERMISSION_STATE(0), PWSTR::null());
                if s.PermissionKind(&mut kind).is_ok()
                    && s.PermissionState(&mut state).is_ok()
                    && s.PermissionOrigin(&mut origin).is_ok()
                {
                    out.push((kind.0, take_pwstr(origin), state.0));
                }
            }
        }
        out
    }

    /// Sets permission `kind` of `origin` (`https://host[:port]`) to `state`
    /// (0 ask, 1 allow, 2 block); `done(true)` once WebView2 did.
    pub fn set_site_permission(view: &WebView, kind: i32, origin: &str, state: i32, done: impl FnOnce(bool) + 'static) {
        let (cell, finish) = once(done);
        // SAFETY: UI thread, owned interfaces and handlers (module docs); the
        // origin's HSTRING outlives the call, kind and state go by value.
        let started = profile4(view).and_then(|p| unsafe {
            p.SetPermissionState(
                COREWEBVIEW2_PERMISSION_KIND(kind),
                &HSTRING::from(origin),
                COREWEBVIEW2_PERMISSION_STATE(state),
                &SetPermissionStateCompletedHandler::create(Box::new(move |r| {
                    finish(r.is_ok());
                    Ok(())
                })),
            )
        });
        if let Err(e) = started {
            log!("cannot set a site permission: {e}");
            if let Some(done) = cell.take() {
                done(false);
            }
        }
    }

    /// The DevTools parameters for clearing `origin`'s data, every kind.
    fn clear_params(origin: &str) -> String {
        serde_json::json!({ "origin": origin, "storageTypes": "all" }).to_string()
    }

    /// Deletes what `origin` stored in the profile: its cookies, local and
    /// session storage, IndexedDB, cache storage, service workers and the
    /// rest (DevTools `Storage.clearDataForOrigin`, every storage type).
    /// Other sites' data and the extensions' storage stay.
    pub fn clear_site_data(view: &WebView, origin: &str, done: impl FnOnce(bool) + 'static) {
        let (cell, finish) = once(done);
        let params = clear_params(origin);
        // SAFETY: UI thread, owned interfaces and handlers (module docs); both
        // HSTRINGs outlive the call.
        let started = unsafe {
            view.webview().CallDevToolsProtocolMethod(
                &HSTRING::from("Storage.clearDataForOrigin"),
                &HSTRING::from(params),
                &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |r, _json| {
                    finish(r.is_ok());
                    Ok(())
                })),
            )
        };
        if let Err(e) = started {
            log!("cannot clear site data: {e}");
            if let Some(done) = cell.take() {
                done(false);
            }
        }
    }

    // What runs without a profile. Reading and setting permissions and
    // clearing a site are the in-app self-test's.
    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_completion_runs_once() {
            let got = Rc::new(Cell::new(Vec::new()));
            let g = got.clone();
            let (cell, finish) = once(move |v: u32| {
                let mut all = g.take();
                all.push(v);
                g.set(all);
            });
            finish(1);
            finish(2);
            assert!(cell.take().is_none(), "the handler took it");
            assert_eq!(got.take(), [1]);
            let (cell, finish) = once(|_: u32| panic!("not started: run through the cell"));
            assert!(cell.take().is_some());
            finish(3);
        }

        #[test]
        fn clears_one_origin_with_its_text_kept_as_data() {
            let v: serde_json::Value = serde_json::from_str(&clear_params("https://a.example")).unwrap();
            assert_eq!(v, serde_json::json!({ "origin": "https://a.example", "storageTypes": "all" }));
            let odd = r#"https://x", "storageTypes": "cookies"#;
            let v: serde_json::Value = serde_json::from_str(&clear_params(odd)).unwrap();
            assert_eq!(v["origin"], odd);
            assert_eq!(v["storageTypes"], "all");
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn site_permissions(_: &WebView, done: impl FnOnce(Option<Vec<PermissionSetting>>) + 'static) {
        done(None);
    }
    pub fn set_site_permission(_: &WebView, _: i32, _: &str, _: i32, done: impl FnOnce(bool) + 'static) {
        done(false);
    }
    pub fn clear_site_data(_: &WebView, _: &str, done: impl FnOnce(bool) + 'static) {
        done(false);
    }
}

pub use imp::*;
