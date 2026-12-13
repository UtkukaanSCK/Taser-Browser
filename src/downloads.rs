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
use std::time::{Duration, Instant};

/// How many downloads are followed at once. A page can start downloads as it
/// likes, so what is kept per download is bounded.
const MAX_SLOTS: usize = 64;
/// The longest address kept to tell downloads apart (bytes). A longer one is
/// cut, so two addresses that agree up to here count as the same.
const MAX_URI: usize = 2048;
/// How long a running download may report nothing before it stops counting as
/// running. WebView2 reports bytes about every 500 ms while they flow.
const STALL: Duration = Duration::from_secs(30);
/// How long a running download must have been quiet for a new start with an
/// earlier attempt's mark to be taken for its retry. A live one reports about
/// every 500 ms, so a start while it is still talking is not its retry.
const QUIET: Duration = Duration::from_secs(3);

/// What WebView2 told about one download operation. One user download can be
/// several operations (see `Downloads`), so every event names its operation
/// (`op`, unique for the session); `view` names the webview it came from.
#[derive(Debug)]
pub enum Event {
    /// An operation began (WebView2 shows its flyout by itself). `continues`:
    /// its start already carries an interrupt reason, so it is WebView2's
    /// retry, or a resume of a failure, of an earlier operation, not a new
    /// download.
    Started { op: u64, view: u64, uri: String, continues: bool },
    /// Bytes arrived (about every 500 ms while they flow).
    Progress { op: u64 },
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
    /// Running, unless it has stalled (see `Slot::stalled`).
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
    /// When the operation last reported anything (a start, bytes, a pause, a
    /// resume).
    last: Instant,
}

impl Slot {
    /// A running download that has reported nothing for `STALL`. It does not
    /// count as running, and it counts again as soon as it reports. It stays
    /// in the slots (and can be a retry's candidate) until a later operation
    /// of its webview and address ends (`Downloads::finish`): it may be a live
    /// download with a silent server, or the dead operation of a retry that
    /// could not be told from another.
    fn stalled(&self, now: Instant) -> bool {
        self.standing == Standing::Running && now.saturating_duration_since(self.last) >= STALL
    }

    /// How long it has reported nothing.
    fn silent_for(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.last)
    }

    fn counts_as_running(&self, now: Instant) -> bool {
        self.standing == Standing::Running && !self.stalled(now)
    }
}

/// The counts, from the operations WebView2 reports.
///
/// A download is not one operation (probed, `docs/v0.5-design.md` "Probe 2").
/// After a dropped connection WebView2 retries up to 5 times by itself, and
/// resuming a failed download starts one more: each is a new operation with
/// its own start, which already carries the interrupt reason of the one
/// before. The earlier operation stays "in progress" for good and never
/// ends, except for one lone "in progress" when a failure is resumed. So a
/// start with that mark (`Event::Started::continues`) takes over the slot of
/// the download it continues, instead of adding one, and the operation it
/// replaces can no longer count anything. Only a pause is resumed on the
/// same operation.
///
/// Which download a start continues is a guess from the webview and the
/// address, and it is only made when it is the one candidate, and that one is
/// running and has gone quiet (`join`). Otherwise the start gets a slot of its
/// own, and the dead operation among the others is found by the stall rule: a
/// running download that has reported nothing for `STALL` does not count as
/// running (`Slot::stalled`), until it reports again. So no ghost keeps the
/// strip "running". The costs: a live download whose server sends nothing
/// for 30 s shows as not running until bytes arrive again; and a stalled
/// slot is dropped when a later operation of the same webview and address
/// ends (`finish`), so a live download that was silent for 30 s loses its
/// end (and its count) if another one of that address ends first. A guess
/// that takes over a live slot loses that one's end the same way.
///
/// Every method takes `now` (the clock is the caller's), so this is pure.
#[derive(Debug, Default)]
pub struct Downloads {
    /// Downloads begun this session. A retry or a resume is not a new one.
    pub started: u32,
    /// Running right now: not done, not paused, not stalled. Kept up to date
    /// by `apply` and `refresh`, and derived from the slots each time.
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

/// What a start belongs to.
#[derive(Debug, PartialEq, Eq)]
enum Join {
    /// A download of its own.
    New,
    /// The one slot it continues (by index).
    Slot(usize),
    /// Several downloads of the same webview and address could be the one
    /// that was retried, and nothing in the start tells which (no byte count
    /// is followed, and a retry of a download without ranges restarts at 0).
    /// It gets a slot of its own, and is not a new download for `started`.
    Apart,
}

impl Downloads {
    pub fn apply(&mut self, ev: Event, now: Instant) {
        match ev {
            Event::Started { op, view, uri, continues } => self.start(op, view, cut(uri), continues, now),
            Event::Progress { op } => {
                // Bytes say something only of a running download: a paused or
                // stopped one stays so (a stopped one's `last` is when it
                // stopped).
                if let Some(slot) = self.slot_mut(op)
                    && slot.standing == Standing::Running
                {
                    slot.last = now;
                }
            }
            Event::Paused { op } => {
                // A stopped one stays as it is, `last` included (the time it
                // stopped).
                if let Some(slot) = self.slot_mut(op)
                    && slot.standing != Standing::Stopped
                {
                    slot.last = now;
                    slot.standing = Standing::Paused;
                }
            }
            Event::Resumed { op } => {
                if let Some(slot) = self.slot_mut(op)
                    && slot.standing != Standing::Stopped
                {
                    slot.last = now;
                    slot.standing = Standing::Running;
                }
            }
            Event::Finished { op, ok, file } => self.finish(op, ok, file, now),
        }
        self.refresh(now);
    }

