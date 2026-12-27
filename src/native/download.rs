//! Downloads for the list (see `downloads`).
//!
//! `DownloadStarting` arrives with `Handled` already true, which hides
//! WebView2's own download flyout: Taser's list shows the download. For a
//! program, installer, library or script type `Handled` is set back to false
//! (`downloads::holds_flyout`): SmartScreen holds an unknown or flagged one
//! until the user decides in the flyout, and no API makes that decision. The
//! events arrive either way. SmartScreen and the save check are WebView2's
//! and stay on: nothing here touches `SaveFileSecurityCheckStarting`.
//!
//! Each operation is kept (`OPS`, by the number its events carry) while the
//! list may control it: pause, resume and cancel are `control_operation`.
//! They die with their tab's webview (probed), so `forget_view` lets them go
//! with it.
//!
//! A download that opens in a new tab leaves that tab without a page, and
//! WebView2 asks for it to be closed. wry answers by destroying the webview's
//! host window, and the webview dies with it: the file still arrives, but no
//! event tells of it and the download can no longer be cancelled (probed).
//! `outlive_host` moves the webview to the host's parent first, so the tab
//! can be parked like any closed tab with a download (`downloads`).
//!
//! With "Always ask where to save files" on (`set_ask_download`), a new
//! download is held at its start: the event is deferred (`GetDeferral`), so
//! the handler returns at once and no dialog runs inside it, and the download
//! waits in `HELD` until `answer_save` gives it a path or cancels it. The
//! list hears of it only once it has a path. A retry or a resume of an
//! earlier attempt already has its path and is not asked about again.

