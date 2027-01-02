//! Downloads (design doc, "A downloads list of Taser's own (#31)"). WebView2
//! saves the file; Taser lists it in its own page (`ui/js/downloads.js`,
//! opened by Ctrl+J, the strip's downloads button and the menu) and counts
//! what happened, so the strip's downloads button appears once the session
//! has had a download and shows whether one runs.
//!
//! One list for the profile, in memory only: every window's page draws the
//! same rows (`render_all`). WebView2's own flyout stays shown only for the
//! types it may hold for a decision (`list::holds_flyout`); it is the page
//! area's (top-right corner) and opens on the active tab's webview.
//!
//! A download's operation dies with its tab's webview (probed), so a tab that
//! is closed while one of its downloads is running or paused keeps its webview,
//! hidden (`park`), until the download ends: at most `MAX_PARKED`, the oldest
//! given up first. A download whose webview is given up (or its window closed)
//! stays in the list as "not followed" (`Downloads::forget_view`): it goes on in
//! the background, with no control and no end seen.
//!
//! With "Always ask where to save files" on, a download is in the list only
//! once it has a path: until then `native` holds it, and `ask` says whose
//! Save dialog is next (`on_save_event`). A tab closed meanwhile is parked
//! like one whose download runs.

mod ask;
mod list;

use crate::app::App;
use crate::containers::ContainerId;
use crate::native;
use crate::overlay::Mode;
use crate::toolbar::Button;
use ask::Asks;
pub use ask::{MAX_ASKED, Question, SaveEvent};
pub(crate) use list::is_unseen;
use list::name_from_path;
pub use list::{Row, RowState, Why, holds_flyout};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How many downloads are followed at once. A page can start downloads as it
/// likes, so what is kept per download is bounded.
const MAX_SLOTS: usize = 64;
/// How many downloads the list keeps, ended ones included.
const MAX_ROWS: usize = 100;
/// How many closed tabs' webviews are kept hidden for a download that is
/// still on its way (`park`). One more, and the oldest goes: its rows show as
/// not followed.
pub const MAX_PARKED: usize = 4;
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
    /// What the list shows of an operation, sent after the event it goes
    /// with (`Started`, `Progress`, `Finished`). It counts nothing.
    Detail { op: u64, detail: Detail },
    /// "Open" or "Show in folder" of row `row` ended (it runs on a thread of
    /// its own); `ok` false: the shell would not.
    Shell { row: u64, what: Shell, ok: bool },
}

/// What the shell was asked for a downloaded file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    Open,
    Folder,
}

/// What WebView2 says of one operation, for the list. Each part is present
/// only if it was read.
#[derive(Clone, Debug, Default)]
pub struct Detail {
    /// Where the file goes (or went): its name is the row's.
    pub path: Option<PathBuf>,
    pub received: Option<i64>,
    pub total: Option<i64>,
    /// The flyout was left shown for it (`list::holds_flyout`).
    pub flyout: Option<bool>,
    pub can_resume: Option<bool>,
    /// Why it stopped, with an end that is not a completion.
    pub why: Option<Why>,
}

/// A line for the page's status line: what happened, to which download, and
/// the kind of window it may be told to (a private download's name is never
/// drawn in a normal window).
#[derive(Debug, PartialEq, Eq)]
pub struct Said {
    pub code: &'static str,
    pub name: String,
    pub private: bool,
}

impl Said {
    fn new(code: &'static str, row: &Row) -> Said {
        Said { code, name: row.name.clone(), private: row.private }
    }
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
    /// The address was longer than `MAX_URI` and is cut.
    cut_short: bool,
    standing: Standing,
    /// When the operation last reported anything (a start, bytes, a pause, a
    /// resume).
    last: Instant,
    /// The list's row for it (`Downloads::rows`).
    row: u64,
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
    /// Of those, the ones begun in a private window (`mark_private`): their
    /// rows and the strip's button are the private windows' alone, and the
    /// normal ones' are the rest (`started_in`).
    pub started_private: u32,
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
    /// The list: every download of the session, oldest first (at most
    /// `MAX_ROWS`; the ended ones go first). A slot names its row.
    rows: Vec<Row>,
    next_row: u64,
    /// Operations nothing follows any more (replaced, ended, dropped with their
    /// row, or their tab closed): `on_event` lets `native` forget them.
    dropped: Vec<u64>,
    /// Webviews that had an operation end since `take_ended_views`.
    ended_views: Vec<u64>,
    /// The "where to save" questions, waiting for their dialog.
    pub asks: Asks,
    /// What the page says in its status line (read aloud by a screen reader):
    /// a code the page has a text for, and the name of the download it is
    /// about. A download that finished or failed, or an "Open" or "Show in
    /// folder" the shell would not do. The last one told stays until the page
    /// is opened again. It is told only to windows of the kind of the download
    /// it is about: a private download's name is never drawn in a normal
    /// window (#29).
    pub note: Option<Said>,
    /// Tabs opened by "Retry" with the address they were opened on: closed
    /// when their download ends (`close_retry_tabs`).
    retry_tabs: Vec<(crate::tabs::TabId, String)>,
    /// How many rows the page was last told are held (`tick`).
    held_seen: usize,
    /// The tabs whose webviews are parked, oldest first (the webviews are in
    /// their windows' `Win::parked`).
    parked: ParkedOrder,
    /// The webviews of private windows (#29), while they are open: what begins
    /// in one is private, and shown only in the private windows' list. Tab ids
    /// are never reused, so an id here is one webview; `forget_view` takes it
    /// out.
    private_views: Vec<u64>,
    /// The webviews of containers' tabs, and which container: "Try again"
    /// asks for a download in the container it began in.
    container_views: Vec<(u64, ContainerId)>,
}

/// The tabs whose webviews are parked, oldest first (the webviews are in their
/// windows' `Win::parked`). Pure, so the cap and the order can be tested.
#[derive(Debug, Default)]
struct ParkedOrder(Vec<crate::tabs::TabId>);

impl ParkedOrder {
    /// Parks `tab` as the newest. Returns the tabs that must go to stay within
    /// `cap`, oldest first.
    fn add(&mut self, tab: crate::tabs::TabId, cap: usize) -> Vec<crate::tabs::TabId> {
        self.0.retain(|t| *t != tab);
        self.0.push(tab);
        let over = self.0.len().saturating_sub(cap);
        self.0.drain(..over).collect()
    }

    /// `tab` is no longer parked. False if it was not.
    fn remove(&mut self, tab: crate::tabs::TabId) -> bool {
        let before = self.0.len();
        self.0.retain(|t| *t != tab);
        self.0.len() != before
    }