    /// Brings `active` up to date at `now`: downloads stall as time passes.
    pub fn refresh(&mut self, now: Instant) {
        self.active = self.slots.iter().filter(|s| s.counts_as_running(now)).count() as u32;
    }

    /// When the next running download would stall, if none has yet: the time
    /// to wake up and `refresh`. None when nothing runs, so an idle Taser
    /// sleeps.
    pub fn due(&self, now: Instant) -> Option<Instant> {
        self.slots.iter().filter(|s| s.counts_as_running(now)).map(|s| s.last + STALL).min()
    }

    fn slot_mut(&mut self, op: u64) -> Option<&mut Slot> {
        self.slots.iter_mut().find(|s| s.op == op)
    }

    fn start(&mut self, op: u64, view: u64, uri: String, continues: bool, now: Instant) {
        let slot = Slot { op, view, uri, standing: Standing::Running, last: now };
        match self.join(&slot.uri, slot.view, continues, now) {
            Join::New => {
                self.started += 1;
                self.push(slot, now);
            }
            Join::Apart => self.push(slot, now),
            Join::Slot(i) => {
                let old = &mut self.slots[i];
                // It was counted as failed; it runs, so it is no failure now.
                if old.standing == Standing::Stopped {
                    self.failed = self.failed.saturating_sub(1);
                }
                *old = slot;
            }
        }
    }

    /// Which download a start continues. Only a start with the mark of an
    /// earlier attempt (`continues`) can continue one.
    ///
    /// The candidates are the downloads of that webview and address that
    /// run or are paused.
    /// - None: a resume of a failure, which takes over the latest stopped
    ///   one (none stopped: it is a new download).
    /// - Two or more: `Join::Apart`; the dead one among them stalls out.
    /// - One, which is a retry of it only if it can be dead: it runs and has
    ///   reported nothing for `QUIET`. A live operation reports about every
    ///   500 ms, so one that did within `QUIET` is not the dead one, and a
    ///   paused one is never retried (nothing runs on it, and the user
    ///   resumes it on the same operation). The start is then a refused
    ///   click on the same link (403, 429, 404 start with a reason too), or
    ///   the resume of a failure while this one runs or is paused: taking it
    ///   over would drop its events for good. With a stopped download around
    ///   it takes that one (a resume); without, it is `Join::Apart`.
    ///
    /// A stalled candidate (30 s without a word) is still a candidate: a
    /// connection that hangs and then drops is the usual retry. But a stalled
    /// one can also be a ghost that an `Apart` left behind, and then a later
    /// resume of an unrelated failure of the same address would take the
    /// ghost's slot and leave the failure counted for good. So a stopped
    /// download that stopped after the stalled one last reported wins, and a
    /// stalled slot is dropped once a later operation of its webview and
    /// address ends (`finish`).
    ///
    /// Unverified: a resume from the flyout may fire `DownloadStarting` on
    /// the active tab's webview, not the one the download began on. Then it
    /// joins nothing: `started` goes up by one, the failure stays counted,
    /// and `active` is still right (the new operation runs, the failed one is
    /// not running).
    fn join(&self, uri: &str, view: u64, continues: bool, now: Instant) -> Join {
        if !continues {
            return Join::New;
        }
        let same = |s: &Slot| s.view == view && s.uri == uri;
        let live: Vec<usize> = (0..self.slots.len())
            .filter(|&i| same(&self.slots[i]) && self.slots[i].standing != Standing::Stopped)
            .collect();
        let stopped = (0..self.slots.len())
            .filter(|&i| same(&self.slots[i]) && self.slots[i].standing == Standing::Stopped)
            .max_by_key(|&i| self.slots[i].last);
        match live.as_slice() {
            [] => stopped.map_or(Join::New, Join::Slot),
            [i] => {
                let s = &self.slots[*i];
                let can_be_dead = s.standing == Standing::Running && s.silent_for(now) >= QUIET;
                if !can_be_dead {
                    return stopped.map_or(Join::Apart, Join::Slot);
                }
                match stopped {
                    Some(j) if s.stalled(now) && self.slots[j].last > s.last => Join::Slot(j),
                    _ => Join::Slot(*i),
                }
            }
            _ => Join::Apart,
        }
    }

