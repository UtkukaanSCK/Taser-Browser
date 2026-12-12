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
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};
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
    /// Where one operation stands in what Taser has counted for it.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Phase {
        /// Counted as running.
        Running,
        /// A pause was counted: not running.
        Paused,
        /// An end was counted (completed or stopped): not running, and nothing
        /// more of this operation counts.
        Ended,
    }

    /// What a state change of one download means for the counts.
    #[derive(Debug, PartialEq, Eq)]
    enum Step {
        /// Nothing to count.
        Ignore,
        /// The user paused it: no longer running.
        Pause,
        /// It runs again, after a pause.
        Resume,
        /// It ended: completed (`ok`) or stopped.
        Finish { ok: bool },
    }

    /// Reads a state change of an operation that stands at `prior`.
    ///
    /// WebView2 reports a pause as `INTERRUPTED` with the reason
    /// `USER_PAUSED`, and a resume of a pause as `IN_PROGRESS` again on the
    /// same operation. Every other interruption ends the operation as not
    /// ok: a failure, or `USER_CANCELED` (the flyout's cancel), which counted
    /// as failed before pauses were told apart and still does.
    ///
    /// Nothing documents that a cancel of a paused download fires this
    /// handler, so a pause is counted as "not running" at once rather than
    /// "still running until it ends": a lost event can then cost a failed
    /// count, but never leaves the strip showing a download that is gone.
    ///
    /// An end counts once, and an ended operation never comes back: resuming
    /// a failure starts a new operation with its own `DownloadStarting`
    /// (probed, `docs/v0.5-design.md` "Probe 2"), and the old one only fires
    /// one `IN_PROGRESS`. That one is ignored here; counting it as a resume
    /// would add a second running download for the new operation's start.
    fn step(state: COREWEBVIEW2_DOWNLOAD_STATE, reason: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON, prior: Phase) -> Step {
        match (state, prior) {
            (_, Phase::Ended) => Step::Ignore,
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
            (COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS, Phase::Paused) => Step::Resume,
            _ => Step::Ignore,
        }
    }

    /// Whether a download starts with the mark of an earlier attempt: an
    /// interrupt reason. WebView2's own retries and a resume of a failure
    /// start a new operation that reads `IN_PROGRESS` with the earlier reason
    /// already set (probed); a download the user begins reads `NONE`.
    ///
    /// Bytes received are no mark: a small file reports all its bytes at
    /// `DownloadStarting` (probe 2, run 12), so a second click on the same
    /// link would read as a retry of the first. A retry of a download without
    /// ranges restarts at 0 bytes, and its reason still gives it away.
    fn continues_earlier(reason: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON) -> bool {
        reason != COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE
    }

    /// The address of a download that just started, and whether it carries
    /// the mark of an earlier attempt (see `continues_earlier`). A read that
    /// fails reads as "no mark": the download counts as a new one, as it did
    /// before retries were joined.
    fn describe_start(op: &ICoreWebView2DownloadOperation) -> (String, bool) {
        let mut uri = windows::core::PWSTR::null();
        // SAFETY: UI thread, `op` is a live interface of this handler call and
        // the out parameter is a local; on success `take_pwstr` takes the
        // string WebView2 allocated, once.
        let uri = unsafe {
            match op.Uri(&mut uri) {
                Ok(()) => take_pwstr(uri),
                Err(_) => String::new(),
            }
        };
        let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
        // SAFETY: as above; the out parameter is a local, and a failed read
        // leaves it at "no reason".
        let marked = unsafe {
            let _ = op.InterruptReason(&mut reason);
            continues_earlier(reason)
        };
        (uri, marked)
    }

    /// Numbers the webviews that listen for downloads, and the operations
    /// they see; both are the ids `downloads::Event` carries.
    static NEXT_VIEW: AtomicU64 = AtomicU64::new(1);
    static NEXT_OP: AtomicU64 = AtomicU64::new(1);

    /// The least time between two `Event::Progress` of one operation.
    const PROGRESS_EVERY: Duration = Duration::from_secs(1);

    /// Whether a bytes event at `now` is passed on, given when the last one
    /// was (none yet: the first always is).
    fn progress_due(last_sent: Option<Instant>, now: Instant) -> bool {
        last_sent.is_none_or(|t| now.saturating_duration_since(t) >= PROGRESS_EVERY)
    }

    pub fn attach_downloads(view: &WebView, proxy: &Proxy) -> windows::core::Result<()> {
        let wv4 = view.webview().cast::<ICoreWebView2_4>()?;
        let wv9 = view.webview().cast::<ICoreWebView2_9>()?;
        let mut token = 0i64;
        let p = proxy.clone();
        let view_id = NEXT_VIEW.fetch_add(1, Ordering::Relaxed);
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
                    // Without an operation nothing could tell when it ends, so
                    // it is not counted as running.
                    if let Ok(op) = args.DownloadOperation() {
                        #[cfg(feature = "selftest")]
                        LAST.with(|last| *last.borrow_mut() = Some(op.clone()));
                        let id = NEXT_OP.fetch_add(1, Ordering::Relaxed);
                        let (uri, continues) = describe_start(&op);
                        let _ =
                            p.send_event(UserEvent::Download(Event::Started { op: id, view: view_id, uri, continues }));
                        let done = p.clone();
                        let progress = p.clone();
                        // What was counted for this operation so far (see `step`).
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
                                        Event::Paused { op: id }
                                    }
                                    Step::Resume => {
                                        phase.set(Phase::Running);
                                        Event::Resumed { op: id }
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
                                        phase.set(Phase::Ended);
                                        Event::Finished { op: id, ok, file }
                                    }
                                };
                                let _ = done.send_event(UserEvent::Download(ev));
                                Ok(())
                            })),
                            &mut t,
                        )?;
                        // Bytes arrive about every 500 ms while they flow, and
                        // the stall rule (`downloads::Downloads`) works in 30
                        // s, so at most one in `PROGRESS_EVERY` is passed on:
                        // many downloads would wake the loop for nothing. A
                        // running download that sends none for a while stops
                        // counting as running, so a failed registration costs
                        // a download that shows as not running, and nothing
                        // else.
                        let last_sent = Cell::new(None::<Instant>);
                        let mut bt = 0i64;
                        if let Err(e) = op.add_BytesReceivedChanged(
                            &BytesReceivedChangedEventHandler::create(Box::new(move |_, _| {
                                let now = Instant::now();
                                if progress_due(last_sent.get(), now) {
                                    last_sent.set(Some(now));
                                    let _ = progress.send_event(UserEvent::Download(Event::Progress { op: id }));
                                }
                                Ok(())
                            })),
                            &mut bt,
                        ) {
                            log!("download {id}: no bytes events, it may show as not running: {e}");
                        }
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
        fn an_ended_operation_never_comes_back() {
            // A failure resumed is a new operation; the old one fires one
            // IN_PROGRESS, which must not count as a second running download.
            assert_eq!(step(STOPPED, NETWORK, Running), Finish { ok: false });
            for reason in [NONE, NETWORK] {
                assert_eq!(step(RUNNING, reason, Ended), Ignore);
            }
        }

        #[test]
        fn a_resumed_pause_can_pause_and_end_again() {
            assert_eq!(step(RUNNING, NONE, Paused), Resume);
            assert_eq!(step(STOPPED, PAUSED, Running), Pause);
            assert_eq!(step(STOPPED, CANCELED, Paused), Finish { ok: false });
        }

        #[test]
        fn a_start_with_a_reason_continues_an_earlier_attempt() {
            assert!(!continues_earlier(NONE), "a download the user began");
            assert!(continues_earlier(NETWORK), "a retry");
            assert!(continues_earlier(CANCELED), "any reason is a mark");
        }

        #[test]
        fn bytes_events_are_passed_on_at_most_once_a_second() {
            let t0 = Instant::now();
            let at = |ms| t0 + Duration::from_millis(ms);
            assert!(progress_due(None, at(0)), "the first one");
            assert!(!progress_due(Some(at(0)), at(500)));
            assert!(!progress_due(Some(at(0)), at(999)));
            assert!(progress_due(Some(at(0)), at(1000)));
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