    /// The parked tabs that nothing keeps (`kept` says no), oldest first.
    fn unkept(&self, kept: impl Fn(crate::tabs::TabId) -> bool) -> Vec<crate::tabs::TabId> {
        self.0.iter().copied().filter(|t| !kept(*t)).collect()
    }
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
            Event::Started { op, view, uri, continues } => {
                let cut_short = uri.len() > MAX_URI;
                self.start(op, view, cut(uri), cut_short, continues, now);
            }
            Event::Progress { op } => {
                // Bytes say something only of a running download: a paused or
                // stopped one stays so (a stopped one's `last` is when it
                // stopped).
                if let Some(slot) = self.slot_mut(op)
                    && slot.standing == Standing::Running
                {
                    slot.last = now;
                    self.touch(op, now);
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
                    self.set_state(op, RowState::Paused, now);
                }
            }
            Event::Resumed { op } => {
                if let Some(slot) = self.slot_mut(op)
                    && slot.standing != Standing::Stopped
                {
                    slot.last = now;
                    slot.standing = Standing::Running;
                    self.set_state(op, RowState::Running, now);
                }
            }
            Event::Finished { op, ok, file } => self.finish(op, ok, file, now),
            Event::Detail { op, detail } => self.detail(op, detail, now),
            Event::Shell { row, what, ok } => {
                // Said only for a row still in the list.
                if !ok && let Some(r) = self.rows.iter().find(|r| r.id == row) {
                    let code = match what {
                        Shell::Open => "open-failed",
                        Shell::Folder => "folder-failed",
                    };
                    self.note = Some(Said::new(code, r));
                }
            }
        }
        self.refresh(now);
    }

    /// Brings `active` up to date at `now`: downloads stall as time passes.
    pub fn refresh(&mut self, now: Instant) {
        self.active = self.slots.iter().filter(|s| s.counts_as_running(now)).count() as u32;
    }

    /// When the next running download would stall, or a row would count as
    /// held, if none has yet: the time to wake up and `refresh`. None when
    /// nothing runs, so an idle Taser sleeps.
    pub fn due(&self, now: Instant) -> Option<Instant> {
        let stall = self.slots.iter().filter(|s| s.counts_as_running(now)).map(|s| s.last + STALL).min();
        let held = self.rows.iter().filter_map(|r| r.held_due(now)).min();
        [stall, held].into_iter().flatten().min()
    }

    fn slot_mut(&mut self, op: u64) -> Option<&mut Slot> {
        self.slots.iter_mut().find(|s| s.op == op)
    }

    // ---- the list

    /// The row that operation `op` stands for. None for an operation that was
    /// taken over or let go: what it says is no longer the download's.
    fn row_of_op(&mut self, op: u64) -> Option<&mut Row> {
        let id = self.slots.iter().find(|s| s.op == op)?.row;
        self.rows.iter_mut().find(|r| r.id == id)
    }

    /// A row for a download that just started. The list keeps at most
    /// `MAX_ROWS`: an ended one goes first, the oldest.
    fn add_row(&mut self, slot: &Slot, now: Instant) -> u64 {
        self.next_row += 1;
        let id = self.next_row;
        let mut row = Row::new(id, slot.view, slot.uri.clone(), slot.op, now);
        row.uri_cut = slot.cut_short;
        row.private = self.is_private(slot.view);
        row.container = self.container_of(slot.view);
        self.rows.push(row);
        while self.rows.len() > MAX_ROWS {
            let i = self.rows.iter().position(|r| !r.state.live()).unwrap_or(0);
            let gone = self.rows.remove(i);
            self.forget_row_ops(&gone);
        }
        id
    }

    /// Lets go of what follows row `gone`: its slot, if one is left, and its
    /// operation.
    fn forget_row_ops(&mut self, gone: &Row) {
        self.slots.retain(|s| s.row != gone.id);
        if gone.op != 0 {
            self.dropped.push(gone.op);
        }
    }

    /// Bytes or a sign of life for the row of `op`.
    fn touch(&mut self, op: u64, now: Instant) {
        if let Some(r) = self.row_of_op(op) {
            r.last = now;
        }
    }

    fn set_state(&mut self, op: u64, state: RowState, now: Instant) {
        if let Some(r) = self.row_of_op(op)
            && r.state.live()
        {
            r.state = state;
            r.last = now;
        }
    }

    /// What WebView2 says of `op`: the row takes what was read.
    fn detail(&mut self, op: u64, d: Detail, now: Instant) {
        let Some(r) = self.row_of_op(op) else { return };
        if let Some(path) = d.path {
            // WebView2 may rename the file (`a (1).bin`), so the name is read
            // again whenever the path is.
            if let Some(name) = name_from_path(&path) {
                r.name = name;
            }
            r.path = Some(path);
        }
        if let Some(n) = d.received {
            r.received = n.max(0);
        }
        if let Some(n) = d.total {
            r.total = n.max(0);
        }
        if let Some(f) = d.flyout {
            r.flyout = f;
        }
        if let Some(c) = d.can_resume {
            r.can_resume = c;
        }
        if d.why.is_some() {
            r.why = d.why;
        }
        r.last = now;
    }

    /// The row of a download that ended.
    fn end_row(&mut self, row: u64, ok: bool, file: Option<PathBuf>, now: Instant) {
        let Some(r) = self.rows.iter_mut().find(|r| r.id == row) else { return };
        r.last = now;
        // Said once, for a download the user did not stop themselves.
        let said = if ok { Some("done") } else { None };
        if ok {
            r.state = RowState::Done;
            if let Some(file) = file {
                if let Some(name) = name_from_path(&file) {
                    r.name = name;
                }
                r.path = Some(file);
            }
            if r.total > 0 {
                r.received = r.total;
            }
            r.can_resume = false;
        } else {
            let why = r.why.take().unwrap_or(Why::Other);
            r.state = RowState::Failed(why);
            if why != Why::Cancelled {
                self.note = Some(Said::new("failed", r));
            }
        }
        if let Some(code) = said {
            self.note = Some(Said::new(code, r));
        }
    }

    /// Webview `view` is gone (its tab closed): its downloads that were on
    /// their way are not followed any more, and nothing can be asked of the
    /// ones that ended either (their operations died with it).
    pub fn forget_view(&mut self, view: u64) {
        self.private_views.retain(|v| *v != view);
        self.container_views.retain(|(v, _)| *v != view);
        for r in self.rows.iter_mut().filter(|r| r.view == view) {
            if r.state.live() {
                r.state = RowState::NotFollowed;
            }
            r.can_resume = false;
            r.op = 0;
        }
        let gone: Vec<u64> = self.slots.iter().filter(|s| s.view == view).map(|s| s.op).collect();
        self.slots.retain(|s| s.view != view);
        self.dropped.extend(gone);
    }

    /// Gives up following row `id`, which is on its way: WebView2 would not
    /// cancel it (its operation is gone or refuses). The row becomes "not
    /// followed", which can be removed, as a closed tab's does; the download, if
    /// it is still there, goes on unseen. False for a row that is not on its way.
    pub fn lose(&mut self, id: u64) -> bool {
        let Some(row) = self.rows.iter_mut().find(|r| r.id == id && r.state.live()) else { return false };
        row.state = RowState::NotFollowed;
        row.can_resume = false;
        let op = std::mem::take(&mut row.op);
        self.slots.retain(|s| s.row != id);
        if op != 0 {
            self.dropped.push(op);
        }
        true
    }

    /// Takes row `id` out of the list. Only one that is over, never one that
    /// is on its way (it would still be there, with nothing showing it).
    /// `private`: the window asking is a private one; a row of the other kind
    /// is not its to remove.
    pub fn remove(&mut self, id: u64, private: bool) -> bool {
        let Some(i) = self.rows.iter().position(|r| r.id == id && r.private == private && !r.state.live()) else {
            return false;
        };
        let gone = self.rows.remove(i);
        self.forget_row_ops(&gone);
        true
    }

    /// Takes every row of the kind that is over out of the list.
    pub fn clear_ended(&mut self, private: bool) -> usize {
        let before = self.rows.len();
        let (ended, kept): (Vec<Row>, Vec<Row>) =
            std::mem::take(&mut self.rows).into_iter().partition(|r| r.private == private && !r.state.live());
        self.rows = kept;
        for gone in &ended {
            self.forget_row_ops(gone);
        }
        before - self.rows.len()
    }

    /// The list, oldest first, for the self-test to read.
    #[cfg(feature = "selftest")]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// A download of webview `view` is on its way (running or paused) and its
    /// operation can still be asked.
    pub fn has_live(&self, view: u64, now: Instant) -> bool {
        // A file that is held and has no flyout to decide in can only be
        // cancelled, which needs this very webview: not worth keeping it for
        // (it is let go, and the row is "not followed").
        self.rows.iter().any(|r| r.view == view && r.state.live() && r.op != 0 && !(r.held(now) && !r.flyout))
    }

    /// How many webviews are parked (the self-test reads it).
    #[cfg(feature = "selftest")]
    pub fn parked(&self) -> usize {
        self.parked.0.len()
    }

    /// The row `id`, if it is in the list.
    #[cfg(any(test, feature = "selftest"))]
    pub fn row(&self, id: u64) -> Option<&Row> {
        self.rows.iter().find(|r| r.id == id)
    }

    /// The row `id` of the kind a window asks for: a private window's page
    /// cannot name a normal row, nor the other way round, whatever id it sends.
    pub fn row_in(&self, id: u64, private: bool) -> Option<&Row> {
        self.rows.iter().find(|r| r.id == id && r.private == private)
    }

    /// The rows of one kind, newest first, as the page draws them.
    pub fn views(&self, now: Instant, private: bool) -> Vec<list::View<'_>> {
        self.rows.iter().rev().filter(|r| r.private == private).map(|r| r.view(now)).collect()
    }

    /// Marks webview `view` as a private window's: its downloads are private.
    pub fn mark_private(&mut self, view: u64) {
        if !self.private_views.contains(&view) {
            self.private_views.push(view);
        }
    }

    fn is_private(&self, view: u64) -> bool {
        self.private_views.contains(&view)
    }

    /// Marks webview `view` as one of container `container`.
    pub fn mark_container(&mut self, view: u64, container: ContainerId) {
        if self.container_of(view).is_none() {
            self.container_views.push((view, container));
        }
    }

    fn container_of(&self, view: u64) -> Option<ContainerId> {
        self.container_views.iter().find(|(v, _)| *v == view).map(|(_, c)| *c)
    }

    /// The last private window closed: its downloads leave the list, as its
    /// pages and cookies leave the profile. The files stay where they were
    /// saved. Nothing of them is followed any more (their tabs are gone).
    pub fn forget_private(&mut self) {
        let (gone, kept): (Vec<Row>, Vec<Row>) = std::mem::take(&mut self.rows).into_iter().partition(|r| r.private);
        self.rows = kept;
        for row in &gone {
            self.forget_row_ops(row);
        }
        self.started = self.started.saturating_sub(self.started_private);
        self.started_private = 0;
        self.private_views.clear();
        self.clear_note(true);
    }

    /// Forgets what the status line said to windows of the kind.
    pub fn clear_note(&mut self, private: bool) {
        if self.note.as_ref().is_some_and(|n| n.private == private) {
            self.note = None;
        }
    }

    /// How many downloads of the kind began this session (what shows a
    /// strip's button).
    pub fn started_in(&self, private: bool) -> u32 {
        if private { self.started_private } else { self.started.saturating_sub(self.started_private) }
    }

    /// Whether a download of the kind is running at `now`.
    pub fn running_in(&self, private: bool, now: Instant) -> bool {
        self.slots.iter().any(|s| self.is_private(s.view) == private && s.counts_as_running(now))
    }

    /// Whether a download of the kind is not over: running (one that has
    /// stalled or is held for a decision too), paused, or waiting to hear
    /// where to be saved (`held`: whether `native` still holds that one).
    pub fn unfinished_in(&self, private: bool, held: impl Fn(u64) -> bool) -> bool {
        self.rows.iter().any(|r| r.private == private && r.state.live())
            || self.asks.any(|q| self.is_private(q.tab) == private && held(q.id))
    }

    /// How many rows are held at `now` (the list redraws when it changes).
    pub fn held_count(&self, now: Instant) -> usize {
        self.rows.iter().filter(|r| r.held(now)).count()
    }

    /// Operations let go since the last call: `native` forgets them.
    pub fn take_dropped(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.dropped)
    }

    /// Webviews that had a download end since the last call.
    pub fn take_ended_views(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.ended_views)
    }

    fn start(&mut self, op: u64, view: u64, uri: String, cut_short: bool, continues: bool, now: Instant) {
        let mut slot = Slot { op, view, uri, cut_short, standing: Standing::Running, last: now, row: 0 };
        match self.join(&slot.uri, slot.view, continues, now) {
            Join::New => {
                self.started += 1;
                if self.is_private(slot.view) {
                    self.started_private += 1;
                }
                slot.row = self.add_row(&slot, now);
                self.push(slot, now);
            }
            Join::Apart => {
                slot.row = self.add_row(&slot, now);
                self.push(slot, now);
            }
            Join::Slot(i) => {
                let old = &mut self.slots[i];
                // It was counted as failed; it runs, so it is no failure now.
                if old.standing == Standing::Stopped {
                    self.failed = self.failed.saturating_sub(1);
                }
                // The same download goes on, as a new operation: the row stays
                // and follows it, and the old operation is let go.
                slot.row = old.row;
                self.dropped.push(old.op);
                *old = slot;
                let (row, op) = (old.row, old.op);
                if let Some(r) = self.rows.iter_mut().find(|r| r.id == row) {
                    r.state = RowState::Running;
                    r.op = op;
                    r.why = None;
                    r.can_resume = false;
                    r.last = now;
                }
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
        let (view, uri, row) = (self.slots[i].view, self.slots[i].uri.clone(), self.slots[i].row);
        self.ended_views.push(view);
        if ok {
            self.completed += 1;
            self.last_file = file.clone();
            // A completed download is not resumed.
            self.slots.remove(i);
            self.dropped.push(op);
        } else {
            self.failed += 1;
            self.slots[i].standing = Standing::Stopped;
            // When it stopped: a resume goes to the latest (`join`).
            self.slots[i].last = now;
        }
        self.end_row(row, ok, file, now);
        // A later operation of the same webview and address has ended, so a
        // stalled earlier one is a ghost: drop it, or a later resume could
        // take its slot (`join`). Its row is a ghost too.
        let ghosts: Vec<(u64, u64)> = self
            .slots
            .iter()
            .filter(|s| s.view == view && s.uri == uri && s.op < op && s.stalled(now))
            .map(|s| (s.op, s.row))
            .collect();
        for (ghost_op, ghost_row) in ghosts {
            self.slots.retain(|s| s.op != ghost_op);
            self.dropped.push(ghost_op);
            self.rows.retain(|r| r.id != ghost_row);
        }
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
            let gone = self.slots.remove(i);
            self.dropped.push(gone.op);
            // Nothing follows it now: the list says so, if it was still on its way.
            if let Some(r) = self.rows.iter_mut().find(|r| r.id == gone.row)
                && r.state.live()
            {
                r.state = RowState::NotFollowed;
                r.can_resume = false;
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

// ---- the page

/// Messages from the downloads page (`ui/js/downloads.js`): closed, with the
/// number of a row at most. Rust looks the row up in its own list, so a path or
/// an address never comes from the page, and a number it does not hold is
/// ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DlCmd {
    Pause(u64),
    Resume(u64),
    Cancel(u64),
    /// Ask again for a download that stopped.
    Retry(u64),
    /// Open the downloaded file.
    Open(u64),
    /// Show the downloaded file in its folder.
    Folder(u64),
    /// Take one row that is over out of the list.
    Remove(u64),
    /// Take every row that is over out of the list.
    Clear,
    /// Show WebView2's flyout, where a held download is decided.
    Flyout,
}

impl DlCmd {
    pub const NAMES: &[&str] = &[
        "dl-pause",
        "dl-resume",
        "dl-cancel",
        "dl-retry",
        "dl-open",
        "dl-folder",
        "dl-remove",
        "dl-clear",
        "dl-flyout",
    ];

    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        // A row number: digits only, as many as a u64 has at most.
        let id = || {
            let a = arg?;
            (!a.is_empty() && a.len() <= 20 && a.bytes().all(|b| b.is_ascii_digit())).then(|| a.parse::<u64>().ok())?
        };
        Some(match (name, arg) {
            ("dl-pause", Some(_)) => Self::Pause(id()?),
            ("dl-resume", Some(_)) => Self::Resume(id()?),
            ("dl-cancel", Some(_)) => Self::Cancel(id()?),
            ("dl-retry", Some(_)) => Self::Retry(id()?),
            ("dl-open", Some(_)) => Self::Open(id()?),
            ("dl-folder", Some(_)) => Self::Folder(id()?),
            ("dl-remove", Some(_)) => Self::Remove(id()?),
            ("dl-clear", None) => Self::Clear,
            ("dl-flyout", None) => Self::Flyout,
            _ => return None,
        })
    }
}

/// What the page is sent.
#[derive(serde::Serialize)]
struct Page<'a> {
    rows: Vec<list::View<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<Note<'a>>,
}

#[derive(serde::Serialize)]
struct Note<'a> {
    code: &'static str,
    name: &'a str,
}