    fn finish(&mut self, op: u64, ok: bool, file: Option<PathBuf>, now: Instant) {
        // An operation that was taken over, or is not followed, counts
        // nothing. One that stalled counts its end like any other.
        let Some(i) = self.slots.iter().position(|s| s.op == op) else { return };
        // An end counts once.
        if self.slots[i].standing == Standing::Stopped {
            return;
        }
        let (view, uri) = (self.slots[i].view, self.slots[i].uri.clone());
        if ok {
            self.completed += 1;
            self.last_file = file;
            // A completed download is not resumed.
            self.slots.remove(i);
        } else {
            self.failed += 1;
            self.slots[i].standing = Standing::Stopped;
            // When it stopped: a resume goes to the latest (`join`).
            self.slots[i].last = now;
        }
        // A later operation of the same webview and address has ended, so a
        // stalled earlier one is a ghost: drop it, or a later resume could
        // take its slot (`join`).
        self.slots.retain(|s| !(s.view == view && s.uri == uri && s.op < op && s.stalled(now)));
    }

    /// Adds a slot, keeping the slots within `MAX_SLOTS`. What goes first is
    /// what matters least: a stalled one, then a stopped one, then the
    /// oldest.
    fn push(&mut self, slot: Slot, now: Instant) {
        self.slots.push(slot);
        while self.slots.len() > MAX_SLOTS {
            let i = self
                .slots
                .iter()
                .position(|s| s.stalled(now))
                .or_else(|| self.slots.iter().position(|s| s.standing == Standing::Stopped))
                .unwrap_or(0);
            self.slots.remove(i);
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

/// A download event is the profile's, not a window's: `Event` names its webview
/// (`view`) and operation (`op`), and what it changes is `app.downloads`, which
/// every strip shows. Nothing here reads the current window, so the window an
/// event is handled with (`App::select_for`) does not matter.
pub fn on_event(app: &mut App, ev: Event) {
    let progress = matches!(ev, Event::Progress { .. });
    let was_running = app.downloads.active > 0;
    app.downloads.apply(ev, Instant::now());
    // Bytes come about twice a second per download: the strip hears of them
    // only when they change whether a download runs.
    if !progress || was_running != (app.downloads.active > 0) {
        sync_ui(app);
    }
}

/// Lets downloads that have reported nothing for a while stop counting as
/// running, and tells the strip if that changes it (each pass of the event
/// loop, and its wake-up at `Downloads::due`).
pub fn tick(app: &mut App) {
    let was_running = app.downloads.active > 0;
    app.downloads.refresh(Instant::now());
    if was_running != (app.downloads.active > 0) {
        sync_ui(app);
    }
}

/// Tells every strip whether to show its downloads button, and whether a
/// download is running: the counts are the profile's, not a window's.
pub fn sync_ui(app: &App) {
    let d = &app.downloads;
    if d.started > 0 {
        let js = format!("xb.downloads(true,{})", d.active > 0);
        for (_, w) in app.wins.iter() {
            let _ = w.ui.evaluate_script(&js);
        }
    }
}

/// Ctrl+J, the strip button, the menu: opens WebView2's download flyout, or
/// closes it when it is open. False when there is no page to hang it on.
pub fn toggle(app: &mut App) -> bool {
    crate::overlay::close(app);
    // The flyout hangs under the strip's corner, so fullscreen gives way (as
    // for the address bar and the history list).
    if app.win().fullscreen.on() {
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

    /// The clock the tests run on: a fixed start, and seconds after it.
    fn base() -> Instant {
        static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *BASE.get_or_init(Instant::now)
    }

    /// `ev` at second `s`.
    fn at(d: &mut Downloads, s: u64, ev: Event) {
        d.apply(ev, base() + Duration::from_secs(s));
    }

    /// `ev` at second 0.
    fn ap(d: &mut Downloads, ev: Event) {
        at(d, 0, ev);
    }

    /// What the strip would show at second `s`, with nothing else happening.
    fn running_at(d: &mut Downloads, s: u64) -> u32 {
        d.refresh(base() + Duration::from_secs(s));
        d.active
    }

    #[test]
    fn a_pause_stops_counting_it_as_running_and_is_no_failure() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, Event::Paused { op: 1 });
        assert_eq!(counts(&d), (1, 0, 0, 0));
    }

    #[test]
    fn a_resume_counts_it_as_running_again() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, Event::Paused { op: 1 });
        ap(&mut d, Event::Resumed { op: 1 });
        assert_eq!(counts(&d), (1, 1, 0, 0));
        ap(&mut d, finished(1, true));
        assert_eq!(counts(&d), (1, 0, 1, 0));
    }

