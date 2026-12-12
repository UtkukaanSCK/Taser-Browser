//! Downloads (design doc, "Not verified": probed). WebView2 saves the file and
//! shows its own flyout: progress, pause/cancel and, once done, "open file"
//! and "open folder" (`native::download`). SmartScreen stays on. This module
//! only counts what happened, so the strip's downloads button appears once
//! the session has had a download, and opens or closes the flyout (Ctrl+J,
//! the button, the menu).
//!
//! The flyout is the page area's (its top-right corner), so it opens on the
//! active tab's webview.

use crate::app::App;
use crate::native;
use std::path::PathBuf;

/// How many downloads are followed at once. A page can start downloads as it
/// likes, so what is kept per download is bounded.
const MAX_SLOTS: usize = 64;
/// The longest address kept to tell downloads apart (bytes). A longer one is
/// cut, so two addresses that agree up to here count as the same.
const MAX_URI: usize = 2048;

/// What WebView2 told about one download operation. One user download can be
/// several operations (see `Downloads`), so every event names its operation
/// (`op`, unique for the session); `view` names the webview it came from.
#[derive(Debug)]
pub enum Event {
    /// An operation began (WebView2 shows its flyout by itself). `continues`:
    /// its start already carries an interrupt reason or received bytes, so it
    /// is WebView2's retry, or a resume of a failure, of an earlier
    /// operation, not a new download.
    Started { op: u64, view: u64, uri: String, continues: bool },
    /// The user paused it: it no longer counts as running. Not an end, so
    /// not a failure.
    Paused { op: u64 },
    /// A paused operation runs again (the user resumed it): the same
    /// operation, with no new start.
    Resumed { op: u64 },
    /// It ended: completed (`ok`) or stopped (interrupted, or cancelled).
    /// `file` is where it was saved.
    Finished { op: u64, ok: bool, file: Option<PathBuf> },
}

/// Where one download stands in the counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    /// Counted as running.
    Running,
    /// A pause was counted: not running.
    Paused,
    /// A stop was counted (failed or cancelled): not running. A resume can
    /// still bring it back, as a new operation.
    Stopped,
}

/// One user download that has not completed. Its `op` is the operation that
/// stands for it now; the events of any earlier one are ignored.
#[derive(Debug)]
struct Slot {
    op: u64,
    view: u64,
    uri: String,
    standing: Standing,
}

/// The counts, from the operations WebView2 reports.
///
/// A download is not one operation (probed, `docs/v0.5-design.md` "Probe 2").
/// After a dropped connection WebView2 retries up to 5 times by itself, and
/// resuming a failed download starts one more: each is a new operation with
/// its own start, which already carries the interrupt reason and the bytes
/// of the one before. The earlier operation stays "in progress" for good and
/// never ends, except for one lone "in progress" when a failure is resumed.
/// So a start with an earlier attempt's marks (`Event::Started::continues`)
/// takes over the slot of the download for the same webview and address,
/// instead of adding one, and the operation it replaces can no longer count
/// anything. Only a pause is resumed on the same operation.
#[derive(Debug, Default)]
pub struct Downloads {
    /// Downloads begun this session. A retry or a resume is not a new one.
    pub started: u32,
    /// Running right now: not done, not paused.
    pub active: u32,
    pub completed: u32,
    /// Stopped and not running again. A failure that is resumed is not
    /// counted here while it runs, nor after it completes.
    pub failed: u32,
    /// The file of the last completed one.
    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    pub last_file: Option<PathBuf>,
    /// The downloads that have not completed, oldest first (at most
    /// `MAX_SLOTS`).
    slots: Vec<Slot>,
}

impl Downloads {
    fn apply(&mut self, ev: Event) {
        match ev {
            Event::Started { op, view, uri, continues } => self.start(op, view, cut(uri), continues),
            Event::Paused { op } => {
                if let Some(slot) = self.slots.iter_mut().find(|s| s.op == op)
                    && slot.standing == Standing::Running
                {
                    slot.standing = Standing::Paused;
                    self.active = self.active.saturating_sub(1);
                }
            }
            Event::Resumed { op } => {
                if let Some(slot) = self.slots.iter_mut().find(|s| s.op == op)
                    && slot.standing == Standing::Paused
                {
                    slot.standing = Standing::Running;
                    self.active += 1;
                }
            }
            Event::Finished { op, ok, file } => self.finish(op, ok, file),
        }
    }