/// Ctrl+J, the strip button and the menu: the downloads page. Ctrl+J while it
/// is up closes it.
pub fn toggle(app: &mut App) {
    if app.win().overlay.mode == Mode::Downloads {
        crate::overlay::close(app);
        app.focus_after_switch();
        return;
    }
    open(app);
}

/// Opens the page in this window. The list is the profile's: another window
/// of the same kind may show it too. A private window's list is its own: it
/// shows only the downloads begun in private windows, and a normal window's
/// list shows none of them (#29).
pub fn open(app: &mut App) {
    // (Hands over, never hides: the menu may be up, and hide-then-show blurs the page.)
    crate::overlay::hand_over(app);
    // The page hangs under the strip, so fullscreen gives way (as for Ctrl+H).
    if app.win().fullscreen.on() {
        crate::page_tools::leave_fullscreen(app);
    }
    let private = app.win().private;
    app.downloads.clear_note(private);
    render(app, false);
}

/// Draws the rows in this window's overlay. `keep`: an update of the page that
/// is up (the keyboard stays where it is).
fn render(app: &mut App, keep: bool) {
    let private = app.win().private;
    let note =
        app.downloads.note.as_ref().filter(|n| n.private == private).map(|n| Note { code: n.code, name: &n.name });
    let page = Page { rows: app.downloads.views(Instant::now(), private), note };
    let Ok(json) = serde_json::to_string(&page) else { return };
    let bounds = crate::overlay::panel_rect(crate::overlay::win_size(app), app.top_rows());
    crate::overlay::show(app, Mode::Downloads, format!("xbd.show({json},{keep})"), bounds);
}

