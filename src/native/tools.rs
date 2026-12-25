//! Settings-driven and menu-driven WebView2 calls: autofill, password saving, the download
//! folder, tracking prevention, Find and Print. Elsewhere (no WebView2) they do nothing.
//!
//! Self-test checks: every function reads or sets a live WebView2 profile
//! or opens its UI, so the in-app self-test calls them and reads back what
//! WebView2 reports: `autofill-on-and-password-save-off-by-default`,
//! `settings-autofill-off-reaches-open-views`,
//! `save-passwords-on-reaches-every-page`,
//! `save-passwords-stays-off-in-a-private-window`,
//! `tracking-prevention-balanced-by-default`,
//! `settings-tracking-strict-reaches-the-profile`,
//! `settings-download-folder-reaches-webview2`,
//! `private-webview-is-in-the-private-profile`,
//! `appearance-dark-sets-both-profiles`, `find-api-starts`,
//! `print-preview-opens`, `new-tab-starts-on-the-new-tab-page-colour`,
//! `new-tab-gives-white-back-once-its-page-is-in`.

use wry::WebView;

#[cfg(windows)]
mod imp {
    use super::*;
    use std::cell::RefCell;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::*;
    use windows::core::{HSTRING, Interface, PWSTR};
    use wry::WebViewExtWindows;

    thread_local! {
        /// The running find session: dropping it would end the search.
        static FIND: RefCell<Option<ICoreWebView2Find>> = const { RefCell::new(None) };
    }