use super::Proxy;
use wry::WebView;

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::app::UserEvent;
    use crate::downloads::{Detail, Event, MAX_ASKED, Question, SaveEvent, Why};
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::*;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{GA_PARENT, GetAncestor, WM_DESTROY, WM_NCDESTROY};
    use windows::core::{BOOL, HSTRING, Interface};
    use wry::WebViewExtWindows;

    thread_local! {
        /// The operations the list may still control: number (`Event::op`) to
        /// the tab's number (`Event::Started::view`) and the operation. UI
        /// thread only, like every WebView2 object.
        static OPS: RefCell<HashMap<u64, (u64, ICoreWebView2DownloadOperation)>> = RefCell::new(HashMap::new());
    }

    /// The most operations kept: a few more than the list holds rows.
    const MAX_OPS: usize = 256;

    /// A download held at its start until the user has said where to save it.
    struct Held {
        tab: u64,
        uri: String,
        /// The proposed name's type keeps the flyout shown
        /// (`downloads::holds_flyout`).
        program: bool,
        args: ICoreWebView2DownloadStartingEventArgs,
        deferral: ICoreWebView2Deferral,
        op: ICoreWebView2DownloadOperation,
        proxy: Proxy,
    }

    thread_local! {
        /// The held downloads, by their number (`Event::op`), at most
        /// `MAX_ASKED`. UI thread only, like every WebView2 object.
        static HELD: RefCell<HashMap<u64, Held>> = RefCell::new(HashMap::new());
        /// The setting "Always ask where to save files".
        static ASK: Cell<bool> = const { Cell::new(false) };
    }

    /// Puts the setting to work, for the downloads that start from now on.
    pub fn set_ask_download(on: bool) {
        ASK.set(on);
    }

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

    /// Numbers the operations the webviews see: the id `downloads::Event`
    /// carries. (A webview's number is its tab's.)
    static NEXT_OP: AtomicU64 = AtomicU64::new(1);

    /// The least time between two `Event::Progress` of one operation.
    const PROGRESS_EVERY: Duration = Duration::from_secs(1);

    /// Whether a bytes event at `now` is passed on, given when the last one
    /// was (none yet: the first always is).
    fn progress_due(last_sent: Option<Instant>, now: Instant) -> bool {
        last_sent.is_none_or(|t| now.saturating_duration_since(t) >= PROGRESS_EVERY)
    }

    /// Why a download stopped, in the words the list has.
    fn why(reason: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON) -> Why {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        match reason {
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED => Why::Cancelled,
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_BLOCKED_BY_POLICY
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_MALICIOUS
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_SECURITY_CHECK_FAILED => Why::Blocked,
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_FAILED
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_ACCESS_DENIED
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NO_SPACE
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NAME_TOO_LONG
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TOO_LARGE
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TOO_SHORT
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TRANSIENT_ERROR
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_HASH_MISMATCH => Why::Disk,
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_TIMEOUT
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_DISCONNECTED
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_SERVER_DOWN
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_INVALID_REQUEST => Why::Network,
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FAILED
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_NO_RANGE
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_BAD_CONTENT
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNAUTHORIZED
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CERTIFICATE_PROBLEM
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FORBIDDEN
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNEXPECTED_RESPONSE
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CONTENT_LENGTH_MISMATCH
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CROSS_ORIGIN_REDIRECT => Why::Server,
            _ => Why::Other,
        }
    }

    /// The file name of an operation's path, if it has one.
    fn file_name(path: &std::path::Path) -> Option<String> {
        path.file_name().map(|n| n.to_string_lossy().into_owned())
    }

    /// What the list shows of `op` now: where the file goes, the bytes, and
    /// whether it can be resumed. A part that cannot be read is left out.
    /// `reason`: the interrupt reason, for a download that stopped.
    fn read_detail(
        op: &ICoreWebView2DownloadOperation,
        reason: Option<COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON>,
    ) -> Detail {
        let mut d = Detail::default();
        let mut path = windows::core::PWSTR::null();
        // SAFETY: UI thread, `op` is a live interface; each out parameter is
        // a local of the type the call writes, alive for the call. A path
        // WebView2 allocated is taken once (`take_pwstr`).
        unsafe {
            if op.ResultFilePath(&mut path).is_ok() {
                d.path = Some(std::path::PathBuf::from(take_pwstr(path)));
            }
            let (mut received, mut total) = (0i64, 0i64);
            if op.BytesReceived(&mut received).is_ok() {
                d.received = Some(received);
            }
            if op.TotalBytesToReceive(&mut total).is_ok() {
                d.total = Some(total);
            }
            let mut can = BOOL(0);
            if op.CanResume(&mut can).is_ok() {
                d.can_resume = Some(can.as_bool());
            }
        }
        d.why = reason.map(why);
        d
    }

    /// Keeps `op` for the list to control, within `MAX_OPS` (the lowest
    /// number, the oldest, goes when there are too many).
    fn keep(id: u64, tab: u64, op: ICoreWebView2DownloadOperation) {
        OPS.with_borrow_mut(|ops| {
            ops.insert(id, (tab, op));
            while ops.len() > MAX_OPS {
                let Some(oldest) = ops.keys().min().copied() else { break };
                ops.remove(&oldest);
            }
        });
    }

    /// Lets go of operations nothing follows any more.
    pub fn forget_operations(ids: &[u64]) {
        OPS.with_borrow_mut(|ops| {
            for id in ids {
                ops.remove(id);
            }
        });
    }

    /// Lets go of every operation of tab `tab`: its webview is gone, and they
    /// answer nothing (probed). A download still waiting for its path is
    /// cancelled.
    pub fn forget_tab_downloads(tab: u64) {
        OPS.with_borrow_mut(|ops| ops.retain(|_, (t, _)| *t != tab));
        cancel_held(|h| h.tab == tab);
    }

    /// Lets go of every operation (the program ends): a COM object left in a
    /// thread-local would outlive COM's own shutdown.
    pub fn forget_all_downloads() {
        OPS.with_borrow_mut(HashMap::clear);
        cancel_held(|_| true);
        #[cfg(feature = "selftest")]
        LAST.with(|last| last.borrow_mut().take());
    }

    /// A download of tab `tab` waits for its path: the webview must stay.
    pub fn asks_about(tab: u64) -> bool {
        HELD.with_borrow(|held| held.values().any(|h| h.tab == tab))
    }

    /// Download `id` still waits for its path.
    pub fn is_held(id: u64) -> bool {
        HELD.with_borrow(|held| held.contains_key(&id))
    }

    /// Cancels the held downloads `which` picks.
    fn cancel_held(which: impl Fn(&Held) -> bool) {
        // Taken out first: completing a deferral may bring other WebView2
        // events in on this very stack.
        let gone: Vec<Held> = HELD.with_borrow_mut(|held| {
            let ids: Vec<u64> = held.iter().filter(|(_, h)| which(h)).map(|(id, _)| *id).collect();
            ids.iter().filter_map(|id| held.remove(id)).collect()
        });
        for held in gone {
            refuse(&held.args, &held.deferral);
        }
    }

    /// Ends a deferred start with a cancel: nothing is saved, and no flyout.
    fn refuse(args: &ICoreWebView2DownloadStartingEventArgs, deferral: &ICoreWebView2Deferral) {
        // SAFETY: UI thread (the only one that holds these), owned interfaces,
        // plain values. A failure (the webview may be gone) is only logged.
        unsafe {
            if let Err(e) = args.SetCancel(true).and_then(|()| args.SetHandled(true)) {
                log!("a held download could not be cancelled: {e}");
            }
            if let Err(e) = deferral.Complete() {
                log!("a held download could not be released: {e}");
            }
        }
    }

    /// The answer for held download `id`: save it at `path`, or cancel it
    /// (None). The events that add it to the list, for the caller to apply at
    /// once (the list must know of it before anything else lets its webview
    /// go). None when nothing is saved: cancelled, refused, or not held any
    /// more.
    pub fn answer_save(id: u64, path: Option<PathBuf>) -> Option<[Event; 2]> {
        let held = HELD.with_borrow_mut(|held| held.remove(&id))?;
        let Some(path) = path.filter(|p| p.is_absolute() && p.file_name().is_some()) else {
            refuse(&held.args, &held.deferral);
            return None;
        };
        let target = HSTRING::from(path.as_path());
        // SAFETY: UI thread, an owned interface; `target` is a NUL-terminated
        // HSTRING that outlives the call.
        if let Err(e) = unsafe { held.args.SetResultFilePath(&target) } {
            // Never saved anywhere but where the user said.
            log!("download {id}: the chosen path was refused: {e}");
            refuse(&held.args, &held.deferral);
            return None;
        }
        let flyout = held.program || crate::downloads::holds_flyout(file_name(&path).as_deref());
        keep(id, held.tab, held.op.clone());
        let events = started(&held.op, id, held.tab, held.uri.clone(), false, flyout, Some(path));
        let state = watch(&held.op, id, &held.proxy);
        // SAFETY: UI thread, owned interfaces, plain values.
        unsafe {
            if let Err(e) = held.args.SetHandled(!flyout) {
                log!("download {id}: the flyout could not be set: {e}");
            }
            if let Err(e) = held.deferral.Complete() {
                log!("download {id}: it could not be released: {e}");
            }
        }
        // What happened to it while it was held (the connection may have
        // dropped) brought no event to a handler that was not there yet: the
        // handler reads the state once now.
        let read = state.and_then(|handler| {
            // SAFETY: UI thread; our own handler with the live operation.
            unsafe { handler.Invoke(&held.op, None) }
        });
        if let Err(e) = read {
            log!("download {id}: its state is not followed: {e}");
        }
        Some(events)
    }

    /// What the list asks of a download.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum DownloadAction {
        Pause,
        Resume,
        Cancel,
    }

    /// Pauses, resumes or cancels operation `id` through its
    /// `ICoreWebView2DownloadOperation`. False when it is not kept (it ended
    /// or its tab closed) or WebView2 refused. The state change comes back as
    /// an event, as for the flyout's own buttons.
    pub fn control_operation(id: u64, action: DownloadAction) -> bool {
        // Cloned out: the borrow ends before the call, which may bring a
        // StateChanged (and a `forget`) in on this very stack.
        let Some(op) = OPS.with_borrow(|ops| ops.get(&id).map(|(_, op)| op.clone())) else { return false };
        // SAFETY: UI thread (the registry is only set and read there), an
        // owned interface, no arguments.
        unsafe {
            match action {
                DownloadAction::Pause => op.Pause().is_ok(),
                DownloadAction::Resume => op.Resume().is_ok(),
                DownloadAction::Cancel => op.Cancel().is_ok(),
            }
        }
    }

    /// The events that put a download that begins into the list. `chosen`:
    /// the path the user picked, which the operation may not report yet.
    fn started(
        op: &ICoreWebView2DownloadOperation,
        id: u64,
        tab: u64,
        uri: String,
        continues: bool,
        flyout: bool,
        chosen: Option<PathBuf>,
    ) -> [Event; 2] {
        let mut detail = read_detail(op, None);
        detail.flyout = Some(flyout);
        if chosen.is_some() {
            detail.path = chosen;
        }
        [Event::Started { op: id, view: tab, uri, continues }, Event::Detail { op: id, detail }]
    }

    /// Registers the handlers that follow operation `id`, and hands back the
    /// one for its state (`answer_save` calls it once itself).
    fn watch(
        op: &ICoreWebView2DownloadOperation,
        id: u64,
        p: &Proxy,
    ) -> windows::core::Result<ICoreWebView2StateChangedEventHandler> {
        let done = p.clone();
        let progress = p.clone();
        // What was counted for this operation so far (see `step`).
        let phase = Cell::new(Phase::Running);
        let state = StateChangedEventHandler::create(Box::new(move |sender, _| {
            let Some(op) = sender else { return Ok(()) };
            let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
            let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
            // SAFETY: UI thread, `op` is the live operation this event is
            // about; the out parameters are locals.
            unsafe {
                op.State(&mut state)?;
                // Only an interrupted download has a reason worth
                // reading; a failed read counts as "none".
                if state == COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED {
                    let _ = op.InterruptReason(&mut reason);
                }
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
                    // A completed one is done with; a stopped one
                    // stays, for a resume (`CanResume`).
                    let stopped = (!ok).then_some(reason);
                    let detail = read_detail(&op, stopped);
                    if ok {
                        forget_operations(&[id]);
                    }
                    let file = detail.path.clone();
                    let _ = done.send_event(UserEvent::Download(Event::Detail { op: id, detail }));
                    phase.set(Phase::Ended);
                    Event::Finished { op: id, ok, file }
                }
            };
            let _ = done.send_event(UserEvent::Download(ev));
            Ok(())
        }));
        let mut t = 0i64;
        // SAFETY: UI thread, `op` is a live interface; the handlers are owned
        // by the operation from here, and the tokens are locals (the handlers
        // go with the operation).
        unsafe {
            op.add_StateChanged(&state, &mut t)?;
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
                &BytesReceivedChangedEventHandler::create(Box::new(move |sender, _| {
                    let now = Instant::now();
                    if progress_due(last_sent.get(), now) {
                        last_sent.set(Some(now));
                        let _ = progress.send_event(UserEvent::Download(Event::Progress { op: id }));
                        if let Some(op) = sender {
                            // (Only the bytes: the rest cannot have changed.)
                            let d = read_detail(&op, None);
                            let _ = progress.send_event(UserEvent::Download(Event::Detail {
                                op: id,
                                detail: Detail { received: d.received, total: d.total, ..Detail::default() },
                            }));
                        }
                    }
                    Ok(())
                })),
                &mut bt,
            ) {
                log!("download {id}: no bytes events, it may show as not running: {e}");
            }
        }
        Ok(state)
    }

    const HOST_SUBCLASS_ID: usize = 0x5842_444C; // "XBDL"

    /// What `host_proc` needs to know of the webview in its window.
    struct Hosted {
        tab: u64,
        controller: ICoreWebView2Controller,
    }

    /// Whether tab `tab` has a download that is not complete: running, paused
    /// or waiting for its path, or one that failed (moving the webview for
    /// that does no harm: `close_tab` lets it go).
    fn has_unfinished(tab: u64) -> bool {
        // Cloned first: a call into WebView2 must not find `OPS` borrowed.
        let ops: Vec<_> =
            OPS.with_borrow(|ops| ops.values().filter(|(t, _)| *t == tab).map(|(_, op)| op.clone()).collect());
        asks_about(tab)
            || ops.iter().any(|op| {
                let mut state = COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED;
                // SAFETY: UI thread, owned interface, out parameter (module docs).
                unsafe { op.State(&mut state) }.is_ok() && state != COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED
            })
    }

    /// Moves a webview with an unfinished download out of its host window
    /// when that is destroyed (module docs), hidden, to the window around it.
    ///
    /// # Safety
    ///
    /// Only Windows calls it, as the subclass `outlive_host` installed:
    /// `data` is then the `Hosted` that `Box::into_raw` gave, and the call
    /// comes on the UI thread.
    unsafe extern "system" fn host_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        data: usize,
    ) -> LRESULT {
        match msg {
            WM_DESTROY => {
                // SAFETY: until WM_NCDESTROY, which comes after this returns,
                // `data` is live (the contract above). Nothing of it is held
                // over the calls below, which may send messages.
                let (tab, controller) = unsafe {
                    let hosted = &*(data as *const Hosted);
                    (hosted.tab, hosted.controller.clone())
                };
                if has_unfinished(tab) {
                    // SAFETY: UI thread, owned interface; the parent is
                    // checked by Windows, and by WebView2, which refuses a
                    // window that is none.
                    let moved = unsafe {
                        let around = GetAncestor(hwnd, GA_PARENT);
                        controller.SetIsVisible(false).and_then(|()| controller.SetParentWindow(around))
                    };
                    if let Err(e) = moved {
                        log!("tab {tab}: its download cannot be followed any more: {e}");
                    }
                }
            }
            WM_NCDESTROY => {
                // SAFETY: the window's last message: the subclass comes off
                // first, so no later call sees `data`, then the box is taken
                // back, once.
                unsafe {
                    let _ = RemoveWindowSubclass(hwnd, Some(host_proc), id);
                    drop(Box::from_raw(data as *mut Hosted));
                }
            }
            _ => {}
        }
        // SAFETY: this call's own arguments, passed on to the next
        // procedure in the window's chain.
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    /// Lets the webview of tab `tab` outlive its host window while it has an
    /// unfinished download (`host_proc`). Once per webview. Without it the
    /// downloads work, except one that opens in a new tab.
    fn outlive_host(view: &WebView, tab: u64) {
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
        let controller = view.controller();
        let mut hwnd = HWND::default();
        // SAFETY: UI thread, owned interface, out parameter (module docs);
        // the window is only read. A handle that is no window gives thread
        // 0, never this thread's id.
        let ours = unsafe {
            controller.ParentWindow(&mut hwnd).is_ok() && GetWindowThreadProcessId(hwnd, None) == GetCurrentThreadId()
        };
        if !ours {
            log!("tab {tab}: no host window to watch");
            return;
        }
        let data = Box::into_raw(Box::new(Hosted { tab, controller }));
        // SAFETY: `host_proc`'s contract: `data` is the `Box::into_raw` just
        // above, and `hwnd` is this thread's (checked above).
        let set = unsafe { SetWindowSubclass(hwnd, Some(host_proc), HOST_SUBCLASS_ID, data as usize) };
        if !set.as_bool() {
            log!("tab {tab}: its host window cannot be watched");
            // SAFETY: not installed, so the box is still ours, taken back
            // once.
            drop(unsafe { Box::from_raw(data) });
        }
    }

    pub fn attach_downloads(view: &WebView, tab: u64, proxy: &Proxy) -> windows::core::Result<()> {
        outlive_host(view, tab);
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
                    // Without an operation nothing could tell when it ends, so
                    // it is not counted as running (and the flyout stays, the
                    // one place left to see it).
                    let Ok(op) = args.DownloadOperation() else {
                        args.SetHandled(false)?;
                        return Ok(());
                    };
                    let proposed = read_detail(&op, None).path;
                    // Hidden for the types WebView2 does not hold, shown for the
                    // rest (see the module docs); a name that cannot be read
                    // keeps it shown.
                    let program = crate::downloads::holds_flyout(proposed.as_deref().and_then(file_name).as_deref());
                    #[cfg(feature = "selftest")]
                    LAST.with(|last| *last.borrow_mut() = Some(op.clone()));
                    let id = NEXT_OP.fetch_add(1, Ordering::Relaxed);
                    let (uri, continues) = describe_start(&op);
                    // (A retry or a resume already has its path.)
                    if ASK.get() && !continues {
                        if HELD.with_borrow(HashMap::len) >= MAX_ASKED {
                            log!("too many downloads wait for a place to be saved; one is cancelled");
                            args.SetCancel(true)?;
                            args.SetHandled(true)?;
                            return Ok(());
                        }
                        let deferral = match args.GetDeferral() {
                            Ok(deferral) => deferral,
                            Err(e) => {
                                // It cannot wait to be asked about: cancelled,
                                // not saved without the question.
                                log!("a download cannot be held for its question; it is cancelled: {e}");
                                args.SetCancel(true)?;
                                args.SetHandled(true)?;
                                return Ok(());
                            }
                        };
                        let question = Question::new(id, tab, proposed.as_deref());
                        let (args, proxy) = (args.clone(), p.clone());
                        HELD.with_borrow_mut(|held| {
                            held.insert(id, Held { tab, uri, program, args, deferral, op, proxy })
                        });
                        let _ = p.send_event(UserEvent::SaveAs(SaveEvent::Asked(question)));
                        return Ok(());
                    }
                    args.SetHandled(!program)?;
                    keep(id, tab, op.clone());
                    for ev in started(&op, id, tab, uri, continues, program, None) {
                        let _ = p.send_event(UserEvent::Download(ev));
                    }
                    watch(&op, id, &p)?;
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

    /// What the self-test's shell was asked for: the file, and whether to show
    /// it in its folder (else open it). The self-test never starts a program.
    #[cfg(feature = "selftest")]
    pub static SHELL_LOG: std::sync::Mutex<Vec<(std::path::PathBuf, bool)>> = std::sync::Mutex::new(Vec::new());

    /// Opens `path` as a double click does, or shows it selected in its
    /// folder (`folder`), on a thread of its own: Windows asks first about a
    /// downloaded program or script (a `.bat`), and the call waits for the
    /// answer (probed, design note "Probe 2" run 18), which the UI thread
    /// must not. `done` says whether it was asked: false for a path that is
    /// not an absolute path of a file that is there, or a shell that would
    /// not. The thread ends with the call.
    pub fn shell_file(path: std::path::PathBuf, folder: bool, done: impl FnOnce(bool) + Send + 'static) {
        std::thread::spawn(move || {
            let ok = path.is_absolute() && std::fs::metadata(&path).is_ok_and(|m| m.is_file()) && launch(&path, folder);
            done(ok);
        });
    }

    #[cfg(feature = "selftest")]
    fn launch(path: &std::path::Path, folder: bool) -> bool {
        if let Ok(mut log) = SHELL_LOG.lock() {
            log.push((path.to_path_buf(), folder));
        }
        true
    }

    #[cfg(not(feature = "selftest"))]
    fn launch(path: &std::path::Path, folder: bool) -> bool {
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
        };
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use windows::core::{PCWSTR, w};
        if folder {
            // Explorer by its full path, the file selected: the quoting is the
            // one Explorer reads (`/select,"path"`), which `arg` cannot make.
            let root =
                std::env::var_os("SystemRoot").map_or_else(|| std::path::PathBuf::from(r"C:\Windows"), Into::into);
            let quoted = format!("/select,\"{}\"", path.display());
            return std::process::Command::new(root.join("explorer.exe")).raw_arg(quoted).spawn().is_ok();
        }
        // NUL-terminated, and kept in a binding for the whole call.
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // SAFETY: the shell wants COM on the calling thread, and this thread
        // is ours: started and ended here, so the pair balances (a failed
        // start is not ended). The verb is a NUL-terminated literal; `wide`
        // is NUL-terminated and outlives the call; no parameters, folder or
        // window. What it opens is a file a download saved: the shell asks
        // the user first for a program or script, which is Windows' own.
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
            let r =
                ShellExecuteW(None, w!("open"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
            if com {
                CoUninitialize();
            }
            // "If the function succeeds, it returns a value greater than 32."
            r.0 as usize > 32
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

    pub fn attach_downloads(_: &WebView, _: u64, _: &Proxy) -> Result<(), ()> {
        Ok(())
    }
    pub fn toggle_downloads(_: &WebView) -> bool {
        false
    }
    #[cfg(feature = "selftest")]
    pub fn downloads_open(_: &WebView) -> bool {
        false
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum DownloadAction {
        Pause,
        Resume,
        Cancel,
    }
    pub fn control_operation(_: u64, _: DownloadAction) -> bool {
        false
    }
    pub fn forget_operations(_: &[u64]) {}
    pub fn forget_tab_downloads(_: u64) {}
    pub fn forget_all_downloads() {}
    pub fn set_ask_download(_: bool) {}
    pub fn asks_about(_: u64) -> bool {
        false
    }
    pub fn is_held(_: u64) -> bool {
        false
    }
    pub fn answer_save(_: u64, _: Option<std::path::PathBuf>) -> Option<[crate::downloads::Event; 2]> {
        None
    }
    pub fn shell_file(_: std::path::PathBuf, _: bool, done: impl FnOnce(bool) + Send + 'static) {
        done(false);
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
