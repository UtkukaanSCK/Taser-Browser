//! Suspending a tab's page and resuming it (ICoreWebView2_3, `sleep`), and
//! seeing that a page asks for a permission.
//!
//! WebView2 suspends only a hidden webview, resumes one that becomes visible
//! or is navigated, and refuses (the completion says so) a page it must keep
//! running: one with sound, capturing the camera, microphone or screen,
//! holding a Web Lock or an IndexedDB transaction, and a few others
//! (learn.microsoft.com, `TrySuspend` and Edge's sleeping tabs FAQ). Runtimes
//! without the interface refuse every time.
//!
//! Self-test checks: only a live WebView2 can be suspended, so the in-app
//! self-test does it: `an-unused-tab-is-suspended`,
//! `a-woken-tab-keeps-its-state-and-runs-script`,
//! `a-tab-that-asked-for-a-permission-stays-awake`.

use super::Proxy;
use crate::tabs::TabId;
use wry::WebView;

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::app::{PageEvent, UserEvent};
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::*;
    use windows::core::Interface;
    use wry::WebViewExtWindows;

    /// Asks for the hidden webview of `tab` to be suspended. A refusal comes
    /// back later as `PageEvent::SleepRefused`.
    pub fn suspend(view: &WebView, tab: TabId, proxy: &Proxy) -> windows::core::Result<()> {
        let wv = view.webview().cast::<ICoreWebView2_3>()?;
        let p = proxy.clone();
        let done = TrySuspendCompletedHandler::create(Box::new(move |result, suspended| {
            if result.is_err() || !suspended {
                let _ = p.send_event(UserEvent::Page(tab, PageEvent::SleepRefused));
            }
            Ok(())
        }));
        // SAFETY: UI thread, owned interfaces and handlers (module docs).
        unsafe { wv.TrySuspend(&done) }
    }

    /// Resumes a suspended page; nothing for one that is running.
    pub fn resume(view: &WebView) {
        let Ok(wv) = view.webview().cast::<ICoreWebView2_3>() else { return };
        // SAFETY: UI thread, owned interfaces (module docs).
        if let Err(e) = unsafe { wv.Resume() } {
            log!("a tab's page could not be resumed: {e}");
        }
    }

    #[cfg(feature = "selftest")]
    pub fn is_suspended(view: &WebView) -> bool {
        let Ok(wv) = view.webview().cast::<ICoreWebView2_3>() else { return false };
        let mut suspended = windows::core::BOOL(0);
        // SAFETY: UI thread, owned interfaces, out parameters (module docs).
        unsafe { wv.IsSuspended(&mut suspended) }.is_ok() && suspended.as_bool()
    }

    /// Reports each permission the page of `tab` asks for. The question
    /// itself is left to WebView2: the handler decides nothing.
    pub fn attach_permission_watch(view: &WebView, tab: TabId, proxy: &Proxy) -> windows::core::Result<()> {
        let mut token = 0i64;
        let p = proxy.clone();
        // SAFETY: UI thread, owned interfaces, out parameters and handlers
        // (module docs).
        unsafe {
            view.webview().add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(move |_, _| {
                    let _ = p.send_event(UserEvent::Page(tab, PageEvent::PermissionAsked));
                    Ok(())
                })),
                &mut token,
            )
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn suspend(_: &WebView, _: TabId, _: &Proxy) -> Result<(), ()> {
        Err(())
    }
    pub fn resume(_: &WebView) {}
    #[cfg(feature = "selftest")]
    pub fn is_suspended(_: &WebView) -> bool {
        false
    }
    pub fn attach_permission_watch(_: &WebView, _: TabId, _: &Proxy) -> Result<(), ()> {
        Ok(())
    }
}

pub use imp::*;