/// Redraws the page in every window that shows it: each kind of window has one
/// list (`render` draws the right one).
fn render_all(app: &mut App) {
    app.each_window(|app| {
        if app.win().overlay.mode == Mode::Downloads {
            render(app, true);
        }
    });
}

/// `UiCommand::Downloads`: a button of the page. Only while this window shows
/// the page (a late press from one that closed is ignored).
pub fn on_command(app: &mut App, cmd: DlCmd) {
    if app.win().overlay.mode != Mode::Downloads {
        return;
    }
    let private = app.win().private;
    app.downloads.clear_note(private);
    match cmd {
        DlCmd::Pause(id) => control(app, id, native::DownloadAction::Pause),
        DlCmd::Resume(id) => control(app, id, native::DownloadAction::Resume),
        DlCmd::Cancel(id) => control(app, id, native::DownloadAction::Cancel),
        DlCmd::Retry(id) => retry(app, id),
        DlCmd::Open(id) => shell(app, id, Shell::Open),
        DlCmd::Folder(id) => shell(app, id, Shell::Folder),
        DlCmd::Remove(id) => {
            app.downloads.remove(id, private);
        }
        DlCmd::Clear => {
            app.downloads.clear_ended(private);
        }
        DlCmd::Flyout => {
            // The page gives way to the flyout, which hangs on the active tab.
            crate::overlay::close(app);
            app.focus_after_switch();
            toggle_flyout(app);
        }
    }
    after(app);
}

/// Pause, resume or cancel row `id`, if it is in a state that allows it. The
/// state change comes back as an event.
fn control(app: &mut App, id: u64, action: native::DownloadAction) {
    let Some(row) = app.downloads.row_in(id, app.win().private) else { return };
    let allowed = match action {
        native::DownloadAction::Pause => row.state == RowState::Running,
        native::DownloadAction::Resume => row.state == RowState::Paused,
        native::DownloadAction::Cancel => row.state.live(),
    };
    if !allowed {
        return;
    }
    let done = row.op != 0 && native::control_operation(row.op, action);
    if !done {
        log!("download {id}: WebView2 would not {action:?} it");
        // A row that cannot be cancelled would stay on the page for good, with
        // nothing to remove it: it is not followed any more.
        if action == native::DownloadAction::Cancel {
            app.downloads.lose(id);
            sync_ui(app);
        }
    }
}

/// Asks again for a download that stopped: WebView2 resumes it if it says it
/// can (a new operation, joined to the row); else the address opens in a new
/// background tab, which downloads it, and closes when that download ends
/// (`close_retry_tabs`).
fn retry(app: &mut App, id: u64) {
    let private = app.win().private;
    let Some(row) = app.downloads.row_in(id, private).filter(|r| matches!(r.state, RowState::Failed(_))) else {
        return;
    };
    let (op, can_resume, uri, fetch) = (row.op, row.can_resume, row.uri.clone(), row.view(Instant::now()).retry);
    let (name, container) = (row.name.clone(), row.container);
    if can_resume && op != 0 && native::control_operation(op, native::DownloadAction::Resume) {
        return;
    }
    if !fetch {
        return;
    }
    // A deleted container's download is not asked for outside it.
    if container.is_some_and(|c| app.containers.get(c).is_none()) {
        app.downloads.note = Some(Said { code: "retry-failed", name, private });
        return;
    }
    match app.open_tab_contained(&uri, crate::tabs::Placement::End, false, container) {
        Ok(tab) => {
            app.downloads.retry_tabs.push((tab, uri));
            if app.downloads.retry_tabs.len() > MAX_SLOTS {
                app.downloads.retry_tabs.remove(0);
            }
        }
        Err(e) => {
            // The row stays as it was, "failed", and the status line says why
            // nothing happened.
            log!("download {id}: the tab for \"Try again\" could not be made: {e}");
            app.downloads.note = Some(Said { code: "retry-failed", name, private });
        }
    }
}

/// Open the file of row `id`, or show it in its folder: on a thread of its
/// own, and the page hears if the shell would not.
fn shell(app: &mut App, id: u64, what: Shell) {
    let private = app.win().private;
    let done = app.downloads.row_in(id, private).filter(|r| r.state == RowState::Done);
    let Some(path) = done.and_then(|r| r.path.clone()) else { return };
    let proxy = app.proxy().clone();
    native::shell_file(path, what == Shell::Folder, move |ok| {
        let _ = proxy.send_event(crate::app::UserEvent::Download(Event::Shell { row: id, what, ok }));
    });
}

/// What follows any change of the list: operations let go are forgotten, a tab
/// opened for a retry closes once its download ended, and the pages draw it.
fn after(app: &mut App) {
    let dropped = app.downloads.take_dropped();
    if !dropped.is_empty() {
        native::forget_operations(&dropped);
    }
    let ended = app.downloads.take_ended_views();
    close_retry_tabs(app, &ended);
    release_parked(app);
    render_all(app);
}