    fn start(&mut self, op: u64, view: u64, uri: String, continues: bool) {
        let joined = if continues { self.joined(view, &uri) } else { None };
        let Some(i) = joined else {
            self.started += 1;
            self.active += 1;
            self.slots.push(Slot { op, view, uri, standing: Standing::Running });
            self.trim();
            return;
        };
        let slot = &mut self.slots[i];
        match slot.standing {
            Standing::Running => {}
            Standing::Paused => self.active += 1,
            // It was counted as failed; it runs, so it is no failure now.
            Standing::Stopped => {
                self.active += 1;
                self.failed = self.failed.saturating_sub(1);
            }
        }
        slot.op = op;
        slot.standing = Standing::Running;
    }

    /// The download a continuing start belongs to: the latest one for that
    /// webview and address that has not stopped (a retry), else the latest
    /// that stopped (a resume of a failure).
    ///
    /// A start can carry a reason without being a retry: a link that answers
    /// 404 or 500 starts with one and ends at once. If the same address is
    /// running in that webview at the time, the two count as one; rare, and
    /// the cost is a count, not a stuck strip.
    fn joined(&self, view: u64, uri: &str) -> Option<usize> {
        let same = |s: &Slot| s.view == view && s.uri == uri;
        self.slots
            .iter()
            .rposition(|s| same(s) && s.standing != Standing::Stopped)
            .or_else(|| self.slots.iter().rposition(|s| same(s) && s.standing == Standing::Stopped))
    }

    fn finish(&mut self, op: u64, ok: bool, file: Option<PathBuf>) {
        // An operation that was taken over, or is not followed, counts
        // nothing.
        let Some(i) = self.slots.iter().position(|s| s.op == op) else { return };
        match self.slots[i].standing {
            Standing::Running => self.active = self.active.saturating_sub(1),
            // A pause was counted as "not running" already.
            Standing::Paused => {}
            // An end counts once.
            Standing::Stopped => return,
        }
        if ok {
            self.completed += 1;
            self.last_file = file;
            // A completed download is not resumed.
            self.slots.remove(i);
        } else {
            self.failed += 1;
            self.slots[i].standing = Standing::Stopped;
        }
    }

    /// Keeps the slots within `MAX_SLOTS`: the oldest stopped one goes
    /// first, else the oldest. A running one that goes stops counting as
    /// running, as nothing is followed for it any more.
    fn trim(&mut self) {
        while self.slots.len() > MAX_SLOTS {
            let i = self.slots.iter().position(|s| s.standing == Standing::Stopped).unwrap_or(0);
            if self.slots.remove(i).standing == Standing::Running {
                self.active = self.active.saturating_sub(1);
            }
        }
    }
}

/// `uri`, cut to `MAX_URI` bytes at a character boundary.
fn cut(mut uri: String) -> String {
    if uri.len() > MAX_URI {
        let mut end = MAX_URI;
        while !uri.is_char_boundary(end) {
            end -= 1;
        }
        uri.truncate(end);
    }
    uri
}

pub fn on_event(app: &mut App, ev: Event) {
    app.downloads.apply(ev);
    sync_ui(app);
}

/// Tells the strip whether to show its downloads button, and whether a
/// download is running.
pub fn sync_ui(app: &App) {
    let d = &app.downloads;
    if d.started > 0 {
        let _ = app.ui.evaluate_script(&format!("xb.downloads(true,{})", d.active > 0));
    }
}

