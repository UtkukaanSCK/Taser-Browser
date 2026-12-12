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

    #[cfg(feature = "selftest")]
    thread_local! {
        /// The last download WebView2 started, for the self-test to pause,
        /// resume and cancel (what the flyout's buttons do). UI thread only,
        /// like every WebView2 object.
        static LAST: std::cell::RefCell<Option<ICoreWebView2DownloadOperation>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Where the flyout sits in the page area: its top-right corner, a little
    /// in from the edges, under the strip's downloads button.
    const MARGIN: POINT = POINT { x: 12, y: 6 };
    /// Where one download stands in what Taser has counted for it.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Phase {
        /// Counted as running.
        Running,
        /// A pause was counted: not running.
        Paused,
        /// An end was counted (completed or stopped): not running.
        Ended,
    }

    /// What a state change of one download means for the counts.
    #[derive(Debug, PartialEq, Eq)]
    enum Step {
        /// Nothing to count.
        Ignore,
        /// The user paused it: no longer running.
        Pause,
        /// It runs again, after a pause or after an end.
        Resume,
        /// It ended: completed (`ok`) or stopped.
        Finish { ok: bool },
    }

    /// Reads a state change of a download that stands at `prior`.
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
    ///
    /// An end counts once: a second one for the same download is ignored. An
    /// interrupted download can run again (WebView2 may resume it itself, or
    /// the user presses Resume), and `IN_PROGRESS` after an end counts it as
    /// running again; the failure already counted stays.
    fn step(state: COREWEBVIEW2_DOWNLOAD_STATE, reason: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON, prior: Phase) -> Step {
        match (state, prior) {
            (_, Phase::Ended) if state != COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS => Step::Ignore,
            (COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED, _) => Step::Finish { ok: true },
            (COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED, Phase::Running)
                if reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED =>
            {
                Step::Pause
            }
            (COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED, Phase::Paused)
                if reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED =>
            {
                Step::Ignore
            }
            (COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED, _) => Step::Finish { ok: false },
            (COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS, Phase::Paused | Phase::Ended) => Step::Resume,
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
                        #[cfg(feature = "selftest")]
                        LAST.with(|last| *last.borrow_mut() = Some(op.clone()));
                        let done = p.clone();
                        // What was counted for this download so far (see `step`).
                        let phase = Cell::new(Phase::Running);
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
                                let ev = match step(state, reason, phase.get()) {
                                    Step::Ignore => return Ok(()),
                                    Step::Pause => {
                                        phase.set(Phase::Paused);
                                        Event::Paused
                                    }
                                    Step::Resume => {
                                        phase.set(Phase::Running);
                                        Event::Resumed
                                    }
                                    Step::Finish { ok } => {
                                        // Not kept past its end: a COM object left in a
                                        // thread-local would outlive COM's own shutdown.
                                        #[cfg(feature = "selftest")]
                                        LAST.with(|last| last.borrow_mut().take());
                                        let mut path = windows::core::PWSTR::null();
                                        let file = op
                                            .ResultFilePath(&mut path)
                                            .ok()
                                            .map(|()| std::path::PathBuf::from(take_pwstr(path)));
                                        Event::Finished {
                                            ok,
                                            file,
                                            was_paused: phase.replace(Phase::Ended) == Phase::Paused,
                                        }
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

    /// What the self-test asks of the download in flight, as the flyout's
    /// buttons do.
    #[cfg(feature = "selftest")]
    #[derive(Clone, Copy, Debug)]
    pub enum DownloadAction {
        Pause,
        Resume,
        Cancel,
    }

    /// Pauses, resumes or cancels the last download through its
    /// `ICoreWebView2DownloadOperation`. False when none is in flight or
    /// WebView2 refused.
    #[cfg(feature = "selftest")]
    pub fn control_download(action: DownloadAction) -> bool {
        LAST.with(|last| {
            // Cloned out: the borrow ends before the call, which may bring a
            // StateChanged (and its `take`) in on this very stack.
            let Some(op) = last.borrow().clone() else { return false };
            // SAFETY: UI thread (the thread-local is only set and read there),
            // an owned interface, no arguments.
            unsafe {
                match action {
                    DownloadAction::Pause => op.Pause().is_ok(),
                    DownloadAction::Resume => op.Resume().is_ok(),
                    DownloadAction::Cancel => op.Cancel().is_ok(),
                }
            }
        })
    }

    /// Bytes received and bytes to receive of the last download, while it is
    /// in flight.
    #[cfg(feature = "selftest")]
    pub fn download_progress() -> Option<(i64, i64)> {
        LAST.with(|last| {
            let op = last.borrow().clone()?;
            let (mut received, mut total) = (0i64, 0i64);
            // SAFETY: UI thread, an owned interface, out parameters that
            // live to the end of the calls.
            unsafe {
                op.BytesReceived(&mut received).ok()?;
                op.TotalBytesToReceive(&mut total).ok()?;
            }
            Some((received, total))
        })
    }

    // The flyout and a real download are the in-app self-test's.
    #[cfg(test)]
    mod tests {
        use super::Phase::*;
        use super::Step::*;
        use super::*;

        const NONE: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE;
        const PAUSED: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED;
        const CANCELED: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED;
        const NETWORK: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED;
        const RUNNING: COREWEBVIEW2_DOWNLOAD_STATE = COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS;
        const STOPPED: COREWEBVIEW2_DOWNLOAD_STATE = COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED;
        const DONE: COREWEBVIEW2_DOWNLOAD_STATE = COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED;

        #[test]
        fn a_pause_counts_once() {
            assert_eq!(step(STOPPED, PAUSED, Running), Pause);
            assert_eq!(step(STOPPED, PAUSED, Paused), Ignore, "the same pause told twice");
        }

        #[test]
        fn a_resume_follows_a_pause_only() {
            assert_eq!(step(RUNNING, NONE, Paused), Resume);
            assert_eq!(step(RUNNING, NONE, Running), Ignore, "progress of a download that never paused");
        }

        #[test]
        fn a_cancel_while_running_fails_the_download() {
            assert_eq!(step(STOPPED, CANCELED, Running), Finish { ok: false });
        }

        #[test]
        fn a_cancel_while_paused_fails_the_download() {
            assert_eq!(step(STOPPED, CANCELED, Paused), Finish { ok: false });
        }

        #[test]
        fn a_real_interruption_fails_the_download_running_or_paused() {
            for reason in [
                NETWORK,
                COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NO_SPACE,
                COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_SHUTDOWN,
                NONE,
            ] {
                assert_eq!(step(STOPPED, reason, Running), Finish { ok: false });
                assert_eq!(step(STOPPED, reason, Paused), Finish { ok: false });
            }
        }

        #[test]
        fn completing_ends_the_download_running_or_paused() {
            assert_eq!(step(DONE, NONE, Running), Finish { ok: true });
            assert_eq!(step(DONE, NONE, Paused), Finish { ok: true });
        }

        #[test]
        fn an_end_counts_once() {
            for reason in [NETWORK, CANCELED, PAUSED, NONE] {
                assert_eq!(step(STOPPED, reason, Ended), Ignore, "a second stop");
            }
            assert_eq!(step(DONE, NONE, Ended), Ignore, "a second completion");
        }

        #[test]
        fn an_ended_download_that_runs_again_is_revived() {
            // A network failure, WebView2 or the user resumes it, it completes.
            assert_eq!(step(STOPPED, NETWORK, Running), Finish { ok: false });
            assert_eq!(step(RUNNING, NONE, Ended), Resume);
            assert_eq!(step(DONE, NONE, Running), Finish { ok: true });
        }

        #[test]
        fn a_revived_download_can_pause_and_end_again() {
            assert_eq!(step(RUNNING, NONE, Ended), Resume);
            assert_eq!(step(STOPPED, PAUSED, Running), Pause);
            assert_eq!(step(STOPPED, CANCELED, Paused), Finish { ok: false });
        }

        #[test]
        fn an_unknown_state_is_ignored() {
            for prior in [Running, Paused, Ended] {
                assert_eq!(step(COREWEBVIEW2_DOWNLOAD_STATE(99), NONE, prior), Ignore);
            }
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
    #[cfg(feature = "selftest")]
    #[derive(Clone, Copy, Debug)]
    pub enum DownloadAction {
        Pause,
        Resume,
        Cancel,
    }
    #[cfg(feature = "selftest")]
    pub fn control_download(_: DownloadAction) -> bool {
        false
    }
    #[cfg(feature = "selftest")]
    pub fn download_progress() -> Option<(i64, i64)> {
        None
    }
}

pub use imp::*;