/// A tab that was opened by "Retry" has done its work once its download ended
/// (the download is the webview's, so the tab stays until then). One that
/// ended up on a page of its own, not on the address asked for (or the blank
/// page a download leaves a tab on: nothing is committed), stays.
fn close_retry_tabs(app: &mut App, ended: &[u64]) {
    let tabs: Vec<crate::tabs::TabId> = app
        .downloads
        .retry_tabs
        .iter()
        .filter(|(tab, _)| ended.contains(&u64::from(*tab)))
        .map(|(tab, _)| *tab)
        .collect();
    for tab in tabs {
        let Some(i) = app.downloads.retry_tabs.iter().position(|(t, _)| *t == tab) else { continue };
        let (_, uri) = app.downloads.retry_tabs.remove(i);
        let Some(win) = app.window_of_tab(tab) else { continue };
        let was = app.wins.current_id();
        if app.wins.select(win)
            && app.win().tabs.get(tab).is_some_and(|t| list::same_address(&t.url, &uri) || t.url == crate::url::BLANK)
            && app.win().tabs.total() > 1
        {
            app.close_tab(tab, false);
        }
        app.wins.select(was);
    }
}

/// Closing tab `tab` would end a download that is on its way, or one whose
/// path is still being asked (its operation dies with its webview): `park`
/// keeps the webview instead. Never for a tab of a deleted container: its
/// downloads stop with it, and it must not take another tab's place among the
/// kept ones.
pub fn keeps_view(app: &App, tab: crate::tabs::TabId) -> bool {
    let tab = u64::from(tab);
    if app.downloads.container_of(tab).is_some_and(|c| app.containers.get(c).is_none()) {
        return false;
    }
    app.downloads.has_live(tab, Instant::now()) || native::asks_about(tab)
}

/// Keeps the webview of a closed tab, hidden, muted and on a blank page (to free
/// the page it was on; the self-test checks that a download goes on after it),
/// out of every strip, until its downloads end
/// (`release_parked`). At `MAX_PARKED` the oldest goes, and its downloads are not
/// followed any more. The caller draws the pages (`on_tabs_closed`).
pub fn park(app: &mut App, tab: crate::tabs::TabId, view: wry::WebView) {
    let _ = view.set_visible(false);
    native::set_muted(&view, true);
    let _ = view.load_url("about:blank");
    // A retry that was waiting for this tab has nothing left to close.
    app.downloads.retry_tabs.retain(|(t, _)| *t != tab);
    app.win_mut().parked.push((tab, view));
    for oldest in app.downloads.parked.add(tab, MAX_PARKED) {
        drop_parked(app, oldest);
    }
}

/// Lets go of the parked webview of `tab`: its downloads are not followed.
fn drop_parked(app: &mut App, tab: crate::tabs::TabId) {
    app.downloads.parked.remove(tab);
    forget_tab(app, tab);
    let view = app
        .wins
        .iter_mut()
        .find_map(|(_, w)| w.parked.iter().position(|(t, _)| *t == tab).map(|i| w.parked.remove(i).1));
    drop(view);
}

/// Drops every parked webview whose downloads have all ended: a parked
/// webview is only kept for the ones on their way.
fn release_parked(app: &mut App) {
    let now = Instant::now();
    let done =
        app.downloads.parked.unkept(|t| app.downloads.has_live(u64::from(t), now) || native::asks_about(u64::from(t)));
    let dropped = !done.is_empty();
    for tab in done {
        drop_parked(app, tab);
    }
    // A download that was only held is no longer followed: a button that is
    // turned off has nothing left to stay for.
    if dropped {
        sync_ui(app);
    }
}

/// Container `container` is deleted: the webviews kept for its closed tabs'
/// downloads go too.
pub fn drop_container(app: &mut App, container: ContainerId) {
    let tabs: Vec<crate::tabs::TabId> = app
        .wins
        .iter()
        .flat_map(|(_, w)| w.parked.iter().map(|(t, _)| *t))
        .filter(|t| app.downloads.container_of(u64::from(*t)) == Some(container))
        .collect();
    for tab in tabs {
        drop_parked(app, tab);
    }
    on_tabs_closed(app);
}

/// Window `win` (the current one) is closing: its parked webviews go with it,
/// and their downloads are not followed any more.
pub fn forget_parked_of(app: &mut App, win: crate::win::WinId) {
    let tabs: Vec<crate::tabs::TabId> =
        app.wins.get(win).map(|w| w.parked.iter().map(|(t, _)| *t).collect()).unwrap_or_default();
    for tab in tabs {
        app.downloads.parked.remove(tab);
        forget_tab(app, tab);
    }
}

/// Tab `tab` closed: its downloads are not followed any more (their operations
/// went with its webview), and a retry waiting for it is off. The pages are
/// drawn by the caller's `on_tabs_closed`.
pub fn forget_tab(app: &mut App, tab: crate::tabs::TabId) {
    app.downloads.retry_tabs.retain(|(t, _)| *t != tab);
    native::forget_tab_downloads(u64::from(tab));
    app.downloads.forget_view(u64::from(tab));
}

/// A held download was reported, or its Save dialog closed. Like `on_event`,
/// this reads nothing of the current window.
pub fn on_save_event(app: &mut App, ev: SaveEvent) {
    match ev {
        SaveEvent::Asked(q) => app.downloads.asks.add(q, native::is_held),
        SaveEvent::Chosen { id, path } => {
            let Some(q) = app.downloads.asks.close(id) else { return };
            save_as(app, &q, path);
        }
    }
    open_save_dialog(app);
    sync_ui(app);
}

/// Saves the held download `q` at `path`, or cancels it.
fn save_as(app: &mut App, q: &Question, path: Option<PathBuf>) {
    match native::answer_save(q.id, path) {
        // Applied here, not posted: the list must know of the download before
        // anything else lets a parked webview go.
        Some(events) => events.into_iter().for_each(|ev| on_event(app, ev)),
        None => {
            // A tab "Try again" opened has nothing more to wait for, and a
            // parked one nothing to be kept for.
            close_retry_tabs(app, &[q.tab]);
            after(app);
        }
    }
}

/// Opens the Save dialog of the next download that waits, if none is open:
/// owned by its tab's window, on a thread of its own, which ends with the
/// answer (`SaveEvent::Chosen`).
fn open_save_dialog(app: &mut App) {
    while let Some(q) = app.downloads.asks.next(native::is_held) {
        let window = app.wins.iter().find(|(_, w)| {
            let is_it = |t: &crate::tabs::TabId| u64::from(*t) == q.tab;
            w.views.iter().map(|(t, _)| t).chain(w.parked.iter().map(|(t, _)| t)).any(is_it)
        });
        let asked = window
            .is_some_and(|(_, w)| show_save_dialog(app.proxy(), native::owner_handle(&w.window), w.private, q.clone()));
        if asked {
            return;
        }
        app.downloads.asks.close(q.id);
        save_as(app, &q, None);
    }
}

/// False if the dialog's thread could not be started.
#[cfg(not(feature = "selftest"))]
fn show_save_dialog(proxy: &native::Proxy, owner: isize, private: bool, q: Question) -> bool {
    let proxy = proxy.clone();
    let spawned = std::thread::Builder::new().name("xb-save-as".into()).spawn(move || {
        let path = native::pick_download(owner, &q.dir, &q.name, private);
        let _ = proxy.send_event(crate::app::UserEvent::SaveAs(SaveEvent::Chosen { id: q.id, path }));
    });
    spawned.inspect_err(|e| log!("no thread for the Save dialog: {e}")).is_ok()
}

/// The self-test opens no system dialog: the question stays open until the
/// step answers it with `SaveEvent::Chosen`.
#[cfg(feature = "selftest")]
fn show_save_dialog(_: &native::Proxy, _: isize, _: bool, _: Question) -> bool {
    true
}

/// After `forget_tab` for one tab or a window's: the pages draw the list, and
/// a question that waited behind one of theirs gets its dialog.
pub fn on_tabs_closed(app: &mut App) {
    after(app);
    open_save_dialog(app);
    sync_ui(app);
}