/// Ctrl+J, the strip button, the menu: opens WebView2's download flyout, or
/// closes it when it is open. False when there is no page to hang it on.
pub fn toggle(app: &mut App) -> bool {
    crate::overlay::close(app);
    // The flyout hangs under the strip's corner, so fullscreen gives way (as
    // for the address bar and the history list).
    if app.fullscreen.on() {
        crate::page_tools::leave_fullscreen(app);
    }
    let Some(view) = app.active_view() else { return false };
    native::toggle_downloads(view)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: u64 = 1;
    const URI: &str = "http://127.0.0.1/a.bin";
    const OTHER: &str = "http://127.0.0.1/b.bin";

    fn counts(d: &Downloads) -> (u32, u32, u32, u32) {
        (d.started, d.active, d.completed, d.failed)
    }

    fn start_on(op: u64, view: u64, uri: &str, continues: bool) -> Event {
        Event::Started { op, view, uri: uri.to_string(), continues }
    }

    /// A download the user began.
    fn start(op: u64) -> Event {
        start_on(op, VIEW, URI, false)
    }

    /// A retry, or a resume of a failure, of the same download.
    fn again(op: u64) -> Event {
        start_on(op, VIEW, URI, true)
    }

    fn finished(op: u64, ok: bool) -> Event {
        Event::Finished { op, ok, file: None }
    }

    #[test]
    fn a_pause_stops_counting_it_as_running_and_is_no_failure() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(Event::Paused { op: 1 });
        assert_eq!(counts(&d), (1, 0, 0, 0));
    }

    #[test]
    fn a_resume_counts_it_as_running_again() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(Event::Paused { op: 1 });
        d.apply(Event::Resumed { op: 1 });
        assert_eq!(counts(&d), (1, 1, 0, 0));
        d.apply(finished(1, true));
        assert_eq!(counts(&d), (1, 0, 1, 0));
    }

    #[test]
    fn a_pause_told_twice_or_a_resume_without_a_pause_changes_nothing() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(Event::Resumed { op: 1 });
        assert_eq!(counts(&d), (1, 1, 0, 0));
        d.apply(Event::Paused { op: 1 });
        d.apply(Event::Paused { op: 1 });
        assert_eq!(counts(&d), (1, 0, 0, 0));
    }

    #[test]
    fn a_cancel_while_paused_is_failed_without_a_second_decrement() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(start_on(2, VIEW, OTHER, false));
        d.apply(Event::Paused { op: 1 });
        d.apply(finished(1, false));
        assert_eq!(counts(&d), (2, 1, 0, 1), "the other download still runs");
    }

    #[test]
    fn a_completion_while_paused_counts_as_completed_without_a_second_decrement() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(start_on(2, VIEW, OTHER, false));
        d.apply(Event::Paused { op: 1 });
        d.apply(finished(1, true));
        assert_eq!(counts(&d), (2, 1, 1, 0), "the other download still runs");
    }

    #[test]
    fn a_cancel_while_running_is_failed_and_no_longer_running() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(finished(1, false));
        assert_eq!(counts(&d), (1, 0, 0, 1));
    }

    #[test]
    fn an_end_counts_once() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(finished(1, false));
        d.apply(finished(1, false));
        d.apply(finished(1, true));
        assert_eq!(counts(&d), (1, 0, 0, 1));
        d.apply(start_on(2, VIEW, OTHER, false));
        d.apply(finished(2, true));
        d.apply(finished(2, true));
        assert_eq!(counts(&d), (2, 0, 1, 1));
    }

    #[test]
    fn six_operations_of_one_download_count_once_and_it_ends_idle() {
        let mut d = Downloads::default();
        d.apply(start(1));
        for op in 2..=6 {
            d.apply(again(op));
            assert_eq!(counts(&d), (1, 1, 0, 0), "after the start of operation {op}");
        }
        d.apply(finished(6, true));
        assert_eq!(counts(&d), (1, 0, 1, 0));
    }

    #[test]
    fn six_operations_that_end_in_a_failure_count_one_failure() {
        let mut d = Downloads::default();
        d.apply(start(1));
        for op in 2..=6 {
            d.apply(again(op));
        }
        d.apply(finished(6, false));
        assert_eq!(counts(&d), (1, 0, 0, 1));
    }

    #[test]
    fn an_operation_that_was_taken_over_cannot_count_again() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(again(2));
        d.apply(Event::Paused { op: 1 });
        d.apply(Event::Resumed { op: 1 });
        d.apply(finished(1, false));
        d.apply(finished(1, true));
        assert_eq!(counts(&d), (1, 1, 0, 0), "operation 2 runs on");
        d.apply(finished(2, true));
        assert_eq!(counts(&d), (1, 0, 1, 0));
    }

    #[test]
    fn a_failed_download_that_is_resumed_runs_once_and_completes() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(finished(1, false));
        assert_eq!(counts(&d), (1, 0, 0, 1));
        d.apply(again(2));
        assert_eq!(counts(&d), (1, 1, 0, 0), "running, and no longer a failure");
        // The old operation's lone "in progress" (`native::download` does not
        // pass it on) would change nothing.
        d.apply(Event::Resumed { op: 1 });
        assert_eq!(counts(&d), (1, 1, 0, 0));
        d.apply(finished(2, true));
        assert_eq!(counts(&d), (1, 0, 1, 0));
    }

    #[test]
    fn a_resumed_failure_that_fails_again_is_one_failure() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(finished(1, false));
        d.apply(again(2));
        d.apply(finished(2, false));
        assert_eq!(counts(&d), (1, 0, 0, 1));
    }

    #[test]
    fn a_resumed_failure_can_pause_and_resume() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(finished(1, false));
        d.apply(again(2));
        d.apply(Event::Paused { op: 2 });
        assert_eq!(counts(&d), (1, 0, 0, 0));
        d.apply(Event::Resumed { op: 2 });
        assert_eq!(counts(&d), (1, 1, 0, 0));
        d.apply(finished(2, true));
        assert_eq!(counts(&d), (1, 0, 1, 0));
    }

    #[test]
    fn a_start_with_nothing_to_continue_counts_as_a_new_download() {
        let mut d = Downloads::default();
        d.apply(again(1));
        assert_eq!(counts(&d), (1, 1, 0, 0));
        d.apply(finished(1, true));
        // A completed download is not resumed, so what follows is a download
        // of its own.
        d.apply(again(2));
        assert_eq!(counts(&d), (2, 1, 1, 0));
        d.apply(finished(2, true));
        assert_eq!(counts(&d), (2, 0, 2, 0));
    }

    #[test]
    fn a_new_download_of_an_address_is_not_joined_to_the_running_one() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(start(2));
        assert_eq!(counts(&d), (2, 2, 0, 0));
        d.apply(finished(1, true));
        d.apply(finished(2, true));
        assert_eq!(counts(&d), (2, 0, 2, 0));
    }

    #[test]
    fn only_the_same_webview_and_address_are_joined() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(start_on(2, 2, URI, true));
        d.apply(start_on(3, VIEW, OTHER, true));
        assert_eq!(counts(&d), (3, 3, 0, 0));
    }

    #[test]
    fn a_retry_joins_the_running_download_before_a_stopped_one() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(finished(1, false));
        d.apply(start(2));
        d.apply(again(3));
        assert_eq!(counts(&d), (2, 1, 0, 1), "operation 3 took over 2, and 1 stays failed");
        d.apply(finished(3, true));
        assert_eq!(counts(&d), (2, 0, 1, 1));
    }

    #[test]
    fn a_paused_download_that_is_retried_runs_once() {
        let mut d = Downloads::default();
        d.apply(start(1));
        d.apply(Event::Paused { op: 1 });
        d.apply(again(2));
        assert_eq!(counts(&d), (1, 1, 0, 0));
        d.apply(finished(2, true));
        assert_eq!(counts(&d), (1, 0, 1, 0));
    }

    #[test]
    fn events_of_an_operation_nobody_started_change_nothing() {
        let mut d = Downloads::default();
        d.apply(Event::Paused { op: 9 });
        d.apply(Event::Resumed { op: 9 });
        d.apply(finished(9, false));
        assert_eq!(counts(&d), (0, 0, 0, 0));
    }

    #[test]
    fn what_is_followed_is_bounded() {
        let mut d = Downloads::default();
        for op in 0..(MAX_SLOTS as u64 + 10) {
            d.apply(start_on(op, VIEW, &format!("http://127.0.0.1/{op}"), false));
        }
        assert_eq!(d.slots.len(), MAX_SLOTS);
        assert_eq!(d.active, MAX_SLOTS as u32, "a download that is not followed any more stops counting");
        let long = "x".repeat(MAX_URI * 2);
        d.apply(start_on(1000, VIEW, &long, false));
        assert!(d.slots.iter().all(|s| s.uri.len() <= MAX_URI));
    }

    #[test]
    fn a_cut_address_stays_valid_text() {
        let uri = format!("{}é", "x".repeat(MAX_URI - 1));
        assert_eq!(cut(uri).len(), MAX_URI - 1);
    }
}