    #[test]
    fn a_pause_told_twice_or_a_resume_without_a_pause_changes_nothing() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, Event::Resumed { op: 1 });
        assert_eq!(counts(&d), (1, 1, 0, 0));
        ap(&mut d, Event::Paused { op: 1 });
        ap(&mut d, Event::Paused { op: 1 });
        assert_eq!(counts(&d), (1, 0, 0, 0));
    }

    #[test]
    fn a_cancel_while_paused_is_failed_without_a_second_decrement() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start_on(2, VIEW, OTHER, false));
        ap(&mut d, Event::Paused { op: 1 });
        ap(&mut d, finished(1, false));
        assert_eq!(counts(&d), (2, 1, 0, 1), "the other download still runs");
    }

    #[test]
    fn a_completion_while_paused_counts_as_completed_without_a_second_decrement() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start_on(2, VIEW, OTHER, false));
        ap(&mut d, Event::Paused { op: 1 });
        ap(&mut d, finished(1, true));
        assert_eq!(counts(&d), (2, 1, 1, 0), "the other download still runs");
    }

    #[test]
    fn a_cancel_while_running_is_failed_and_no_longer_running() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, finished(1, false));
        assert_eq!(counts(&d), (1, 0, 0, 1));
    }

    #[test]
    fn an_end_counts_once() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, finished(1, false));
        ap(&mut d, finished(1, false));
        ap(&mut d, finished(1, true));
        assert_eq!(counts(&d), (1, 0, 0, 1));
        ap(&mut d, start_on(2, VIEW, OTHER, false));
        ap(&mut d, finished(2, true));
        ap(&mut d, finished(2, true));
        assert_eq!(counts(&d), (2, 0, 1, 1));
    }

    #[test]
    fn six_operations_of_one_download_count_once_and_it_ends_idle() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        for op in 2..=6 {
            at(&mut d, 4 * (op - 1), again(op));
            assert_eq!(counts(&d), (1, 1, 0, 0), "after the start of operation {op}");
        }
        at(&mut d, 25, finished(6, true));
        assert_eq!(counts(&d), (1, 0, 1, 0));
    }

    #[test]
    fn six_operations_that_end_in_a_failure_count_one_failure() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        for op in 2..=6 {
            at(&mut d, 4 * (op - 1), again(op));
        }
        at(&mut d, 25, finished(6, false));
        assert_eq!(counts(&d), (1, 0, 0, 1));
    }

    #[test]
    fn an_operation_that_was_taken_over_cannot_count_again() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        at(&mut d, 4, again(2));
        ap(&mut d, Event::Paused { op: 1 });
        ap(&mut d, Event::Resumed { op: 1 });
        ap(&mut d, finished(1, false));
        ap(&mut d, finished(1, true));
        assert_eq!(counts(&d), (1, 1, 0, 0), "operation 2 runs on");
        ap(&mut d, finished(2, true));
        assert_eq!(counts(&d), (1, 0, 1, 0));
    }

    #[test]
    fn a_failed_download_that_is_resumed_runs_once_and_completes() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, finished(1, false));
        assert_eq!(counts(&d), (1, 0, 0, 1));
        ap(&mut d, again(2));
        assert_eq!(counts(&d), (1, 1, 0, 0), "running, and no longer a failure");
        // The old operation's lone "in progress" (`native::download` does not
        // pass it on) would change nothing.
        ap(&mut d, Event::Resumed { op: 1 });
        assert_eq!(counts(&d), (1, 1, 0, 0));
        ap(&mut d, finished(2, true));
        assert_eq!(counts(&d), (1, 0, 1, 0));
    }

    #[test]
    fn a_resumed_failure_that_fails_again_is_one_failure() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, finished(1, false));
        ap(&mut d, again(2));
        ap(&mut d, finished(2, false));
        assert_eq!(counts(&d), (1, 0, 0, 1));
    }

    #[test]
    fn a_resumed_failure_can_pause_and_resume() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, finished(1, false));
        ap(&mut d, again(2));
        ap(&mut d, Event::Paused { op: 2 });
        assert_eq!(counts(&d), (1, 0, 0, 0));
        ap(&mut d, Event::Resumed { op: 2 });
        assert_eq!(counts(&d), (1, 1, 0, 0));
        ap(&mut d, finished(2, true));
        assert_eq!(counts(&d), (1, 0, 1, 0));
    }

    #[test]
    fn a_start_with_nothing_to_continue_counts_as_a_new_download() {
        let mut d = Downloads::default();
        ap(&mut d, again(1));
        assert_eq!(counts(&d), (1, 1, 0, 0));
        ap(&mut d, finished(1, true));
        // A completed download is not resumed, so what follows is a download
        // of its own.
        ap(&mut d, again(2));
        assert_eq!(counts(&d), (2, 1, 1, 0));
        ap(&mut d, finished(2, true));
        assert_eq!(counts(&d), (2, 0, 2, 0));
    }

    #[test]
    fn a_new_download_of_an_address_is_not_joined_to_the_running_one() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start(2));
        assert_eq!(counts(&d), (2, 2, 0, 0));
        ap(&mut d, finished(1, true));
        ap(&mut d, finished(2, true));
        assert_eq!(counts(&d), (2, 0, 2, 0));
    }

    #[test]
    fn only_the_same_webview_and_address_are_joined() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start_on(2, 2, URI, true));
        ap(&mut d, start_on(3, VIEW, OTHER, true));
        assert_eq!(counts(&d), (3, 3, 0, 0));
    }

    #[test]
    fn a_retry_joins_the_running_download_before_a_stopped_one() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, finished(1, false));
        ap(&mut d, start(2));
        at(&mut d, 4, again(3));
        assert_eq!(counts(&d), (2, 1, 0, 1), "operation 3 took over 2, and 1 stays failed");
        at(&mut d, 5, finished(3, true));
        assert_eq!(counts(&d), (2, 0, 1, 1));
    }

    #[test]
    fn a_paused_download_is_never_taken_for_the_one_a_start_retries() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, Event::Paused { op: 1 });
        ap(&mut d, again(2));
        assert_eq!(counts(&d), (1, 1, 0, 0));
        ap(&mut d, finished(2, true));
        assert_eq!(counts(&d), (1, 0, 1, 0));
    }

    #[test]
    fn events_of_an_operation_nobody_started_change_nothing() {
        let mut d = Downloads::default();
        ap(&mut d, Event::Paused { op: 9 });
        ap(&mut d, Event::Resumed { op: 9 });
        ap(&mut d, finished(9, false));
        assert_eq!(counts(&d), (0, 0, 0, 0));
    }

    #[test]
    fn what_is_followed_is_bounded() {
        let mut d = Downloads::default();
        for op in 0..(MAX_SLOTS as u64 + 10) {
            ap(&mut d, start_on(op, VIEW, &format!("http://127.0.0.1/{op}"), false));
        }
        assert_eq!(d.slots.len(), MAX_SLOTS);
        assert_eq!(d.active, MAX_SLOTS as u32, "a download that is not followed any more stops counting");
        let long = "x".repeat(MAX_URI * 2);
        ap(&mut d, start_on(1000, VIEW, &long, false));
        assert!(d.slots.iter().all(|s| s.uri.len() <= MAX_URI));
    }

    #[test]
    fn a_cut_address_stays_valid_text() {
        let uri = format!("{}é", "x".repeat(MAX_URI - 1));
        assert_eq!(cut(uri).len(), MAX_URI - 1);
    }

    #[test]
    fn a_retry_chain_after_an_unsure_join_ends_idle_once_the_ghosts_stall() {
        // Two downloads of one address (ops 1 and 2); 1 is retried as 3, and
        // 3 as 4. Nothing says whose retry 3 is, so 3 and 4 get slots of
        // their own; 1 and 3 are dead.
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start(2));
        ap(&mut d, again(3));
        ap(&mut d, again(4));
        assert_eq!(d.started, 2, "a retry is no new download");
        at(&mut d, 1, finished(4, true));
        at(&mut d, 1, finished(2, true));
        assert_eq!((d.completed, d.failed), (2, 0));
        assert_eq!(running_at(&mut d, 1), 2, "the ghosts count until they stall");
        assert_eq!(running_at(&mut d, 31), 0);
    }

    #[test]
    fn a_silent_live_download_stops_counting_and_counts_again_when_it_reports() {
        // A (op 1) and B (op 2) are live, B sends nothing for a while; a start
        // with a reason (a 404 of the same link) is no retry of either.
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start(2));
        at(&mut d, 5, again(3));
        at(&mut d, 5, finished(3, false));
        at(&mut d, 10, Event::Progress { op: 1 });
        at(&mut d, 20, finished(1, true));
        assert_eq!(running_at(&mut d, 25), 1, "B, which was heard of 25 s ago");
        assert_eq!(running_at(&mut d, 31), 0, "B has been silent for 31 s");
        at(&mut d, 40, Event::Progress { op: 2 });
        assert_eq!(running_at(&mut d, 40), 1, "B counts again");
        at(&mut d, 50, finished(2, true));
        assert_eq!(counts(&d), (2, 0, 2, 1));
        assert_eq!(running_at(&mut d, 500), 0);
    }

    #[test]
    fn one_paused_among_two_candidates_leaves_no_ghost() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start(2));
        at(&mut d, 1, Event::Paused { op: 1 });
        at(&mut d, 2, again(3));
        at(&mut d, 3, finished(3, true));
        at(&mut d, 3, finished(2, true));
        assert_eq!(running_at(&mut d, 3), 0, "op 1 is paused, and a pause is not running");
        assert_eq!(running_at(&mut d, 1000), 0);
        at(&mut d, 1000, Event::Resumed { op: 1 });
        assert_eq!(running_at(&mut d, 1000), 1, "it counts when the user resumes it");
        at(&mut d, 1001, finished(1, true));
        assert_eq!(counts(&d), (2, 0, 3, 0));
    }

    #[test]
    fn slots_that_pile_up_are_bounded_and_the_stalled_go_first() {
        let mut d = Downloads::default();
        // Two downloads of one address, then many starts that cannot be told
        // apart from either's retry.
        ap(&mut d, start(0));
        ap(&mut d, start(1));
        for op in 2..(MAX_SLOTS as u64 * 2) {
            ap(&mut d, again(op));
        }
        assert_eq!(d.slots.len(), MAX_SLOTS);
        assert_eq!(running_at(&mut d, 31), 0);
        // A new download after they stalled drops a stalled one, not itself.
        at(&mut d, 31, start_on(1000, VIEW, OTHER, false));
        assert_eq!(d.slots.len(), MAX_SLOTS);
        assert_eq!(running_at(&mut d, 31), 1);
        // And the running ones are not what goes while a stalled one is there.
        for op in 2000..2000 + MAX_SLOTS as u64 {
            at(&mut d, 31, start_on(op, VIEW, &format!("http://127.0.0.1/{op}"), false));
        }
        assert_eq!(d.slots.len(), MAX_SLOTS);
        assert_eq!(running_at(&mut d, 31), MAX_SLOTS as u32);
    }

    #[test]
    fn a_download_that_goes_quiet_for_30_s_stops_counting() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        assert_eq!(running_at(&mut d, 29), 1);
        assert_eq!(running_at(&mut d, 30), 0);
        at(&mut d, 31, Event::Progress { op: 1 });
        assert_eq!(running_at(&mut d, 31), 1);
        // The bytes of a running download keep it counted.
        for s in (40..200).step_by(10) {
            at(&mut d, s, Event::Progress { op: 1 });
            assert_eq!(running_at(&mut d, s + 5), 1);
        }
    }

    #[test]
    fn the_end_of_a_stalled_download_counts() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        at(&mut d, 100, finished(1, true));
        assert_eq!(counts(&d), (1, 0, 1, 0));
        ap(&mut d, start_on(2, VIEW, OTHER, false));
        at(&mut d, 100, finished(2, false));
        assert_eq!(counts(&d), (2, 0, 1, 1));
    }

    #[test]
    fn a_stalled_download_is_the_one_a_retry_continues() {
        // A connection that hangs and then drops: the retry comes after the
        // silence, and still takes over.
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        at(&mut d, 40, again(2));
        assert_eq!(counts(&d), (1, 1, 0, 0));
        assert_eq!(running_at(&mut d, 40), 1);
        at(&mut d, 41, finished(2, true));
        assert_eq!(counts(&d), (1, 0, 1, 0));
    }

    #[test]
    fn a_retry_and_a_resume_of_a_failure_count_at_once_without_a_wait() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        at(&mut d, 4, again(2));
        assert_eq!(running_at(&mut d, 4), 1);
        at(&mut d, 5, finished(2, false));
        assert_eq!(running_at(&mut d, 5), 0);
        at(&mut d, 6, again(3));
        assert_eq!(running_at(&mut d, 6), 1);
        assert_eq!(counts(&d), (1, 1, 0, 0));
    }

    #[test]
    fn nothing_underflows() {
        let mut d = Downloads::default();
        at(&mut d, 5, Event::Progress { op: 1 });
        at(&mut d, 5, Event::Paused { op: 1 });
        at(&mut d, 5, Event::Resumed { op: 1 });
        at(&mut d, 5, finished(1, false));
        assert_eq!(running_at(&mut d, 10_000), 0);
        ap(&mut d, start(2));
        at(&mut d, 1, finished(2, false));
        at(&mut d, 2, again(3));
        at(&mut d, 3, finished(3, false));
        at(&mut d, 4, finished(3, false));
        assert_eq!((d.active, d.failed), (0, 1));
    }

    #[test]
    fn the_wake_up_is_asked_for_only_while_a_download_runs() {
        let mut d = Downloads::default();
        let t = |s| base() + Duration::from_secs(s);
        assert_eq!(d.due(t(0)), None, "nothing runs");
        ap(&mut d, start(1));
        assert_eq!(d.due(t(1)), Some(t(30)));
        at(&mut d, 10, Event::Progress { op: 1 });
        assert_eq!(d.due(t(11)), Some(t(40)));
        at(&mut d, 12, Event::Paused { op: 1 });
        assert_eq!(d.due(t(13)), None, "a pause is not running");
        at(&mut d, 14, Event::Resumed { op: 1 });
        assert_eq!(d.due(t(15)), Some(t(44)));
        assert_eq!(d.due(t(50)), None, "it stalled: nothing to wake up for");
    }

    #[test]
    fn a_refused_start_does_not_take_over_a_download_that_is_talking() {
        // A downloads U. The user clicks U again; the server refuses, and the
        // start carries a reason.
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        at(&mut d, 10, Event::Progress { op: 1 });
        at(&mut d, 11, again(2));
        at(&mut d, 11, finished(2, false));
        assert_eq!(counts(&d), (1, 1, 0, 1), "A still runs, and the refusal is a failure");
        at(&mut d, 12, Event::Progress { op: 1 });
        at(&mut d, 20, finished(1, true));
        assert_eq!(counts(&d), (1, 0, 1, 1), "A's end was not lost");
    }

    #[test]
    fn a_resume_of_a_failure_does_not_take_over_a_live_download_of_the_same_address() {
        // F (op 1) failed; G (op 2) of the same address runs; F is resumed.
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        at(&mut d, 1, finished(1, false));
        at(&mut d, 1, start(2));
        at(&mut d, 5, Event::Progress { op: 2 });
        at(&mut d, 6, again(3));
        assert_eq!(counts(&d), (2, 2, 0, 0), "both run, and F is no failure now");
        at(&mut d, 7, Event::Progress { op: 2 });
        at(&mut d, 8, finished(2, true));
        at(&mut d, 9, finished(3, true));
        assert_eq!(counts(&d), (2, 0, 2, 0));
    }

    #[test]
    fn a_start_that_follows_a_quiet_download_is_its_retry() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        at(&mut d, 2, again(2));
        assert_eq!(d.slots.len(), 2, "2 s is not quiet: it is no retry");
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        at(&mut d, 3, again(2));
        assert_eq!(d.slots.len(), 1, "3 s is: a retry takes over");
    }

    #[test]
    fn a_stalled_ghost_is_dropped_when_a_later_operation_ends_and_a_resume_finds_the_failure() {
        // A and B (ops 1 and 2) download U; 3 is a retry of one of them, and
        // nothing says which, so 1 is left a ghost.
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start(2));
        at(&mut d, 1, again(3));
        for s in (10..100).step_by(10) {
            at(&mut d, s, Event::Progress { op: 2 });
            at(&mut d, s, Event::Progress { op: 3 });
        }
        at(&mut d, 100, finished(3, true));
        assert_eq!(d.slots.len(), 1, "the ghost went with the end of a later operation; op 2 is live");
        at(&mut d, 100, finished(2, true));
        assert!(d.slots.is_empty());
        // An unrelated failure of the same address, then its resume.
        at(&mut d, 110, start(4));
        at(&mut d, 111, finished(4, false));
        assert_eq!(counts(&d), (3, 0, 2, 1));
        at(&mut d, 120, again(5));
        assert_eq!(counts(&d), (3, 1, 2, 0), "the failure was resumed, not left counted");
        at(&mut d, 121, finished(5, true));
        assert_eq!(counts(&d), (3, 0, 3, 0));
    }

    #[test]
    fn a_ghost_that_has_not_been_dropped_does_not_take_a_later_resume() {
        // The ghost (op 1) reported at 0; F (op 4) failed at 20, and was
        // resumed at 40, with the ghost stalled since 30.
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start(2));
        at(&mut d, 1, again(3));
        at(&mut d, 2, finished(3, true));
        at(&mut d, 2, finished(2, true));
        at(&mut d, 10, start(4));
        at(&mut d, 20, finished(4, false));
        assert_eq!(counts(&d), (3, 1, 2, 1), "the ghost still counts at 20 s");
        at(&mut d, 40, again(5));
        assert_eq!(counts(&d), (3, 1, 2, 0), "F runs again, the ghost is stalled");
        assert_eq!(d.slots.len(), 2);
        at(&mut d, 41, finished(5, true));
        assert_eq!(counts(&d), (3, 0, 3, 0));
        assert!(d.slots.is_empty(), "the ghost went with F's end");
    }

    #[test]
    fn a_stalled_download_is_the_retry_when_it_is_the_later_one() {
        // The same, but the failure is the older: the ghost-or-hang is later.
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        at(&mut d, 1, finished(1, false));
        at(&mut d, 2, start(2));
        at(&mut d, 40, again(3));
        assert_eq!(counts(&d), (2, 1, 0, 1), "the hung download's retry takes over; F stays failed");
    }

    #[test]
    fn bytes_for_a_paused_or_a_stopped_download_change_nothing() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start_on(2, VIEW, OTHER, false));
        at(&mut d, 1, Event::Paused { op: 1 });
        at(&mut d, 1, finished(2, false));
        at(&mut d, 5, Event::Progress { op: 1 });
        at(&mut d, 5, Event::Progress { op: 2 });
        assert_eq!(running_at(&mut d, 5), 0);
        assert_eq!(counts(&d), (2, 0, 0, 1));
        // The stopped one's time is when it stopped, not when bytes came.
        assert_eq!(d.slots.iter().find(|s| s.op == 2).map(|s| s.last), Some(base() + Duration::from_secs(1)));
        at(&mut d, 6, Event::Resumed { op: 1 });
        assert_eq!(running_at(&mut d, 6), 1);
    }

    #[test]
    fn a_resume_of_a_failure_does_not_take_over_a_paused_download_of_the_same_address() {
        // P (op 1) of U is paused; S (op 2) of U failed and is resumed.
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start(2));
        at(&mut d, 1, Event::Paused { op: 1 });
        at(&mut d, 2, finished(2, false));
        assert_eq!(counts(&d), (2, 0, 0, 1));
        at(&mut d, 10, again(3));
        assert_eq!(counts(&d), (2, 1, 0, 0), "S runs again and is no failure; P is still paused");
        // P is resumed later: its events still count.
        at(&mut d, 20, Event::Resumed { op: 1 });
        assert_eq!(running_at(&mut d, 20), 2);
        at(&mut d, 21, finished(1, true));
        at(&mut d, 22, finished(3, true));
        assert_eq!(counts(&d), (2, 0, 2, 0));
    }

    #[test]
    fn a_start_with_a_reason_beside_a_lone_paused_download_gets_a_slot_of_its_own() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        at(&mut d, 1, Event::Paused { op: 1 });
        at(&mut d, 10, again(2));
        assert_eq!(d.slots.len(), 2, "no stopped download to resume, and the paused one is not taken");
        at(&mut d, 11, finished(2, false));
        at(&mut d, 12, Event::Resumed { op: 1 });
        at(&mut d, 13, finished(1, true));
        assert_eq!(counts(&d), (1, 0, 1, 1));
    }

    #[test]
    fn a_pause_or_a_resume_told_for_a_stopped_download_changes_nothing() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        at(&mut d, 1, finished(1, false));
        at(&mut d, 5, Event::Paused { op: 1 });
        at(&mut d, 6, Event::Resumed { op: 1 });
        assert_eq!(running_at(&mut d, 6), 0, "still stopped");
        assert_eq!(d.slots[0].standing, Standing::Stopped);
        assert_eq!(d.slots[0].last, base() + Duration::from_secs(1), "the time it stopped");
        assert_eq!(counts(&d), (1, 0, 0, 1));
    }
}