/// A download event is the profile's, not a window's: `Event` names its webview
/// (`view`) and operation (`op`), and what it changes is `app.downloads`, which
/// every strip shows. Nothing here reads the current window, so the window an
/// event is handled with (`App::select_for`) does not matter.
pub fn on_event(app: &mut App, ev: Event) {
    let progress = matches!(ev, Event::Progress { .. } | Event::Detail { .. });
    // Bytes alone do not change what a page shows beyond the bar: `Detail`
    // follows each and is what redraws.
    let quiet = matches!(ev, Event::Progress { .. });
    let was_running = running(app);
    app.downloads.apply(ev, Instant::now());
    // Bytes come about twice a second per download: the strip hears of them
    // only when they change whether a download runs.
    if !progress || was_running != running(app) {
        sync_ui(app);
    }
    if quiet {
        // Still let go of what the counts dropped.
        let dropped = app.downloads.take_dropped();
        if !dropped.is_empty() {
            native::forget_operations(&dropped);
        }
    } else {
        after(app);
    }
}

/// Lets downloads that have reported nothing for a while stop counting as
/// running, and tells the strip if that changes it (each pass of the event
/// loop, and its wake-up at `Downloads::due`). A download that has all its bytes
/// and no end for a while is held: the page says so.
pub fn tick(app: &mut App) {
    let was_running = running(app);
    let held = app.downloads.held_count(Instant::now());
    app.downloads.refresh(Instant::now());
    if was_running != running(app) {
        sync_ui(app);
    }
    if held != app.downloads.held_seen {
        app.downloads.held_seen = held;
        // A parked webview kept for a download that is now held has no use.
        release_parked(app);
        render_all(app);
    }
}

/// Whether a download runs, for the normal windows and for the private ones:
/// the strips hear of a change in either.
fn running(app: &App) -> [bool; 2] {
    let now = Instant::now();
    [app.downloads.running_in(false, now), app.downloads.running_in(true, now)]
}

/// Tells every strip whether to show its downloads button, and whether a
/// download is running. The button is there once the session has had a
/// download; turned off in Settings (`toolbar`), only while one is not over
/// (`unfinished_in`). The counts are the kind of window's: a private window's
/// strip hears of private downloads only, and a normal one of the others
/// (#29).
pub fn sync_ui(app: &App) {
    let d = &app.downloads;
    let now = Instant::now();
    let chosen = app.settings.value.toolbar.shows(Button::Downloads);
    for (_, w) in app.wins.iter() {
        let show = if chosen { d.started_in(w.private) > 0 } else { d.unfinished_in(w.private, native::is_held) };
        let busy = d.running_in(w.private, now);
        let _ = w.ui.evaluate_script(&format!("xb.downloads({show},{busy})"));
    }
}

