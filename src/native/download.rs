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
    use std::cell::Cell;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::*;
    use windows::Win32::Foundation::POINT;
    use windows::core::{BOOL, Interface};
    use wry::WebViewExtWindows;

    /// Where the flyout sits in the page area: its top-right corner, a little
    /// in from the edges, under the strip's downloads button.
    const MARGIN: POINT = POINT { x: 12, y: 6 };

    /// What a state change of one download means for the counts.
    #[derive(Debug, PartialEq, Eq)]
    enum Step {
        /// Nothing to count.
        Ignore,
        /// The user paused it: no longer running.
        Pause,
        /// The user resumed it: running again.
        Resume,
        /// It ended: completed (`ok`) or stopped.
        Finish { ok: bool },
    }

    /// Reads a state change of a download that `was_paused` (by an earlier
    /// `Step::Pause`) or not.
    ///
    /// WebView2 reports a pause as `INTERRUPTED` with the reason
    /// `USER_PAUSED`, and a resume as `IN_PROGRESS` again with no new
    /// `DownloadStarting`. Every other interruption ends the download as not
    /// ok: a failure, or `USER_CANCELED` (the flyout's cancel), which counted
    /// as failed before pauses were told apart and still does.
    ///
    /// Nothing documents that a cancel of a paused download fires this
    /// handler, so a pause is counted as "not running" at once rather than
    /// "still running until it ends": a lost event can then cost a failed
    /// count, but never leaves the strip showing a download that is gone.
    fn step(
        state: COREWEBVIEW2_DOWNLOAD_STATE,
        reason: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON,
        was_paused: bool,
    ) -> Step {
        match state {
            COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => Step::Finish { ok: true },
            COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED if reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED => {
                if was_paused {
                    Step::Ignore
                } else {
                    Step::Pause
                }
            }
            COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => Step::Finish { ok: false },
            COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS if was_paused => Step::Resume,
            _ => Step::Ignore,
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
                        // Whether a pause was counted for this download (see `step`).
                        let paused = Cell::new(false);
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
                                let ev = match step(state, reason, paused.get()) {
                                    Step::Ignore => return Ok(()),
                                    Step::Pause => {
                                        paused.set(true);
                                        Event::Paused
                                    }
                                    Step::Resume => {
                                        paused.set(false);
                                        Event::Resumed
                                    }
                                    Step::Finish { ok } => {
                                        let mut path = windows::core::PWSTR::null();
                                        let file = op
                                            .ResultFilePath(&mut path)
                                            .ok()
                                            .map(|()| std::path::PathBuf::from(take_pwstr(path)));
                                        Event::Finished { ok, file, was_paused: paused.replace(false) }
                                    }
                                };
                                let _ = done.send_event(UserEvent::Download(ev));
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
        use super::Step::*;
        use super::*;

        const NONE: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE;
        const PAUSED: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED;
        const CANCELED: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED;
        const RUNNING: COREWEBVIEW2_DOWNLOAD_STATE = COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS;
        const STOPPED: COREWEBVIEW2_DOWNLOAD_STATE = COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED;
        const DONE: COREWEBVIEW2_DOWNLOAD_STATE = COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED;

        #[test]
        fn a_pause_counts_once() {
            assert_eq!(step(STOPPED, PAUSED, false), Pause);
            assert_eq!(step(STOPPED, PAUSED, true), Ignore, "the same pause told twice");
        }

        #[test]
        fn a_resume_follows_a_pause_only() {
            assert_eq!(step(RUNNING, NONE, true), Resume);
            assert_eq!(step(RUNNING, NONE, false), Ignore, "progress of a download that never paused");
        }

        #[test]
        fn a_cancel_while_running_fails_the_download() {
            assert_eq!(step(STOPPED, CANCELED, false), Finish { ok: false });
        }

        #[test]
        fn a_cancel_while_paused_fails_the_download() {
            assert_eq!(step(STOPPED, CANCELED, true), Finish { ok: false });
        }

        #[test]
        fn a_real_interruption_fails_the_download_paused_or_not() {
            for reason in [
                COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED,
                COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NO_SPACE,
                COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_SHUTDOWN,
                NONE,
            ] {
                assert_eq!(step(STOPPED, reason, false), Finish { ok: false });
                assert_eq!(step(STOPPED, reason, true), Finish { ok: false });
            }
        }

        #[test]
        fn completing_ends_the_download_also_after_a_resume() {
            assert_eq!(step(DONE, NONE, false), Finish { ok: true });
            // A resume and then the end, as WebView2 sends them in turn.
            assert_eq!(step(RUNNING, NONE, true), Resume);
            assert_eq!(step(DONE, NONE, false), Finish { ok: true });
        }

        #[test]
        fn an_unknown_state_is_ignored() {
            assert_eq!(step(COREWEBVIEW2_DOWNLOAD_STATE(99), NONE, false), Ignore);
            assert_eq!(step(COREWEBVIEW2_DOWNLOAD_STATE(99), NONE, true), Ignore);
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
