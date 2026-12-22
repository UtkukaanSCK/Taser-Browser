//! Suspending a tab's page and resuming it (ICoreWebView2_3, `sleep`),
//! seeing that a page asks for a permission, and seeing that a
//! picture-in-picture window is open.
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
//! `a-tab-that-asked-for-a-permission-stays-awake`,
//! `a-tab-with-a-picture-in-picture-window-stays-awake`,
//! `a-tab-sleeps-once-that-window-is-closed`.

use super::Proxy;
use crate::tabs::TabId;
use wry::WebView;

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::app::{PageEvent, UserEvent};
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::*;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetClassNameW, GetWindowLongPtrW, GetWindowThreadProcessId, IsWindowVisible,
        WS_EX_TOPMOST,
    };
    use windows::core::{BOOL, Interface};
    use wry::WebViewExtWindows;

    /// What `floating_window_open` looks for, and whether it was there.
    struct Search {
        process: u32,
        found: bool,
    }

    /// Whether the WebView2 browser process that shows `view` has a
    /// picture-in-picture window open: a visible, always-on-top window of its
    /// own (the pages are child windows of Taser's). Which tab's video is in
    /// it cannot be told. A failed look says yes.
    pub fn floating_window_open(view: &WebView) -> bool {
        let mut search = Search { process: 0, found: false };
        // SAFETY: UI thread, owned interfaces, out parameters (module docs).
        if unsafe { view.webview().BrowserProcessId(&mut search.process) }.is_err() {
            return true;
        }
        // SAFETY: the parameter is the address of `search`, which outlives the
        // call; `EnumWindows` calls `look` on this thread before it returns.
        let listed = unsafe { EnumWindows(Some(look), LPARAM(&raw mut search as isize)) };
        listed.is_err() || search.found
    }

    /// One top-level window of `floating_window_open`'s list. It always asks
    /// for the next, so that only a failed list is an error.
    unsafe extern "system" fn look(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` is the `&mut Search` `floating_window_open` passed,
        // alive and touched by nothing else while `EnumWindows` runs.
        let search = unsafe { &mut *(search.0 as *mut Search) };
        let (mut process, mut class) = (0u32, [0u16; 64]);
        // SAFETY: a window the system just listed (one that has gone makes
        // these return nothing); the out parameters are locals, and the class
        // name is cut to the buffer's length.
        let (topmost, length) = unsafe {
            GetWindowThreadProcessId(window, Some(&mut process));
            if process != search.process || !IsWindowVisible(window).as_bool() {
                return true.into();
            }
            let style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
            (style & WS_EX_TOPMOST.0 != 0, GetClassNameW(window, &mut class))
        };
        let class = usize::try_from(length).ok().and_then(|n| class.get(..n)).unwrap_or_default();
        search.found |= topmost && String::from_utf16_lossy(class).starts_with("Chrome_WidgetWin");
        true.into()
    }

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
    pub fn floating_window_open(_: &WebView) -> bool {
        true
    }
    #[cfg(feature = "selftest")]
    pub fn is_suspended(_: &WebView) -> bool {
        false
    }
    pub fn attach_permission_watch(_: &WebView, _: TabId, _: &Proxy) -> Result<(), ()> {
        Ok(())
    }
}

pub use imp::*;
