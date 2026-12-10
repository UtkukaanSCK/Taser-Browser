//! Downloads through WebView2's own flyout (see `downloads`).
//!
//! `DownloadStarting` arrives with `Handled` already true; setting it back to
//! false is what lets WebView2 show its download flyout (progress, pause,
//! "open file", "open folder"). SmartScreen and the save check are WebView2's
//! and stay on: nothing here touches `SaveFileSecurityCheckStarting`.

use super::Proxy;
use wry::WebView;

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::app::UserEvent;
    use crate::downloads::Event;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::*;
    use windows::Win32::Foundation::POINT;
    use windows::core::{BOOL, Interface};
    use wry::WebViewExtWindows;

    /// Where the flyout sits in the page area: its top-right corner, a little
    /// in from the edges, under the strip's downloads button.
    const MARGIN: POINT = POINT { x: 12, y: 6 };

    /// Whether a download in `state` has ended: `Some(true)` complete,
    /// `Some(false)` stopped, None still going.
    ///
    /// WebView2 reports a pause as `INTERRUPTED` with the reason
    /// `USER_PAUSED`, and a resume as `IN_PROGRESS` again with no new
    /// `DownloadStarting`; so a paused download is not over, and stays
    /// counted as running. Every other reason ends it as not ok: a failure,
    /// or `USER_CANCELED` (the flyout's cancel), which counted as failed
    /// before this check existed and still does.
    fn finished(state: COREWEBVIEW2_DOWNLOAD_STATE, reason: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON) -> Option<bool> {
        match state {
            COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => Some(true),
            COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED if reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED => {
                None
            }
            COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => Some(false),
            _ => None,
        }
    }

    pub fn attach_downloads(view: &WebView, proxy: &Proxy) -> windows::core::Result<()> {
        let wv4 = view.webview().cast::<ICoreWebView2_4>()?;
        let wv9 = view.webview().cast::<ICoreWebView2_9>()?;
        let mut token = 0i64;
        let p = proxy.clone();
        // SAFETY: UI thread, owned interfaces, out parameters and handlers
        // (module docs); the token of the per-download handler is a local
        // too.
        unsafe {
            wv9.SetDefaultDownloadDialogCornerAlignment(
                COREWEBVIEW2_DEFAULT_DOWNLOAD_DIALOG_CORNER_ALIGNMENT_TOP_RIGHT,
            )?;
            wv9.SetDefaultDownloadDialogMargin(MARGIN)?;
            wv4.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetHandled(false)?;
                    let _ = p.send_event(UserEvent::Download(Event::Started));
                    if let Ok(op) = args.DownloadOperation() {
                        let done = p.clone();
                        let mut t = 0i64;
                        op.add_StateChanged(
                            &StateChangedEventHandler::create(Box::new(move |sender, _| {
                                let Some(op) = sender else { return Ok(()) };
                                let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
                                op.State(&mut state)?;
                                // Only an interrupted download has a reason worth
                                // reading; a failed read counts as "none".
                                let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
                                if state == COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED {
                                    let _ = op.InterruptReason(&mut reason);
                                }
                                let Some(ok) = finished(state, reason) else { return Ok(()) };
                                let mut path = windows::core::PWSTR::null();
                                let file = op
                                    .ResultFilePath(&mut path)
                                    .ok()
                                    .map(|()| std::path::PathBuf::from(take_pwstr(path)));
                                let _ = done.send_event(UserEvent::Download(Event::Finished { ok, file }));
                                Ok(())
                            })),
                            &mut t,
                        )?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        Ok(())
    }

    /// Opens WebView2's download flyout on `view`, or closes it when it is
    /// open. False if it could not be asked.
    pub fn toggle_downloads(view: &WebView) -> bool {
        let Ok(wv9) = view.webview().cast::<ICoreWebView2_9>() else { return false };
        // SAFETY: UI thread, owned interfaces, out parameters (module docs).
        unsafe {
            let mut open = BOOL(0);
            let _ = wv9.IsDefaultDownloadDialogOpen(&mut open);
            if open.as_bool() {
                wv9.CloseDefaultDownloadDialog().is_ok()
            } else {
                wv9.OpenDefaultDownloadDialog().is_ok()
            }
        }
    }

    /// Whether the flyout is open on `view`.
    #[cfg(feature = "selftest")]
    pub fn downloads_open(view: &WebView) -> bool {
        let Ok(wv9) = view.webview().cast::<ICoreWebView2_9>() else { return false };
        let mut open = BOOL(0);
        // SAFETY: UI thread, owned interfaces, out parameters (module docs).
        unsafe {
            let _ = wv9.IsDefaultDownloadDialogOpen(&mut open);
        }
        open.as_bool()
    }

    // The flyout and a real download are the in-app self-test's.
    #[cfg(test)]
    mod tests {
        use super::*;

        const NONE: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE;

        #[test]
        fn completed_is_a_finished_success() {
            assert_eq!(finished(COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED, NONE), Some(true));
        }

        #[test]
        fn a_real_interruption_is_a_finished_failure() {
            for reason in [
                COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED,
                COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NO_SPACE,
                COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_SHUTDOWN,
                NONE,
            ] {
                assert_eq!(finished(COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED, reason), Some(false));
            }
        }

        #[test]
        fn a_user_pause_is_not_finished() {
            let paused = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED;
            assert_eq!(finished(COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED, paused), None);
        }

        #[test]
        fn a_user_cancel_is_a_finished_failure_as_before() {
            let canceled = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED;
            assert_eq!(finished(COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED, canceled), Some(false));
        }

        #[test]
        fn going_and_unknown_states_are_not_finished() {
            assert_eq!(finished(COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS, NONE), None);
            // A resume: running again, whatever reason was read.
            let paused = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED;
            assert_eq!(finished(COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS, paused), None);
            assert_eq!(finished(COREWEBVIEW2_DOWNLOAD_STATE(99), NONE), None, "a state this build does not know");
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn attach_downloads(_: &WebView, _: &Proxy) -> Result<(), ()> {
        Ok(())
    }
    pub fn toggle_downloads(_: &WebView) -> bool {
        false
    }
    #[cfg(feature = "selftest")]
    pub fn downloads_open(_: &WebView) -> bool {
        false
    }
}

pub use imp::*;