    /// HRESULT the last `Find::Start` completed with (1: not completed yet).
    #[cfg(feature = "selftest")]
    pub static FIND_START: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1);

    /// Autofill of addresses and the like, and offering to save passwords, as
    /// asked (`settings::Settings::page_offers`). Both are the view's whole
    /// profile's. Passwords already saved are filled in even with saving off.
    /// One that fails does not keep the other from being set.
    pub fn apply_content_settings(view: &WebView, autofill: bool, passwords: bool) -> windows::core::Result<()> {
        // SAFETY: UI thread, owned interfaces (module docs); plain booleans.
        unsafe {
            let s = view.webview().Settings()?.cast::<ICoreWebView2Settings4>()?;
            let saving = s.SetIsPasswordAutosaveEnabled(passwords);
            let filling = s.SetIsGeneralAutofillEnabled(autofill);
            saving.and(filling)
        }
    }

    /// (general autofill, password autosave) as the webview has them.
    #[cfg(feature = "selftest")]
    pub fn content_settings(view: &WebView) -> Option<(bool, bool)> {
        use windows::core::BOOL;
        // SAFETY: UI thread, owned interfaces, out parameters (module docs).
        unsafe {
            let s = view.webview().Settings().ok()?.cast::<ICoreWebView2Settings4>().ok()?;
            let (mut a, mut p) = (BOOL(0), BOOL(0));
            s.IsGeneralAutofillEnabled(&mut a).ok()?;
            s.IsPasswordAutosaveEnabled(&mut p).ok()?;
            Some((a.as_bool(), p.as_bool()))
        }
    }

    fn profile(view: &WebView) -> windows::core::Result<ICoreWebView2Profile> {
        // SAFETY: UI thread, owned interfaces (module docs).
        unsafe { view.webview().cast::<ICoreWebView2_13>()?.Profile() }
    }

    /// Whether the view's profile is an InPrivate one (its data in memory).
    /// WebView2 falls back to the default profile on a runtime that cannot
    /// make a private one (`ICoreWebView2Environment10` is missing), without
    /// an error: a private tab must be refused when this is false (`app`).
    pub fn is_private(view: &WebView) -> bool {
        use windows::core::BOOL;
        // SAFETY: UI thread, owned interfaces, out parameter (module docs).
        unsafe {
            let mut on = BOOL(0);
            profile(view).and_then(|p| p.IsInPrivateModeEnabled(&mut on)).is_ok() && on.as_bool()
        }
    }

    /// The profile's name as WebView2 reports it.
    pub fn profile_name(view: &WebView) -> Option<String> {
        // SAFETY: UI thread, owned interfaces, out parameters (module docs).
        unsafe {
            let mut name = PWSTR::null();
            profile(view).ok()?.ProfileName(&mut name).ok()?;
            Some(take_pwstr(name))
        }
    }

    /// Marks the view's profile to be deleted and closes its webviews; the
    /// folder goes when the browser process ends. Only ever a container's
    /// profile: any other is refused. False then, and on a runtime that
    /// cannot.
    pub fn delete_profile(view: &WebView) -> bool {
        if !profile_name(view).is_some_and(|name| crate::containers::is_container_profile(&name)) {
            log!("a profile that is no container's is not deleted");
            return false;
        }
        // SAFETY: UI thread, owned interfaces (module docs).
        let deleted = profile(view).and_then(|p| p.cast::<ICoreWebView2Profile8>()).and_then(|p| unsafe { p.Delete() });
        match deleted {
            Ok(()) => true,
            Err(e) => {
                log!("cannot delete a profile: {e}");
                false
            }
        }
    }

    /// Where the profile saves downloads right now (the selftest reads it).
    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    pub fn download_folder(view: &WebView) -> Option<String> {
        // SAFETY: UI thread, owned interfaces, out parameters (module docs).
        unsafe {
            let mut path = PWSTR::null();
            profile(view).ok()?.DefaultDownloadFolderPath(&mut path).ok()?;
            Some(take_pwstr(path))
        }
    }

    /// Makes `dir` (a folder the caller has seen on the disk, or Windows' own)
    /// the profile's download folder.
    pub fn set_download_folder(view: &WebView, dir: &str) -> bool {
        // SAFETY: UI thread, owned interfaces (module docs); the HSTRING
        // outlives the call.
        unsafe { profile(view).and_then(|p| p.SetDefaultDownloadFolderPath(&HSTRING::from(dir))).is_ok() }
    }

    /// Sets the profile's tracking prevention level
    /// (`COREWEBVIEW2_TRACKING_PREVENTION_LEVEL`: 0 none, 1 basic, 2 balanced, 3 strict).
    pub fn set_tracking(view: &WebView, level: i32) -> bool {
        // SAFETY: UI thread, owned interfaces (module docs); the level goes
        // by value.
        unsafe {
            profile(view)
                .and_then(|p| p.cast::<ICoreWebView2Profile3>())
                .and_then(|p| p.SetPreferredTrackingPreventionLevel(COREWEBVIEW2_TRACKING_PREVENTION_LEVEL(level)))
                .is_ok()
        }
    }

    /// The profile's tracking prevention level as WebView2 reports it.
    #[cfg(feature = "selftest")]
    pub fn tracking(view: &WebView) -> Option<i32> {
        // SAFETY: UI thread, owned interfaces, out parameters (module docs).
        unsafe {
            let p = profile(view).ok()?.cast::<ICoreWebView2Profile3>().ok()?;
            let mut level = COREWEBVIEW2_TRACKING_PREVENTION_LEVEL(-1);
            p.PreferredTrackingPreventionLevel(&mut level).ok()?;
            Some(level.0)
        }
    }

    /// The profile's preferred colour scheme as WebView2 reports it
    /// (`COREWEBVIEW2_PREFERRED_COLOR_SCHEME`: 0 auto, 1 light, 2 dark).
    pub fn color_scheme(view: &WebView) -> Option<i32> {
        // SAFETY: UI thread, owned interfaces, out parameters (module docs).
        unsafe {
            let mut scheme = COREWEBVIEW2_PREFERRED_COLOR_SCHEME(-1);
            profile(view).ok()?.PreferredColorScheme(&mut scheme).ok()?;
            Some(scheme.0)
        }
    }

    /// What `view` shows where its page draws nothing (before the first
    /// paint, or a page with no background), as WebView2 reports it.
    #[cfg(feature = "selftest")]
    pub fn default_background(view: &WebView) -> Option<(u8, u8, u8, u8)> {
        // SAFETY: UI thread, owned interfaces, out parameters (module docs).
        unsafe {
            let mut c = COREWEBVIEW2_COLOR::default();
            view.controller().cast::<ICoreWebView2Controller2>().ok()?.DefaultBackgroundColor(&mut c).ok()?;
            Some((c.R, c.G, c.B, c.A))
        }
    }

    /// Opens WebView2's find bar on `view` (what Ctrl+F does in a page).
    pub fn find(view: &WebView) -> bool {
        // SAFETY: UI thread, owned interfaces and handlers (module docs); the
        // empty HSTRING outlives the call.
        let started = (|| unsafe {
            let find = view.webview().cast::<ICoreWebView2_28>()?.Find()?;
            let options = view.environment().cast::<ICoreWebView2Environment15>()?.CreateFindOptions()?;
            options.SetFindTerm(&HSTRING::new())?;
            options.SetSuppressDefaultFindDialog(false)?;
            find.Start(
                &options,
                &FindStartCompletedHandler::create(Box::new(|_hr| {
                    #[cfg(feature = "selftest")]
                    FIND_START.store(_hr.err().map_or(0, |e| e.code().0), std::sync::atomic::Ordering::Relaxed);
                    Ok(())
                })),
            )?;
            Ok::<_, windows::core::Error>(find)
        })();
        match started {
            Ok(find) => {
                FIND.with(|f| {
                    if let Some(old) = f.borrow_mut().replace(find) {
                        // A search of another page ends.
                        // SAFETY: UI thread, owned interfaces (module docs).
                        unsafe {
                            let _ = old.Stop();
                        }
                    }
                });
                true
            }
            Err(e) => {
                log!("cannot start find: {e}");
                false
            }
        }
    }

    /// Opens WebView2's print preview for `view` (what Ctrl+P does in a page).
    pub fn print(view: &WebView) -> bool {
        // SAFETY: UI thread, owned interfaces (module docs).
        unsafe {
            view.webview()
                .cast::<ICoreWebView2_16>()
                .and_then(|w| w.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER))
                .is_ok()
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn apply_content_settings(_: &WebView, _: bool, _: bool) -> Result<(), ()> {
        Ok(())
    }
    pub fn is_private(_: &WebView) -> bool {
        false
    }
    pub fn profile_name(_: &WebView) -> Option<String> {
        None
    }
    pub fn delete_profile(_: &WebView) -> bool {
        false
    }
    pub fn download_folder(_: &WebView) -> Option<String> {
        None
    }
    pub fn set_download_folder(_: &WebView, _: &str) -> bool {
        false
    }
    pub fn set_tracking(_: &WebView, _: i32) -> bool {
        false
    }
    pub fn color_scheme(_: &WebView) -> Option<i32> {
        None
    }
    #[cfg(feature = "selftest")]
    pub fn default_background(_: &WebView) -> Option<(u8, u8, u8, u8)> {
        None
    }
    pub fn find(_: &WebView) -> bool {
        false
    }
    pub fn print(view: &WebView) -> bool {
        view.print().is_ok()
    }
}

pub use imp::*;