/// WebView2's own flyout: opens it, or closes it when it is open. False when
/// there is no page to hang it on.
pub fn toggle_flyout(app: &mut App) -> bool {
    // The flyout hangs under the strip's corner, so fullscreen gives way (as
    // for the address bar and the history list).
    if app.win().fullscreen.on() {
        crate::page_tools::leave_fullscreen(app);
    }
    let Some(view) = app.active_page_view() else { return false };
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
    fn a_cut_address_is_not_offered_for_a_retry() {
        let mut d = Downloads::default();
        let long = format!("https://example.com/a.bin?sig={}", "x".repeat(MAX_URI));
        ap(&mut d, start_on(1, VIEW, &long, false));
        ap(&mut d, start_on(2, 2, "https://example.com/b.bin", false));
        at(&mut d, 1, finished(1, false));
        at(&mut d, 1, finished(2, false));
        let now = base() + Duration::from_secs(1);
        assert!(d.rows[0].uri_cut && !d.rows[0].refetchable(), "the address in the row is not the one asked for");
        assert!(!d.rows[0].view(now).retry);
        assert!(d.rows[1].refetchable() && d.rows[1].view(now).retry);
        // One of exactly the longest kept length was not cut.
        let exact = format!("https://example.com/{}", "y".repeat(MAX_URI - "https://example.com/".len()));
        assert_eq!(exact.len(), MAX_URI);
        ap(&mut d, start_on(3, 3, &exact, false));
        assert!(!d.rows[2].uri_cut);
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

    // ---- the list

    fn detail(op: u64, path: Option<&str>, received: i64, total: i64) -> Event {
        let detail =
            Detail { path: path.map(PathBuf::from), received: Some(received), total: Some(total), ..Detail::default() };
        Event::Detail { op, detail }
    }

    fn row_state(d: &Downloads, i: usize) -> RowState {
        d.rows[i].state
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "Windows folders: drive letters and UNC paths")]
    fn a_download_is_a_row_from_its_start_to_its_end() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        assert_eq!((d.rows.len(), row_state(&d, 0)), (1, RowState::Running));
        assert_eq!(d.rows[0].name, "a.bin", "from the address until WebView2 says where it goes");
        at(&mut d, 1, detail(1, Some(r"C:\dl\a (1).bin"), 10, 100));
        assert_eq!((d.rows[0].name.as_str(), d.rows[0].received, d.rows[0].total), ("a (1).bin", 10, 100));
        at(&mut d, 2, Event::Paused { op: 1 });
        assert_eq!(row_state(&d, 0), RowState::Paused);
        at(&mut d, 3, Event::Resumed { op: 1 });
        assert_eq!(row_state(&d, 0), RowState::Running);
        at(&mut d, 4, Event::Finished { op: 1, ok: true, file: Some(PathBuf::from(r"C:\dl\a.bin")) });
        let r = &d.rows[0];
        assert_eq!(
            (r.state, r.name.as_str(), r.received),
            (RowState::Done, "a.bin", 100),
            "the name is read again at the end"
        );
        assert_eq!(r.path.as_deref(), Some(std::path::Path::new(r"C:\dl\a.bin")));
        assert_eq!(d.note.as_ref().map(|n| n.code), Some("done"));
        assert!(d.take_dropped().contains(&1), "a completed operation is let go");
        assert_eq!(d.take_ended_views(), [VIEW]);
    }

    #[test]
    fn a_stopped_download_says_why_and_a_cancel_says_nothing() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        at(
            &mut d,
            1,
            Event::Detail {
                op: 1,
                detail: Detail { why: Some(Why::Network), can_resume: Some(true), ..Detail::default() },
            },
        );
        at(&mut d, 2, finished(1, false));
        assert_eq!(row_state(&d, 0), RowState::Failed(Why::Network));
        assert!(d.rows[0].can_resume);
        assert_eq!(d.note.as_ref().map(|n| n.code), Some("failed"));
        assert!(!d.take_dropped().contains(&1), "a stopped one stays, for a resume");
        let mut c = Downloads::default();
        ap(&mut c, start(1));
        at(&mut c, 1, Event::Detail { op: 1, detail: Detail { why: Some(Why::Cancelled), ..Detail::default() } });
        at(&mut c, 2, finished(1, false));
        assert_eq!(row_state(&c, 0), RowState::Failed(Why::Cancelled));
        assert_eq!(c.note, None, "the user knows");
    }

    #[test]
    fn a_resumed_failure_goes_on_the_same_row() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        at(&mut d, 1, finished(1, false));
        let row = d.rows[0].id;
        at(&mut d, 5, again(2));
        assert_eq!(d.rows.len(), 1, "one download, one row");
        assert_eq!((d.rows[0].id, d.rows[0].op, d.rows[0].state), (row, 2, RowState::Running));
        assert!(d.take_dropped().contains(&1), "the old operation is let go");
        at(&mut d, 6, detail(1, None, 5, 5));
        assert_eq!(d.rows[0].received, 0, "the old operation says nothing more");
        at(&mut d, 7, finished(2, true));
        assert_eq!(row_state(&d, 0), RowState::Done);
    }

    #[test]
    fn an_operation_that_was_let_go_changes_no_row() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start_on(2, VIEW, OTHER, false));
        assert_eq!(d.rows.len(), 2);
        at(&mut d, 1, finished(1, true));
        at(&mut d, 2, detail(1, Some(r"C:\dl\late.bin"), 1, 1));
        at(&mut d, 3, Event::Paused { op: 1 });
        assert_eq!((row_state(&d, 0), d.rows[0].name.as_str()), (RowState::Done, "a.bin"));
    }

    #[test]
    fn a_tab_is_kept_while_a_download_of_it_is_on_its_way() {
        let mut d = Downloads::default();
        let now = base();
        assert!(!d.has_live(VIEW, now));
        ap(&mut d, start(1));
        assert!(d.has_live(VIEW, now), "running");
        assert!(!d.has_live(VIEW + 1, now), "another tab's");
        ap(&mut d, Event::Paused { op: 1 });
        assert!(d.has_live(VIEW, now), "paused is on its way too");
        at(&mut d, 1, finished(1, false));
        assert!(!d.has_live(VIEW, now), "a failure is over: nothing to keep a webview for");
        ap(&mut d, start_on(2, VIEW, OTHER, false));
        at(&mut d, 2, finished(2, true));
        assert!(!d.has_live(VIEW, now));
    }

    #[test]
    fn a_held_file_without_a_flyout_does_not_keep_a_tab() {
        let held = |flyout: bool| {
            let mut d = Downloads::default();
            ap(&mut d, start(1));
            let detail = Detail {
                path: Some(PathBuf::from(r"C:\dl\a.dat")),
                received: Some(100),
                total: Some(100),
                flyout: Some(flyout),
                ..Detail::default()
            };
            ap(&mut d, Event::Detail { op: 1, detail });
            d
        };
        let (stuck, decide) = (held(false), held(true));
        let early = base() + STALL - Duration::from_millis(1);
        let late = base() + STALL;
        assert!(stuck.has_live(VIEW, early) && decide.has_live(VIEW, early), "not held yet: kept");
        assert!(!stuck.has_live(VIEW, late), "stuck: only a cancel is left, which needs the webview");
        assert!(decide.has_live(VIEW, late), "the decision is made in the flyout: kept");
    }

    #[test]
    fn at_most_four_webviews_are_parked_and_the_oldest_goes_first() {
        let mut order = ParkedOrder::default();
        for tab in 1..=4 {
            assert!(order.add(tab, MAX_PARKED).is_empty(), "{tab}");
        }
        assert_eq!(order.add(5, MAX_PARKED), [1], "the fifth takes the first out");
        assert_eq!(order.add(6, MAX_PARKED), [2]);
        assert_eq!(order.0, [3, 4, 5, 6]);
        // One that went by itself leaves room.
        assert!(order.remove(4) && !order.remove(4));
        assert!(order.add(7, MAX_PARKED).is_empty());
        assert_eq!(order.add(8, MAX_PARKED), [3]);
        assert_eq!(order.0, [5, 6, 7, 8]);
        // Parking one again counts it once, as the newest.
        assert!(order.add(5, MAX_PARKED).is_empty());
        assert_eq!(order.0, [6, 7, 8, 5]);
        // A smaller cap gives up several, oldest first.
        assert_eq!(order.add(9, 2), [6, 7, 8]);
        assert_eq!(order.0, [5, 9]);
    }

    #[test]
    fn a_parked_webview_goes_when_nothing_keeps_it() {
        let mut order = ParkedOrder::default();
        for tab in [3, 1, 2] {
            order.add(tab, MAX_PARKED);
        }
        assert_eq!(order.unkept(|t| t == 1), [3, 2], "the ones nothing keeps, oldest first");
        assert!(order.unkept(|_| true).is_empty());
        assert_eq!(order.unkept(|_| false), [3, 1, 2]);
    }

    #[test]
    fn a_closed_tab_leaves_its_running_downloads_not_followed() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start_on(2, 2, OTHER, false));
        at(&mut d, 1, finished(2, true));
        d.forget_view(VIEW);
        assert_eq!(row_state(&d, 0), RowState::NotFollowed);
        assert_eq!(row_state(&d, 1), RowState::Done, "an end that was seen stays");
        assert_eq!(running_at(&mut d, 1), 0, "nothing is running that nothing can follow");
        assert!(d.take_dropped().contains(&1));
        assert!(!d.rows[0].state.live() && d.remove(d.rows[0].id, false), "and it can be taken off the list");
    }

    #[test]
    fn a_row_that_cannot_be_cancelled_is_given_up_and_can_be_removed() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start_on(2, 2, OTHER, false));
        at(&mut d, 1, finished(2, true));
        let (live, done) = (d.rows[0].id, d.rows[1].id);
        assert!(!d.remove(live, false), "it is on its way: not removable");
        assert!(!d.lose(done), "one that is over has nothing to give up");
        assert!(d.lose(live));
        assert_eq!(row_state(&d, 0), RowState::NotFollowed);
        assert_eq!((d.rows[0].op, d.rows[0].can_resume), (0, false));
        assert!(d.take_dropped().contains(&1), "its operation is let go");
        assert_eq!(running_at(&mut d, 1), 0, "nothing counts it running");
        assert!(!d.lose(live), "once");
        assert!(d.remove(live, false), "and now it can be taken off the list");
    }

    #[test]
    fn only_a_row_that_is_over_leaves_the_list() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        ap(&mut d, start_on(2, VIEW, OTHER, false));
        let (running, other) = (d.rows[0].id, d.rows[1].id);
        assert!(!d.remove(running, false), "it is on its way");
        assert!(!d.remove(999, false), "no such row");
        at(&mut d, 1, finished(2, true));
        assert_eq!(d.clear_ended(false), 1);
        assert_eq!(d.rows.len(), 1);
        assert!(d.row(other).is_none() && d.row(running).is_some());
        assert_eq!(d.clear_ended(false), 0);
    }

    #[test]
    fn the_list_keeps_the_newest_hundred_and_ends_go_first() {
        let mut d = Downloads::default();
        for op in 1..=(MAX_ROWS as u64 + 20) {
            ap(&mut d, start_on(op, VIEW, &format!("http://127.0.0.1/{op}.bin"), false));
            ap(&mut d, finished(op, op % 2 == 0));
        }
        assert_eq!(d.rows.len(), MAX_ROWS);
        let ids: Vec<u64> = d.rows.iter().map(|r| r.id).collect();
        assert_eq!(ids.last().copied(), Some(MAX_ROWS as u64 + 20), "the newest is kept");
        assert!(d.slots.len() <= MAX_SLOTS);
    }

    #[test]
    fn a_running_row_goes_last_when_the_list_is_full() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        for op in 2..=(MAX_ROWS as u64 + 5) {
            ap(&mut d, start_on(op, VIEW, &format!("http://127.0.0.1/{op}.bin"), false));
            ap(&mut d, finished(op, true));
        }
        assert!(d.rows.iter().any(|r| r.op == 1 && r.state == RowState::Running), "the one on its way is still there");
    }

    #[test]
    fn a_ghost_that_stalled_goes_with_its_row() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        // Two quiet retries of the same download: the dead one among them stalls.
        at(&mut d, 10, again(2));
        at(&mut d, 11, again(3));
        let rows = d.rows.len();
        assert!(rows >= 2, "{rows}");
        at(&mut d, 60, finished(3, true));
        assert!(d.rows.iter().all(|r| r.state != RowState::Running || r.op == 3), "no running ghost row is left");
    }

    #[test]
    fn the_page_commands_are_closed_and_bounded() {
        assert_eq!(DlCmd::parse("dl-pause", Some("7")), Some(DlCmd::Pause(7)));
        assert_eq!(DlCmd::parse("dl-open", Some("0")), Some(DlCmd::Open(0)));
        assert_eq!(DlCmd::parse("dl-clear", None), Some(DlCmd::Clear));
        assert_eq!(DlCmd::parse("dl-flyout", None), Some(DlCmd::Flyout));
        for bad in [
            ("dl-pause", None),
            ("dl-pause", Some("")),
            ("dl-pause", Some("-1")),
            ("dl-pause", Some("+1")),
            ("dl-pause", Some("1.5")),
            ("dl-pause", Some("x")),
            ("dl-pause", Some("99999999999999999999999")),
            ("dl-clear", Some("1")),
            ("dl-flyout", Some("1")),
            ("dl-nope", Some("1")),
        ] {
            assert_eq!(DlCmd::parse(bad.0, bad.1), None, "{bad:?}");
        }
        for name in DlCmd::NAMES {
            assert!(
                DlCmd::parse(name, Some("1")).is_some() || DlCmd::parse(name, None).is_some(),
                "{name} parses with or without a number"
            );
        }
    }

    #[test]
    fn a_shell_failure_is_told_once_for_a_row_that_is_there() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        let id = d.rows[0].id;
        ap(&mut d, Event::Shell { row: id, what: Shell::Open, ok: true });
        assert_eq!(d.note, None);
        ap(&mut d, Event::Shell { row: id, what: Shell::Open, ok: false });
        assert_eq!(d.note.as_ref().map(|n| n.code), Some("open-failed"));
        ap(&mut d, Event::Shell { row: id, what: Shell::Folder, ok: false });
        assert_eq!(d.note.as_ref().map(|n| n.code), Some("folder-failed"));
        d.note = None;
        ap(&mut d, Event::Shell { row: 999, what: Shell::Open, ok: false });
        assert_eq!(d.note, None, "a row that is gone says nothing");
    }

    #[test]
    fn a_row_with_all_its_bytes_and_no_end_wakes_the_loop_to_be_held() {
        let mut d = Downloads::default();
        ap(&mut d, start(1));
        at(&mut d, 1, detail(1, Some(r"C:\dl\a.exe"), 100, 100));
        let t = base() + Duration::from_secs(1);
        assert_eq!(d.held_count(t), 0);
        // Held is the stall (30 s, the one cue there is): the wake-up is at it.
        assert_eq!(list::HELD_AFTER, STALL);
        assert_eq!(d.due(t), Some(base() + STALL));
        assert_eq!(d.held_count(t + STALL - Duration::from_millis(1)), 0);
        let later = t + STALL;
        assert_eq!(d.held_count(later), 1);
        assert_eq!(d.views(later, false)[0].state, "held");
    }

    const PRIVATE_VIEW: u64 = 9;

    /// One normal download (op 1) and one begun in a private window (op 2).
    fn one_of_each() -> Downloads {
        let mut d = Downloads::default();
        d.mark_private(PRIVATE_VIEW);
        ap(&mut d, start(1));
        ap(&mut d, start_on(2, PRIVATE_VIEW, "https://example.com/private.zip", false));
        d
    }

    #[test]
    fn a_private_download_is_in_the_private_list_only() {
        let d = one_of_each();
        let now = base();
        assert_eq!(d.views(now, false).len(), 1);
        assert_eq!(d.views(now, true).len(), 1);
        let (normal, private) = (d.rows[0].id, d.rows[1].id);
        assert!(d.row_in(normal, false).is_some() && d.row_in(normal, true).is_none());
        assert!(d.row_in(private, true).is_some() && d.row_in(private, false).is_none());
        assert_eq!((d.started, d.started_in(false), d.started_in(true)), (2, 1, 1));
    }

    #[test]
    fn each_kind_of_window_hears_of_its_own_downloads_running() {
        let mut d = one_of_each();
        let now = base();
        assert!(d.running_in(false, now) && d.running_in(true, now));
        ap(&mut d, finished(1, true));
        assert!(!d.running_in(false, now), "the normal download is over");
        assert!(d.running_in(true, now), "the private one goes on");
        ap(&mut d, finished(2, true));
        assert!(!d.running_in(true, now));
    }

    #[test]
    fn a_hidden_button_stays_while_a_download_of_its_kind_is_not_over() {
        let none = |_| false;
        let mut d = one_of_each();
        ap(&mut d, Event::Paused { op: 1 });
        assert!(d.unfinished_in(false, none), "paused");
        assert!(d.unfinished_in(true, none), "running");
        // Stalled: no longer counted as running, and still not over.
        running_at(&mut d, STALL.as_secs());
        assert!(!d.running_in(true, base() + STALL) && d.unfinished_in(true, none), "stalled");
        ap(&mut d, finished(1, true));
        assert!(!d.unfinished_in(false, none), "done");
        assert!(d.unfinished_in(true, none), "the private one is still on its way");
        ap(&mut d, finished(2, false));
        assert!(!d.unfinished_in(true, none), "a failed one is over");
    }

    #[test]
    fn a_hidden_button_stays_while_a_download_waits_for_its_path() {
        let mut d = Downloads::default();
        d.mark_private(PRIVATE_VIEW);
        d.asks.add(Question::new(5, PRIVATE_VIEW, None), |_| true);
        assert!(d.unfinished_in(true, |id| id == 5));
        assert!(!d.unfinished_in(false, |_| true), "not the normal windows'");
        assert!(!d.unfinished_in(true, |_| false), "one `native` no longer holds");
    }

    #[test]
    fn a_window_cannot_remove_or_clear_the_other_kinds_rows() {
        let mut d = one_of_each();
        ap(&mut d, finished(1, true));
        ap(&mut d, finished(2, true));
        let (normal, private) = (d.rows[0].id, d.rows[1].id);
        assert!(!d.remove(private, false), "a normal window cannot name a private row");
        assert!(!d.remove(normal, true), "nor a private window a normal one");
        assert_eq!(d.clear_ended(true), 1, "only the private row goes");
        assert!(d.row_in(normal, false).is_some() && d.row_in(private, true).is_none());
        assert_eq!(d.clear_ended(true), 0);
        assert_eq!(d.clear_ended(false), 1);
    }

    #[test]
    fn the_last_private_window_closing_takes_its_downloads_off_the_list() {
        let mut d = one_of_each();
        d.forget_view(PRIVATE_VIEW);
        d.forget_private();
        assert_eq!(d.views(base(), true).len(), 0);
        assert_eq!(d.views(base(), false).len(), 1, "the normal list is as it was");
        assert_eq!((d.started, d.started_in(true), d.started_in(false)), (1, 0, 1));
        assert!(d.take_dropped().contains(&2), "its operation is let go");
        // The next private window begins afresh: a view number is not private any more.
        ap(&mut d, start_on(3, PRIVATE_VIEW, "https://example.com/other.zip", false));
        assert!(!d.rows.last().is_some_and(|r| r.private));
    }

    #[test]
    fn a_status_line_is_told_to_the_kind_of_window_it_is_about() {
        let mut d = one_of_each();
        ap(&mut d, finished(2, true));
        let said = d.note.as_ref().expect("a private download finished");
        assert_eq!((said.code, said.private), ("done", true));
        d.clear_note(false);
        assert!(d.note.is_some(), "a normal window opening the page leaves a private line alone");
        ap(&mut d, finished(1, true));
        let said = d.note.as_ref().expect("a normal download finished");
        assert!(!said.private && said.name != "private.zip");
        d.clear_note(true);
        assert!(d.note.is_some(), "and a private window one of the normal list");
        d.clear_note(false);
        assert_eq!(d.note, None);
    }

    #[test]
    fn the_last_private_window_closing_forgets_a_private_status_line() {
        let mut d = one_of_each();
        ap(&mut d, finished(2, true));
        d.forget_view(PRIVATE_VIEW);
        d.forget_private();
        assert_eq!(d.note, None);
        ap(&mut d, finished(1, true));
        d.forget_private();
        assert!(d.note.is_some(), "a normal line stays");
    }
}
