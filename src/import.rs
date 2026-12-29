//! Bringing over bookmarks, history and extensions from Google Chrome,
//! Microsoft Edge or Brave, once, as Setup asked (`settings::Import`).
//!
//! - The profile is the one that browser used last. If which one is meant is
//!   unclear (`chromium::profile_dir`) at the first start, nothing is read, the
//!   user is told and the answer is removed. At a later start what still needs
//!   the profile is reported unread, and a list kept before is still installed.
//! - It starts once the start-up reconcile is over (`on_reconcile_done`, after
//!   first-run has had its turn), so start-up is not slowed; never without a
//!   data folder, where nothing would be kept.
//! - The other browser's files are read on their own thread ("xb-import"),
//!   which sends what it found back as `UserEvent::Import`. All of it is
//!   untrusted: the readers cap it, and bookmarks, history and the store each
//!   check it again at their own door.
//! - No extension is copied from the other browser: only ids are taken, and
//!   each is installed from the Chrome Web Store as Taser installs any
//!   (`webstore::install_from_store`, signature checked), without asking, as
//!   Setup's box was the question. One at a time, those Taser already has
//!   left out.
//! - Some are left turned off (`hold_for`), and that is said: one that asks
//!   for `proxy`, and a content blocker while another one is on. The
//!   Extensions page shows why until it is turned on.
//! - Each part's box in `settings.json` is cleared once that part is done: for
//!   bookmarks and history, once their file is known to be written. Closed
//!   halfway, or the file not written, the next start does the parts still
//!   ticked again: bookmarks and history skip addresses they have. A part that
//!   may go better later (a file in use or not written, the store not reached)
//!   stays ticked. A part still not done at start `MAX_TRIES` is given up, and
//!   that is said.
//! - The other browser's list of extensions is read once, before the rest, and
//!   kept at once. What is still to be installed is in `settings.json`
//!   (`Import::pending`) and taken off as it is installed, turned down or
//!   removed, so a later start never brings back what the user got rid of.
//! - Nothing is installed, and no bookmarks or history are taken, unless
//!   `settings.json` took what says so first (`set_import_then`): a count or a
//!   list that cannot be saved would let the same start over for ever, or undo
//!   a removal. The list is read even so, for a removal or a "no" to reach it
//!   in memory, and a later save.
//! - Clearing or deleting history reaches the import too: the copy of the
//!   other browser's file goes, and no later start brings history over.
//! - Passwords, cookies and sign-ins are never read.

mod chromium;
mod history_db;

use crate::app::{App, UserEvent};
use crate::bookmarks::Bookmark;
use crate::browsers::{self, Browser};
use crate::cws::Traits;
use crate::extensions::{Extensions, Held};
use crate::history::{self, Imported, Visit};
use crate::i18n;
use crate::page_tools;
use crate::quit::Waits;
use crate::settings::{Import, MAX_PENDING, PendingExtension};
use crate::webstore::{self, Failure, LastError};
use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Starts that may try an import before it is given up.
pub const MAX_TRIES: u8 = 3;
/// Extensions remembered as turned down or removed while Taser runs, at most.
const MAX_DECLINED: usize = 1000;
/// The names of failed extensions kept for the Extensions page, and how much
/// of each.
const PAGE_NAMES: (usize, usize) = (10, 60);
/// How long the result is on screen: longer than other notices, to be read.
const NOTICE_TIME: Duration = Duration::from_secs(10);
/// The folder in the data folder the other browser's history is copied to
/// while it is read.
const SCRATCH: &str = browsers::IMPORT_COPY;
/// Before a second copy of a history that did not read: a running browser can
/// write to it while it is being copied.
const AGAIN_AFTER: Duration = Duration::from_secs(2);
/// How long the reader waits to hear that this start was written down.
const SAVE_WAIT: Duration = Duration::from_secs(30);
/// How long quitting waits for the reader to stop and remove its copy, and
/// for a last write of `settings.json`.
const QUIT_WAIT: Duration = Duration::from_secs(3);
/// The self-test holds one read of history open, to clear while it runs.
#[cfg(feature = "selftest")]
static HOLD_HISTORY: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Bookmarks,
    History,
    Extensions,
}

impl Part {
    fn ticked(self, want: &Import) -> bool {
        match self {
            Part::Bookmarks => want.bookmarks,
            Part::History => want.history,
            Part::Extensions => want.extensions,
        }
    }

    /// Takes the part off; with none left the answer is removed.
    fn untick(self, want: &mut Import) {
        match self {
            Part::Bookmarks => want.bookmarks = false,
            Part::History => want.history = false,
            Part::Extensions => {
                want.extensions = false;
                want.pending = None;
            }
        }
        if !any_ticked(want) {
            *want = Import::default();
        }
    }

    fn label(self) -> &'static str {
        match self {
            Part::Bookmarks => i18n::t("import.part.bookmarks"),
            Part::History => i18n::t("import.part.history"),
            Part::Extensions => i18n::t("import.part.extensions"),
        }
    }
}

/// Why a part could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// May go better at a later start: a file in use.
    Busy,
    /// Not readable as it is.
    Bad,
    /// Stopped: history was cleared, or Taser is closing.
    Stopped,
}

/// What comes back to the event loop for the import.
#[derive(Debug)]
pub enum Event {
    /// Which of the browser's profiles is meant is unclear: nothing was read.
    NoProfile(Browser),
    /// This start could not be written down: nothing is taken in.
    NotSaved(Browser),
    /// The extension list, as soon as it is read.
    Listed(Vec<PendingExtension>),
    /// What was read.
    Parts(Parts),
    /// A start with no import has removed what was left of an earlier one.
    Tidied,
    /// Whether the bookmarks file took what was added.
    BookmarksKept(bool),
    /// Whether the history file took what was added.
    HistoryKept(bool),
    /// Whether `settings.json` took what is left to install, before `id` is.
    Saved { id: String, ok: bool },
}

/// What was read, per part asked for.
#[derive(Debug)]
pub struct Parts {
    from: Browser,
    bookmarks: Option<Result<Vec<Bookmark>, ReadError>>,
    history: Option<Result<Vec<Visit>, ReadError>>,
    extensions: Option<Result<Vec<PendingExtension>, ReadError>>,
}

/// What this start is doing about an import (not saved).
#[derive(Default)]
pub struct Session {
    started: bool,
    reader: Option<Reader>,
    run: Option<Run>,
    /// Turned down or removed in this run: not installed by the import.
    declined: HashSet<String>,
    notice: Notice,
}

/// The thread that reads the other browser's files.
struct Reader {
    /// Set to end the reading of history at once.
    stop: Arc<AtomicBool>,
    /// Disconnected once the thread has ended.
    done: mpsc::Receiver<()>,
}

/// An import whose files have been read, not yet all taken in.
struct Run {
    from: Browser,
    /// Bookmarks added, until their file is known to be written.
    bookmarks: Option<usize>,
    /// The history part, while it is open.
    history: Option<Taking>,
    /// The extensions part, while it is open.
    extensions: Option<Queue>,
    report: Report,
}

/// How far history is.
enum Taking {
    /// Read, waiting for Taser's own to be read.
    Read(Vec<Visit>),
    /// Added, waiting to hear that the file took it.
    Writing(Imported),
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<PendingExtension>,
    current: Option<(PendingExtension, Stage)>,
    /// One failed in a way a later start may not.
    later: bool,
}

/// How far the extension in hand is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Waiting to hear that `settings.json` took the list.
    Saving,
    Installing,
}

/// What the user is told at the end.
#[derive(Default)]
struct Report {
    bookmarks: usize,
    history: usize,
    extensions: usize,
    /// Of `extensions`, those left turned off (`hold_for`).
    held: usize,
    failed: Vec<PendingExtension>,
    unread: Vec<Part>,
    /// Taken in, but its file could not be written.
    unkept: Vec<Part>,
    /// History was cleared, so none of the other browser's was brought over.
    cleared: bool,
    /// History had no room for any of it.
    full: bool,
    /// `settings.json` could not be written, so installing stopped.
    unsaved: bool,
    /// Tried too often.
    given_up: bool,
    /// Those to be left off that would not turn off, by the name WebView2
    /// gave; each is in `failed` too.
    stuck: Vec<PendingExtension>,
    /// Something is kept for the next start.
    again: bool,
}

/// A line kept back while a private window is in front.
#[derive(Default)]
struct Notice(Option<String>);

impl Notice {
    /// The line to show now, if it can be.
    fn offer(&mut self, text: String, private: bool) -> Option<String> {
        self.0 = Some(text);
        self.take(private)
    }

    /// The line kept back, once a window that may show it is in front.
    fn take(&mut self, private: bool) -> Option<String> {
        if private { None } else { self.0.take() }
    }
}

impl Session {
    fn queue(&mut self) -> Option<&mut Queue> {
        self.run.as_mut()?.extensions.as_mut()
    }

    /// Leaves `id` out of what is queued and not being installed.
    fn drop_queued(&mut self, id: &str) {
        if let Some(queue) = self.queue() {
            queue.waiting.retain(|e| e.id() != id);
            queue.current.take_if(|(e, stage)| e.id() == id && *stage == Stage::Saving);
        }
    }

    /// The user said no to `id`, or removed it: this import does not install
    /// it, now or at a later start.
    ///
    /// Not said for a `Failure::Cancelled` result alone: a store question
    /// closed without an answer ends that way too (`on_refused`).
    fn decline(&mut self, want: &mut Import, id: &str) {
        if self.declined.len() < MAX_DECLINED {
            self.declined.insert(id.to_owned());
        }
        forget(want, id);
        self.drop_queued(id);
    }

    /// Whether the store install of `id` now under way is this import's.
    pub fn is_installing(&self, id: &str) -> bool {
        let queue = self.run.as_ref().and_then(|r| r.extensions.as_ref());
        queue.is_some_and(|q| matches!(&q.current, Some((e, Stage::Installing)) if e.id() == id))
    }

    /// A store install's result, ours or not. `held`: it was left turned off.
    fn install_result(&mut self, want: &mut Import, id: &str, result: &Result<String, Failure>, held: bool) {
        let ours =
            self.queue().and_then(|q| q.current.take_if(|(e, stage)| e.id() == id && *stage == Stage::Installing));
        if result.is_ok() {
            forget(want, id);
            self.drop_queued(id);
        }
        let (Some((ours, _)), Some(run)) = (ours, self.run.as_mut()) else { return };
        let Some(queue) = run.extensions.as_mut() else { return };
        match result {
            Ok(_) => {
                run.report.extensions = run.report.extensions.saturating_add(1);
                run.report.held = run.report.held.saturating_add(usize::from(held));
            }
            // Something else had the store's one place: asked again.
            Err(Failure::Busy) => queue.waiting.push_front(ours),
            // Ours asks nothing, so this is not a switch of tabs: dropped.
            Err(Failure::Cancelled) => forget(want, id),
            Err(f) => {
                if may_come_later(f) {
                    queue.later = true;
                } else {
                    forget(want, id);
                }
                run.report.failed.push(ours);
            }
        }
    }
}

/// Takes `id` off the list still to be installed.
fn forget(want: &mut Import, id: &str) {
    if let Some(pending) = &mut want.pending {
        pending.retain(|e| e.id() != id);
    }
}

// ------------------------------------------------------------ pure logic

/// Why an extension the import brings is left turned off, if it is: it can
/// change the proxy, or it is a content blocker while another one is on (two
/// at once may break sites).
pub fn hold_for(traits: Traits, blocker_on: bool) -> Option<Held> {
    if traits.proxy {
        return Some(Held::Proxy);
    }
    (traits.blocker && blocker_on).then_some(Held::Blocker)
}

/// `part` was not done, and may go better at a later start: it stays ticked
/// while a start is left, and after the last is given up, which is said.
fn keep_or_give_up(want: &mut Import, report: &mut Report, part: Part) {
    if !part.ticked(want) {
        return;
    }
    if want.tries < MAX_TRIES {
        report.again = true;
    } else {
        report.given_up = true;
        part.untick(want);
    }
}

/// The file of `part` took what was added, or did not: only what is on disk
/// is unticked.
fn settle(want: &mut Import, report: &mut Report, part: Part, ok: bool) {
    if ok {
        part.untick(want);
    } else if part.ticked(want) {
        report.unkept.push(part);
        keep_or_give_up(want, report, part);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Start {
    Nothing,
    /// Nothing left to do: the answer is removed.
    Forget,
    /// Tried too often: the user is told and the answer removed.
    GiveUp(Browser),
    /// Read these parts; the `Import` has this start counted.
    Read(Browser, Import),
}

fn start(want: &Import) -> Start {
    let Some(from) = want.from else { return Start::Nothing };
    if !any_ticked(want) {
        return Start::Forget;
    }
    if want.tries >= MAX_TRIES {
        return Start::GiveUp(from);
    }
    Start::Read(from, Import { tries: want.tries.saturating_add(1), ..want.clone() })
}

fn any_ticked(want: &Import) -> bool {
    want.bookmarks || want.history || want.extensions
}

/// The ids to install, each once, at most `MAX_PENDING`.
fn wanted(list: Vec<chromium::Extension>) -> Vec<PendingExtension> {
    let mut seen = HashSet::new();
    list.into_iter()
        .filter(|e| !crate::extensions::is_builtin(&e.id) && seen.insert(e.id.clone()))
        .filter_map(|e| PendingExtension::new(&e.id, &e.name))
        .take(MAX_PENDING)
        .collect()
}

/// Whether a later start might manage what failed. "Not in the store" (an
/// HTTP 204 or 404 answer) and a package refused will not change.
fn may_come_later(f: &Failure) -> bool {
    match f {
        Failure::Net(why) => !matches!(why.as_str(), "HTTP 204" | "HTTP 404"),
        Failure::NoView | Failure::Busy => true,
        Failure::Cancelled | Failure::BadId | Failure::Package(_) | Failure::Install(_) => false,
    }
}

/// The first `shown` names, each cut to `each` characters, and how many more.
fn names(failed: &[PendingExtension], (shown, each): (usize, usize)) -> String {
    let short = |name: &str| match name.char_indices().nth(each) {
        Some((cut, _)) => format!("{}…", name.get(..cut).unwrap_or(name).trim_end()),
        None => name.to_owned(),
    };
    let list = failed.iter().take(shown).map(|w| short(w.name())).collect::<Vec<_>>().join(", ");
    match failed.len().saturating_sub(shown) {
        0 => list,
        more => i18n::tf("import.more", &[("names", &list), ("n", &more.to_string())]),
    }
}

/// `line` around as many names as fit whole in `room` characters, then how
/// many more, which must not be cut off.
fn fitted(failed: &[PendingExtension], room: usize, line: impl Fn(&str) -> String) -> String {
    let (most, each) = PAGE_NAMES;
    let with = |shown| line(&names(failed, (shown, each)));
    (2..=most).rev().map(with).find(|text| text.chars().count() <= room).unwrap_or_else(|| with(1))
}

/// The names of what failed, for the Extensions page.
fn last_error(browser: &str, failed: &[PendingExtension], room: usize) -> String {
    fitted(failed, room, |names| i18n::tf("import.last-error", &[("browser", browser), ("names", names)]))
}

/// What is said of those to be left off that would not turn off, and so were
/// taken out: a removal may fail too.
fn stuck_line(stuck: &[PendingExtension]) -> String {
    let count = stuck.len() as u64;
    fitted(stuck, webstore::MAX_ERROR_TEXT, |names| i18n::plural("import.not-turned-off", count, &[("names", names)]))
}

/// The line to keep for the Extensions page, and whose it is. What would not
/// turn off comes first, as it may be running: a line too long to keep loses
/// names of the others, not that.
fn page_error<'a>(browser: &str, report: &'a Report) -> Option<(&'a str, String)> {
    let stuck = |id: &str| report.stuck.iter().any(|s| s.id() == id);
    let others: Vec<PendingExtension> = report.failed.iter().filter(|f| !stuck(f.id())).cloned().collect();
    let whose = report.stuck.last().or_else(|| report.failed.last())?.id();
    let warning = (!report.stuck.is_empty()).then(|| stuck_line(&report.stuck));
    let taken = warning.as_ref().map_or(0, |w| w.chars().count() + 1);
    let room = webstore::MAX_ERROR_TEXT.saturating_sub(taken);
    let rest = (!others.is_empty()).then(|| last_error(browser, &others, room));
    Some((whose, [warning, rest].into_iter().flatten().collect::<Vec<_>>().join(" ")))
}

/// Keeps `page_error` for the Extensions page.
fn keep_page_error(extensions: &mut Extensions, browser: &str, report: &Report) {
    if let Some((id, text)) = page_error(browser, report)
        && let Some(e) = LastError::new(id, &text, history::now_secs())
    {
        extensions.set_last_error(e);
    }
}

/// The result, as one line. A narrow window cuts its end off, so what did not
/// come over is said first, and names are left to the Extensions page.
fn message(report: &Report, browser: &str) -> String {
    let count = |n: usize| (n > 0).then_some(n as u64);
    let part_names = |parts: &[Part]| parts.iter().map(|p| p.label()).collect::<Vec<_>>().join(", ");
    let mut lines = Vec::new();
    if report.given_up {
        let starts = MAX_TRIES.to_string();
        lines.push(i18n::tf("import.gave-up", &[("browser", browser), ("n", &starts)]));
    }
    if report.unsaved {
        lines.push(i18n::tf("import.not-saved", &[("browser", browser)]));
    }
    if let Some(n) = count(report.failed.len()) {
        lines.push(i18n::plural("import.failed", n, &[]));
    }
    if let Some(n) = count(report.held) {
        lines.push(i18n::plural("import.held", n, &[]));
    }
    if report.cleared {
        lines.push(i18n::t("import.cleared").to_owned());
    }
    if report.full {
        lines.push(i18n::t("import.full").to_owned());
    }
    if !report.unread.is_empty() {
        lines.push(i18n::tf("import.unread", &[("parts", &part_names(&report.unread))]));
    }
    if !report.unkept.is_empty() {
        lines.push(i18n::tf("import.not-written", &[("parts", &part_names(&report.unkept))]));
    }
    if report.again {
        lines.push(i18n::t("import.retry").to_owned());
    }
    let done: Vec<String> = [
        count(report.bookmarks).map(|n| i18n::plural("import.bookmarks", n, &[])),
        count(report.history).map(|n| i18n::plural("import.history", n, &[])),
        count(report.extensions).map(|n| i18n::plural("import.extensions", n, &[])),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !done.is_empty() {
        lines.push(i18n::tf("import.done", &[("browser", browser), ("parts", &done.join(", "))]));
    }
    if lines.is_empty() {
        return i18n::tf("import.nothing", &[("browser", browser)]);
    }
    lines.join(" ")
}

// ------------------------------------------------------------ the reader

/// Reads the ticked parts from the browser's profile under `local`, the folder
/// browsers keep their data in (worker thread). A list of extensions read now
/// is handed to `early` before the slower parts are read.
fn read(
    from: Browser,
    want: &Import,
    local: Option<&Path>,
    scratch: &Path,
    stop: &AtomicBool,
    early: impl FnOnce(&[PendingExtension]),
) -> Event {
    // A list read before is what is left to install: the browser is not asked
    // again.
    let listed = want.pending.as_ref();
    let needed = want.bookmarks || want.history || (want.extensions && listed.is_none());
    // Without the browser's folder there is nothing to bring over.
    let profile = match local.map(|l| from.user_data(l)).filter(|data| needed && data.is_dir()) {
        None => Ok(None),
        Some(data) => match chromium::profile_dir(&data) {
            Some(dir) => Ok(Some(dir)),
            // At the first start nothing came over yet: said, and asked anew.
            None if want.tries <= 1 => return Event::NoProfile(from),
            // Later, what came over and what is left to install stand.
            None => Err(ReadError::Bad),
        },
    };
    let extensions = want.extensions.then(|| match listed {
        Some(kept) => Ok(kept.iter().filter(|e| !crate::extensions::is_builtin(e.id())).cloned().collect()),
        None => profile.clone().and_then(|p| p.map_or(Ok(Vec::new()), |p| extensions(&p))),
    });
    if let (None, Some(Ok(list))) = (listed, &extensions) {
        early(list);
    }
    Event::Parts(Parts {
        from,
        bookmarks: want.bookmarks.then(|| profile.clone().and_then(|p| p.map_or(Ok(Vec::new()), |p| bookmarks(&p)))),
        history: want.history.then(|| profile.and_then(|p| p.map_or(Ok(Vec::new()), |p| visits(&p, scratch, stop)))),
        extensions,
    })
}

fn bookmarks(profile: &Path) -> Result<Vec<Bookmark>, ReadError> {
    match chromium::bookmarks(profile) {
        Ok(items) => Ok(items),
        Err(chromium::Error::Missing) => Ok(Vec::new()),
        Err(chromium::Error::TooBig | chromium::Error::Bad) => Err(ReadError::Bad),
    }
}

fn extensions(profile: &Path) -> Result<Vec<PendingExtension>, ReadError> {
    match chromium::extensions(profile) {
        Ok(list) => Ok(wanted(list)),
        Err(chromium::Error::Missing) => Ok(Vec::new()),
        Err(chromium::Error::TooBig | chromium::Error::Bad) => Err(ReadError::Bad),
    }
}

/// Sleeps for `time`, unless `stop` is set first: false if it was.
fn pause(time: Duration, stop: &AtomicBool) -> bool {
    let until = Instant::now() + time;
    while Instant::now() < until && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }
    !stop.load(Ordering::Relaxed)
}

fn visits(profile: &Path, scratch: &Path, stop: &AtomicBool) -> Result<Vec<Visit>, ReadError> {
    // Made anew: whatever is in its place, a link above all, is not used.
    remove(scratch);
    std::fs::create_dir(scratch).map_err(|e| {
        log!("import: no folder to copy history to: {e}");
        ReadError::Busy
    })?;
    #[cfg(feature = "selftest")]
    if HOLD_HISTORY.swap(false, Ordering::Relaxed) {
        pause(Duration::from_secs(20), stop);
    }
    let mut got = history_db::read(profile, scratch, history::COMPACT_TO, stop);
    if got == Err(history_db::Error::Bad) && pause(AGAIN_AFTER, stop) {
        got = history_db::read(profile, scratch, history::COMPACT_TO, stop);
    }
    match got {
        Ok(rows) => {
            Ok(rows.into_iter().map(|r| Visit { u: r.url, t: r.title, ts: r.ts, k: history::VISIT_USER }).collect())
        }
        Err(history_db::Error::Missing) => Ok(Vec::new()),
        Err(history_db::Error::Locked) => Err(ReadError::Busy),
        Err(history_db::Error::Stopped) => Err(ReadError::Stopped),
        Err(history_db::Error::TooBig | history_db::Error::Bad) => Err(ReadError::Bad),
    }
}

/// Removes the copy folder: it holds history while it exists. A link in its
/// place is removed, never what it points to.
fn remove(scratch: &Path) {
    let gone = if crate::extensions::is_plain_folder(scratch) {
        std::fs::remove_dir_all(scratch)
    } else {
        std::fs::remove_dir(scratch)
    };
    match gone {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => log!("import: cannot delete {}: {e}", scratch.display()),
    }
}

// ------------------------------------------------------------- the app

/// The start-up reconcile is over (`extensions::on_event`).
pub fn on_reconcile_done(app: &mut App) {
    if std::mem::replace(&mut app.import.started, true) || !app.extensions.persists() {
        return;
    }
    let Some(dir) = crate::store::data_dir() else { return };
    let job = match start(&app.settings.value.import) {
        Start::Nothing => None,
        Start::Forget => {
            app.settings.set_import(Import::default());
            None
        }
        Start::GiveUp(from) => {
            // What was never installed is named on the Extensions page.
            let failed = app.settings.value.import.pending.clone().unwrap_or_default();
            app.settings.set_import(Import::default());
            tell(app, from, &Report { given_up: true, failed, ..Report::default() });
            None
        }
        Start::Read(from, want) => Some((from, want)),
    };
    spawn_reader(app, dir.join(SCRATCH), job);
}

/// Removes a copy a closed or crashed start left behind and, with a `job`,
/// reads the other browser's files, off the UI thread.
fn spawn_reader(app: &mut App, scratch: std::path::PathBuf, job: Option<(Browser, Import)>) {
    // Counted before reading, so a start that dies on it counts; nothing is
    // read until that is on disk.
    let job = job.map(|(from, want)| {
        let (saved, landed) = mpsc::channel();
        app.settings.set_import_then(want.clone(), move |ok| {
            let _ = saved.send(ok);
        });
        (from, want, landed)
    });
    let local = browsers::local_app_data();
    let proxy = app.proxy().clone();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let (alive, done) = mpsc::channel::<()>();
    let spawned = std::thread::Builder::new().name("xb-import".into()).spawn(move || {
        let _alive = alive;
        let send = |event| {
            let _ = proxy.send_event(UserEvent::Import(Box::new(event)));
        };
        remove(&scratch);
        let Some((from, want, landed)) = job else { return send(Event::Tidied) };
        let listed = |list: &[PendingExtension]| send(Event::Listed(list.to_vec()));
        let event = if landed.recv_timeout(SAVE_WAIT).unwrap_or(false) {
            read(from, &want, local.as_deref(), &scratch, &flag, listed)
        } else {
            // Only the list: a removal or a "no" from now on must reach it.
            if want.extensions && want.pending.is_none() {
                let only = Import { bookmarks: false, history: false, ..want };
                read(from, &only, local.as_deref(), &scratch, &flag, listed);
            }
            Event::NotSaved(from)
        };
        remove(&scratch);
        send(event);
    });
    match spawned {
        Ok(_) => app.import.reader = Some(Reader { stop, done }),
        Err(e) => log!("no import thread: {e}"),
    }
}

/// `UserEvent::Import`.
pub fn on_event(app: &mut App, event: Event) {
    // The reader's last word; `Listed` comes before it, the others from the
    // threads that write files.
    if matches!(event, Event::NoProfile(_) | Event::NotSaved(_) | Event::Parts(_) | Event::Tidied) {
        app.import.reader = None;
    }
    match event {
        Event::NoProfile(from) => {
            // Not tried again: choosing the browser in Setup asks anew.
            app.settings.set_import(Import::default());
            say(app, i18n::tf("import.no-profile", &[("browser", from.name())]));
        }
        Event::NotSaved(from) => say(app, i18n::tf("import.not-saved", &[("browser", from.name())])),
        Event::Listed(list) => on_listed(app, list),
        Event::Parts(parts) => on_parts(app, parts),
        Event::Tidied => {}
        Event::BookmarksKept(ok) => on_bookmarks_kept(app, ok),
        Event::HistoryKept(ok) => on_history_kept(app, ok),
        Event::Saved { id, ok } => on_saved(app, &id, ok),
    }
}

/// Keeps the list as soon as it is read: from then on a removal or a "no"
/// takes its extension off what is saved.
fn on_listed(app: &mut App, mut list: Vec<PendingExtension>) {
    let mut want = app.settings.value.import.clone();
    if !want.extensions || want.pending.is_some() {
        return;
    }
    // Those Taser has, or the user has turned down meanwhile.
    list.retain(|e| !has(app, e.id()) && !app.import.declined.contains(e.id()));
    want.pending = Some(list);
    app.settings.set_import(want);
}

/// Takes in what the reader found.
fn on_parts(app: &mut App, found: Parts) {
    let mut run = Run { from: found.from, bookmarks: None, history: None, extensions: None, report: Report::default() };
    match found.bookmarks {
        Some(Ok(items)) => {
            let proxy = app.proxy().clone();
            run.bookmarks = Some(app.bookmarks.import_then(items, move || {
                let proxy = proxy.clone();
                Box::new(move |ok| {
                    let _ = proxy.send_event(UserEvent::Import(Box::new(Event::BookmarksKept(ok))));
                })
            }));
            app.each_window(crate::overlay::refresh);
            crate::newtab::refresh(app);
        }
        Some(Err(e)) => unread(app, &mut run.report, Part::Bookmarks, e),
        None => {}
    }
    match found.history {
        Some(Ok(visits)) => run.history = Some(Taking::Read(visits)),
        Some(Err(ReadError::Stopped)) => {
            run.report.cleared = true;
            done(app, Part::History);
        }
        Some(Err(e)) => unread(app, &mut run.report, Part::History, e),
        None => {}
    }
    match found.extensions {
        Some(Ok(mut list)) => {
            // Those Taser has, or the user has turned down meanwhile.
            list.retain(|e| !has(app, e.id()) && !app.import.declined.contains(e.id()));
            let mut want = app.settings.value.import.clone();
            want.pending = Some(list.clone());
            app.settings.set_import(want);
            run.extensions = Some(Queue { waiting: list.into(), ..Queue::default() });
        }
        Some(Err(e)) => unread(app, &mut run.report, Part::Extensions, e),
        None => {}
    }
    app.import.run = Some(run);
    pump(app);
}

fn has(app: &App, id: &str) -> bool {
    app.extensions.has_record(id) || app.extensions.is_live(id)
}

/// Unticks a finished part.
fn done(app: &mut App, part: Part) {
    let mut want = app.settings.value.import.clone();
    part.untick(&mut want);
    app.settings.set_import(want);
}

fn unread(app: &mut App, report: &mut Report, part: Part, why: ReadError) {
    report.unread.push(part);
    let mut want = app.settings.value.import.clone();
    if why == ReadError::Busy {
        keep_or_give_up(&mut want, report, part);
    } else {
        part.untick(&mut want);
    }
    app.settings.set_import(want);
}

fn on_bookmarks_kept(app: &mut App, ok: bool) {
    if ok {
        app.bookmarks.import_kept();
    }
    let Some((run, added)) = app.import.run.as_mut().and_then(|r| r.bookmarks.take().map(|n| (r, n))) else {
        // A later save, after the first one failed: they are on disk now.
        if ok {
            done(app, Part::Bookmarks);
        }
        return;
    };
    if ok {
        run.report.bookmarks = added;
    }
    let mut want = app.settings.value.import.clone();
    settle(&mut want, &mut run.report, Part::Bookmarks, ok);
    app.settings.set_import(want);
    pump(app);
}

fn on_history_kept(app: &mut App, ok: bool) {
    let Some(run) = app.import.run.as_mut() else { return };
    let Some(Taking::Writing(imported)) = run.history.take_if(|h| matches!(h, Taking::Writing(_))) else { return };
    if ok {
        match imported {
            Imported::Added(n) => run.report.history = n,
            Imported::Cleared => run.report.cleared = true,
            Imported::Full => run.report.full = true,
        }
    }
    let mut want = app.settings.value.import.clone();
    settle(&mut want, &mut run.report, Part::History, ok);
    app.settings.set_import(want);
    pump(app);
}

/// Moves the import on: called when something it waits for may have happened
/// (history read, an extension event, a store job over, a webview made).
pub fn pump(app: &mut App) {
    let Some(mut run) = app.import.run.take() else { return };
    let next = advance(app, &mut run);
    if run.bookmarks.is_none() && run.history.is_none() && run.extensions.is_none() {
        return tell(app, run.from, &run.report);
    }
    app.import.run = Some(run);
    if let Some(id) = next {
        let proxy = app.proxy().clone();
        let want = app.settings.value.import.clone();
        app.settings.set_import_then(want, move |ok| {
            let _ = proxy.send_event(UserEvent::Import(Box::new(Event::Saved { id, ok })));
        });
    }
}

/// Takes in what can be taken now; the id to install next, if one is due.
fn advance(app: &mut App, run: &mut Run) -> Option<String> {
    match run.history.take() {
        Some(Taking::Read(visits)) => {
            let proxy = app.proxy().clone();
            let written = move |ok| {
                let _ = proxy.send_event(UserEvent::Import(Box::new(Event::HistoryKept(ok))));
            };
            match app.history.import(visits, written) {
                Ok(imported) => run.history = Some(Taking::Writing(imported)),
                // Taser's own file cannot be read: not held up for it.
                Err(_) if app.history.is_unreadable() => unread(app, &mut run.report, Part::History, ReadError::Busy),
                Err(visits) => run.history = Some(Taking::Read(visits)),
            }
        }
        other => run.history = other,
    }
    let queue = run.extensions.as_mut()?;
    if queue.current.is_some() {
        return None;
    }
    // Those Taser has already are left out.
    while let Some(next) = queue.waiting.pop_front() {
        if !has(app, next.id()) {
            queue.waiting.push_front(next);
            break;
        }
        let mut want = app.settings.value.import.clone();
        forget(&mut want, next.id());
        app.settings.set_import(want);
    }
    if queue.waiting.is_empty() {
        let later = queue.later;
        run.extensions = None;
        let mut want = app.settings.value.import.clone();
        if later && want.pending.as_ref().is_some_and(|p| !p.is_empty()) {
            keep_or_give_up(&mut want, &mut run.report, Part::Extensions);
        } else {
            Part::Extensions.untick(&mut want);
        }
        app.settings.set_import(want);
        return None;
    }
    if !webstore::idle(app) {
        return None;
    }
    let next = queue.waiting.pop_front()?;
    let id = next.id().to_owned();
    queue.current = Some((next, Stage::Saving));
    Some(id)
}

/// `settings.json` took the list, or did not: only then is `id` installed.
fn on_saved(app: &mut App, id: &str, ok: bool) {
    let Some(run) = app.import.run.as_mut() else { return };
    let Some(queue) = run.extensions.as_mut() else { return };
    match &mut queue.current {
        Some((e, stage)) if e.id() == id && *stage == Stage::Saving => {
            if ok {
                *stage = Stage::Installing;
                webstore::install_from_store(app, id, false);
            } else {
                run.report.unsaved = true;
                run.extensions = None;
                pump(app);
            }
        }
        // Turned down while it was being saved: on to the next.
        _ => pump(app),
    }
}

/// A store install's result (`webstore::on_installed`), ours or not.
pub fn on_install_result(app: &mut App, id: &str, result: &Result<String, Failure>) {
    let mut result = result.clone();
    let held = app.extensions.held(id).is_some();
    let ours = app.import.is_installing(id);
    // One to be left off that is still on did not turn off: it does not stay.
    if result.is_ok() && ours && app.extensions.is_held_but_on(id) {
        log!("extension {id} could not be turned off; removing it");
        let listed = app.extensions.list().into_iter().find(|l| l.id == id);
        let stuck = PendingExtension::new(id, listed.as_ref().map_or("", |l| &l.name));
        if let (Some(stuck), Some(run)) = (stuck, &mut app.import.run) {
            run.report.stuck.push(stuck);
        }
        crate::extensions::remove_quietly(app, id);
        result = Err(Failure::Install("it could not be turned off".into()));
    }
    let mut want = app.settings.value.import.clone();
    app.import.install_result(&mut want, id, &result, held);
    app.settings.set_import(want);
    // Kept at once, and again after each later result of the import: Taser
    // may close before the end, and a later failure writes its own error
    // over it.
    if ours
        && let Some(run) = &app.import.run
        && !run.report.stuck.is_empty()
    {
        keep_page_error(&mut app.extensions, run.from.name(), &run.report);
    }
}

/// The user said no to the store's question about `id` (`webstore::on_user_no`).
pub fn on_refused(app: &mut App, id: &str) {
    on_removed(app, id);
}

/// The user removed an extension (`extensions::remove`).
pub fn on_removed(app: &mut App, id: &str) {
    let mut want = app.settings.value.import.clone();
    app.import.decline(&mut want, id);
    app.settings.set_import(want);
}

/// The user cleared browsing history, whatever the range: the copy of the
/// other browser's goes, and history is not brought over after this.
pub fn on_history_cleared(app: &mut App) {
    match &app.import.reader {
        // The reader removes its copy as it stops.
        Some(reader) => reader.stop.store(true, Ordering::Relaxed),
        None => {
            if let Some(dir) = crate::store::data_dir() {
                remove(&dir.join(SCRATCH));
            }
        }
    }
    on_history_deleted(app);
}

/// The user deleted from history. This start's import leaves that out
/// (`History::import`); a later start would not know to, so there is none.
pub fn on_history_deleted(app: &mut App) {
    let mut want = app.settings.value.import.clone();
    // Before the first start of an import, there is nothing of it to give up.
    if want.history && (app.import.started || want.tries > 0) {
        Part::History.untick(&mut want);
    }
    // Saved again, though unchanged, if the last write did not land.
    app.settings.set_import(want);
}

/// Stops the reader and removes its copy before Taser ends.
pub fn on_quit(app: &mut App, waits: Waits) {
    if let Some(reader) = app.import.reader.take() {
        reader.stop.store(true, Ordering::Relaxed);
        // Comes back as soon as the thread ends.
        let _ = reader.done.recv_timeout(waits.cap(QUIT_WAIT));
    }
    if let Some(dir) = crate::store::data_dir() {
        remove(&dir.join(SCRATCH));
    }
    // A removal or a "no" the disk did not take gets one more try: this
    // writes only if the last write failed.
    app.settings.set_import(app.settings.value.import.clone());
    if !crate::store::flush(waits.cap(QUIT_WAIT)) {
        log!("import: settings not written at quit");
    }
}

/// Says what came over and what did not.
fn tell(app: &mut App, from: Browser, report: &Report) {
    let browser = from.name();
    // The line goes by; the Extensions page keeps the names.
    keep_page_error(&mut app.extensions, browser, report);
    say(app, message(report, browser));
}

fn say(app: &mut App, text: String) {
    let private = app.win().private;
    let now = app.import.notice.offer(text, private);
    show(app, now);
}

/// A window came to the front: a result kept back from a private one is shown.
pub fn on_window_focused(app: &mut App) {
    let private = app.win().private;
    let now = app.import.notice.take(private);
    show(app, now);
}

fn show(app: &mut App, text: Option<String>) {
    if let Some(text) = text {
        page_tools::say_for(app, &text, NOTICE_TIME);
    }
}

// ---------------------------------------------------------- self-test

/// Runs the import again, as the next start would.
#[cfg(feature = "selftest")]
pub fn run_again(app: &mut App) {
    app.import = Session::default();
    on_reconcile_done(app);
}

/// Whether this start's import is still reading or installing.
#[cfg(feature = "selftest")]
pub fn running(app: &App) -> bool {
    app.import.reader.is_some() || app.import.run.is_some()
}

/// Writes a `History` database for the self-test's made-up profile.
#[cfg(all(windows, feature = "selftest"))]
pub fn write_history(path: &Path, sql: &std::ffi::CStr) -> bool {
    history_db::write_fixture(path, sql).is_ok()
}

/// Holds the next read of history open until it is stopped (20 s at most).
#[cfg(feature = "selftest")]
pub fn hold_next_history_read() {
    HOLD_HISTORY.store(true, Ordering::Relaxed);
}

/// The folder the history is copied to, under the data folder.
#[cfg(feature = "selftest")]
pub const SCRATCH_FOLDER: &str = SCRATCH;

#[cfg(test)]
mod tests {
    use super::*;

    fn want(from: Option<Browser>, parts: bool, tries: u8) -> Import {
        Import { from, bookmarks: parts, history: parts, extensions: parts, tries, pending: None }
    }

    fn ext(id: &str, name: &str) -> chromium::Extension {
        chromium::Extension { id: id.into(), name: name.into() }
    }

    fn id(n: usize) -> String {
        let letter = |v: usize| char::from(b'a' + (v % 16) as u8);
        std::iter::repeat_n('a', 29).chain([letter(n / 256), letter(n / 16), letter(n)]).collect()
    }

    fn pending(n: usize, name: &str) -> PendingExtension {
        PendingExtension::new(&id(n), name).unwrap()
    }

    fn left(want: &Import) -> Vec<&str> {
        want.pending.iter().flatten().map(PendingExtension::id).collect()
    }

    /// An import with the first of `ns` being installed and the rest waiting.
    fn installing(ns: &[usize]) -> (Session, Import) {
        let list: Vec<_> = ns.iter().map(|&n| pending(n, "x")).collect();
        let mut waiting: VecDeque<_> = list.clone().into();
        let current = waiting.pop_front().map(|e| (e, Stage::Installing));
        let queue = Queue { waiting, current, later: false };
        let run = Run {
            from: Browser::Chrome,
            bookmarks: None,
            history: None,
            extensions: Some(queue),
            report: Report::default(),
        };
        let want = Import { pending: Some(list), ..want(Some(Browser::Chrome), true, 1) };
        (Session { run: Some(run), ..Session::default() }, want)
    }

    fn waiting(session: &mut Session) -> Vec<String> {
        session.queue().map_or_else(Vec::new, |q| q.waiting.iter().map(|e| e.id().to_owned()).collect())
    }

    fn scratch_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("taser-import-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn each_start_is_counted_and_the_third_is_the_last() {
        assert_eq!(start(&want(None, true, 0)), Start::Nothing);
        assert_eq!(start(&want(Some(Browser::Edge), false, 0)), Start::Forget);
        assert_eq!(start(&want(Some(Browser::Edge), true, MAX_TRIES)), Start::GiveUp(Browser::Edge));
        assert_eq!(start(&want(Some(Browser::Edge), true, u8::MAX)), Start::GiveUp(Browser::Edge));
        let last = want(Some(Browser::Edge), true, MAX_TRIES - 1);
        assert_eq!(start(&last), Start::Read(Browser::Edge, Import { tries: MAX_TRIES, ..last.clone() }));
    }

    #[test]
    fn only_sound_ids_are_installed_each_once() {
        let builtin = "mhjfbmdgcfjbbpaeojofohoefgiehjai";
        assert!(crate::extensions::is_builtin(builtin));
        let got = wanted(vec![
            ext("../../evil", "Path"),
            ext(builtin, "Built in"),
            ext(&id(1), "  One\u{202e} \n two "),
            ext(&id(1), "Again"),
            ext(&id(2), "\u{200b}"),
        ]);
        assert_eq!(got, [pending(1, "One two"), pending(2, &id(2))], "names are cleaned, the id stands for none");
        let many = (0..MAX_PENDING + 20).map(|n| ext(&id(n), "x")).collect();
        assert_eq!(wanted(many).len(), MAX_PENDING);
    }

    #[test]
    fn only_what_may_change_is_kept_for_the_next_start() {
        assert!(may_come_later(&Failure::Net("connection reset".into())));
        assert!(may_come_later(&Failure::NoView));
        assert!(!may_come_later(&Failure::Net("HTTP 204".into())));
        assert!(!may_come_later(&Failure::Net("HTTP 404".into())));
        assert!(!may_come_later(&Failure::Package("signature".into())));
        assert!(!may_come_later(&Failure::Install("manifest".into())));
    }

    #[test]
    fn a_result_takes_an_extension_off_the_list_unless_it_may_come_later() {
        let results: [(Result<String, Failure>, bool); 4] = [
            (Ok("1.0".into()), false),
            // Ours asks nothing: not waited for again.
            (Err(Failure::Cancelled), false),
            (Err(Failure::Package("signature".into())), false),
            (Err(Failure::Net("connection reset".into())), true),
        ];
        for (result, kept) in results {
            let (mut session, mut want) = installing(&[1, 2]);
            session.install_result(&mut want, &id(1), &result, false);
            let expected: Vec<String> = if kept { vec![id(1), id(2)] } else { vec![id(2)] };
            assert_eq!(left(&want), expected, "{result:?}");
            assert_eq!(waiting(&mut session), [id(2)], "{result:?}");
            assert!(session.queue().unwrap().current.is_none(), "{result:?}");
        }
        // The store was busy: asked again, still on the list.
        let (mut session, mut want) = installing(&[1, 2]);
        session.install_result(&mut want, &id(1), &Err(Failure::Busy), false);
        assert_eq!(left(&want), [id(1), id(2)]);
        assert_eq!(waiting(&mut session), [id(1), id(2)]);
        // Installed by someone else meanwhile.
        let (mut session, mut want) = installing(&[1, 2]);
        session.install_result(&mut want, &id(2), &Ok("1.0".into()), false);
        assert_eq!(left(&want), [id(1)]);
        assert_eq!(waiting(&mut session), Vec::<String>::new());
        assert!(session.queue().unwrap().current.is_some(), "ours goes on");
    }

    #[test]
    fn the_proxy_and_a_second_blocker_are_held() {
        let traits = |proxy, blocker| Traits { proxy, blocker };
        for blocker_on in [false, true] {
            assert_eq!(hold_for(traits(false, false), blocker_on), None);
            assert_eq!(hold_for(traits(true, false), blocker_on), Some(Held::Proxy));
            assert_eq!(hold_for(traits(true, true), blocker_on), Some(Held::Proxy));
        }
        // A blocker alone is the user's blocker.
        assert_eq!(hold_for(traits(false, true), false), None);
        assert_eq!(hold_for(traits(false, true), true), Some(Held::Blocker));
    }

    #[test]
    fn a_held_one_is_installed_and_counted_as_held() {
        let (mut session, mut want) = installing(&[1, 2]);
        assert!(session.is_installing(&id(1)) && !session.is_installing(&id(2)));
        session.install_result(&mut want, &id(1), &Ok("1.0".into()), true);
        assert!(!session.is_installing(&id(1)));
        assert_eq!(left(&want), [id(2)]);
        let report = &session.run.as_ref().unwrap().report;
        assert_eq!((report.extensions, report.held), (1, 1));
        let line = message(report, "Brave");
        assert!(line.starts_with("1 extension left turned off (see Extensions)."), "{line}");
        assert!(line.ends_with("Imported from Brave: 1 extension."), "{line}");
    }

    const STUCK_VPN: &str =
        "Vpn could not be turned off, so Taser tried to remove it. If it is still listed, turn it off.";

    #[test]
    fn what_would_not_turn_off_is_said_before_what_else_failed() {
        let report = |failed, stuck| Report { failed, stuck, ..Report::default() };
        let line = |r: &Report| page_error("Brave", r).map(|(whose, text)| (whose.to_owned(), text));
        let (ads, vpn, late) = (pending(1, "Ads"), pending(2, "Vpn"), pending(3, "Late"));
        assert_eq!(line(&Report::default()), None, "nothing failed");
        assert_eq!(
            line(&report(vec![ads.clone()], vec![])),
            Some((id(1), "Not brought over from Brave: Ads.".to_owned()))
        );
        // The stuck one is named once, in its own words.
        assert_eq!(line(&report(vec![vpn.clone()], vec![vpn.clone()])), Some((id(2), STUCK_VPN.to_owned())));
        // One failed before it, or after it: both are kept, the warning first.
        for (failed, other) in [(vec![ads, vpn.clone()], "Ads"), (vec![vpn.clone(), late], "Late")] {
            let want = format!("{STUCK_VPN} Not brought over from Brave: {other}.");
            assert_eq!(line(&report(failed, vec![vpn.clone()])), Some((id(2), want)));
        }
    }

    #[test]
    fn a_long_line_loses_names_and_not_the_warning() {
        let long = |n| pending(n, &format!("E{n} {}", "é".repeat(60)));
        let kept = |report: &Report| {
            let (whose, text) = page_error("Microsoft Edge", report).unwrap();
            LastError::new(whose, &text, 0).unwrap().message
        };
        // Many others: the warning is whole, and so is their count.
        let vpn = pending(0, "Vpn");
        let failed = std::iter::once(vpn.clone()).chain((1..40).map(long)).collect();
        let line = kept(&Report { failed, stuck: vec![vpn], ..Report::default() });
        assert!(line.starts_with(STUCK_VPN) && line.ends_with("more."), "{line}");
        // Many stuck: their names are cut down, not the advice.
        let stuck: Vec<_> = (0..40).map(long).collect();
        let line = kept(&Report { failed: stuck.clone(), stuck, ..Report::default() });
        assert!(line.ends_with("Turn off any still listed."), "{line}");
    }

    #[test]
    fn a_no_is_kept_to_wherever_the_extension_is() {
        // While it waits: from the queue and from the list.
        let (mut session, mut want) = installing(&[1, 2, 3]);
        session.decline(&mut want, &id(2));
        assert_eq!(left(&want), [id(1), id(3)]);
        assert_eq!(waiting(&mut session), [id(3)]);
        // Before the list was read: it is remembered until it is.
        let mut session = Session::default();
        let mut want = want_listless();
        session.decline(&mut want, &id(4));
        assert!(session.declined.contains(&id(4)));
        // While it is being written down, before its install is asked for.
        let (mut session, mut want) = installing(&[1, 2]);
        session.queue().unwrap().current.as_mut().unwrap().1 = Stage::Saving;
        session.decline(&mut want, &id(1));
        assert!(session.queue().unwrap().current.is_none());
        assert_eq!(left(&want), [id(2)]);
    }

    #[test]
    fn a_store_job_left_behind_by_a_switch_of_tabs_is_not_a_no() {
        // The user's own install of one still waiting ends `Cancelled`.
        let (mut session, mut want) = installing(&[1, 2]);
        session.install_result(&mut want, &id(2), &Err(Failure::Cancelled), false);
        assert_eq!(left(&want), [id(1), id(2)]);
        assert_eq!(waiting(&mut session), [id(2)]);
        assert!(session.declined.is_empty());
    }

    #[test]
    fn a_part_is_unticked_only_once_its_file_holds_it() {
        let mut report = Report::default();
        let mut wanted = want(Some(Browser::Chrome), true, 1);
        settle(&mut wanted, &mut report, Part::History, false);
        assert!(wanted.history && report.again && !report.given_up);
        assert_eq!(report.unkept, [Part::History]);
        settle(&mut wanted, &mut report, Part::Bookmarks, true);
        assert!(!wanted.bookmarks && wanted.history);
        // Nothing to keep or say once the user's clear has unticked it.
        let mut report = Report::default();
        settle(&mut wanted, &mut report, Part::Bookmarks, false);
        assert!(report.unkept.is_empty() && !report.again);
    }

    #[test]
    fn the_last_start_that_fails_says_the_part_is_given_up() {
        let mut report = Report::default();
        let mut wanted = want(Some(Browser::Edge), true, MAX_TRIES);
        settle(&mut wanted, &mut report, Part::History, false);
        keep_or_give_up(&mut wanted, &mut report, Part::Extensions);
        assert!(report.given_up && !report.again);
        assert!(!wanted.history && !wanted.extensions && wanted.bookmarks);
        let line = message(&report, "Microsoft Edge");
        assert!(line.starts_with("Gave up importing from Microsoft Edge after 3 starts"), "{line}");
        assert!(line.contains("Could not be saved: history."), "{line}");
    }

    fn want_listless() -> Import {
        want(Some(Browser::Chrome), true, 1)
    }

    #[test]
    fn what_did_not_come_over_is_said_first() {
        assert_eq!(message(&Report::default(), "Brave"), "Nothing new to import from Brave.");
        let failed = (0..5).map(|n| pending(n, &format!("E{n}"))).collect();
        let report = Report { bookmarks: 1, history: 2, failed, unread: vec![Part::History], ..Report::default() };
        let line = message(&report, "Google Chrome");
        assert!(line.starts_with("5 extensions not installed (see Extensions)."), "{line}");
        assert!(line.ends_with("Imported from Google Chrome: 1 bookmark, 2 history entries."), "{line}");
        assert!(!line.contains("E0"), "names are left to the Extensions page: {line}");
        for (report, starts) in [
            (Report { full: true, ..Report::default() }, "History is full"),
            (Report { cleared: true, ..Report::default() }, "History not imported"),
            (Report { given_up: true, ..Report::default() }, "Gave up importing from Brave after 3 starts"),
            (Report { unsaved: true, ..Report::default() }, "Settings could not be saved"),
        ] {
            let line = message(&report, "Brave");
            assert!(line.starts_with(starts) && !line.contains("Nothing new"), "{line}");
        }
    }

    #[test]
    fn the_count_of_the_others_is_never_cut_off() {
        let failed: Vec<_> = (0..40).map(|n| pending(n, &format!("E{n} {}", "x".repeat(60)))).collect();
        let text = last_error("Microsoft Edge", &failed, webstore::MAX_ERROR_TEXT);
        let kept = LastError::new(&id(0), &text, 0).unwrap();
        assert_eq!(kept.message, text, "kept whole");
        assert!(text.contains("E0 ") && text.ends_with(" more."), "{text}");
    }

    #[test]
    fn a_result_waits_out_a_private_window() {
        let mut notice = Notice::default();
        assert_eq!(notice.offer("done".into(), true), None);
        assert_eq!(notice.take(true), None);
        assert_eq!(notice.take(false).as_deref(), Some("done"));
        assert_eq!(notice.take(false), None, "shown once");
        assert_eq!(notice.offer("now".into(), false).as_deref(), Some("now"));
    }

    #[test]
    fn a_missing_browser_is_nothing_to_bring_not_an_error() {
        let dir = std::env::temp_dir().join(format!("taser-import-none-{}", std::process::id()));
        let ticked = want(Some(Browser::Chrome), true, 1);
        for local in [None, Some(dir.join("nowhere"))] {
            let stop = AtomicBool::new(false);
            let Event::Parts(found) =
                read(Browser::Chrome, &ticked, local.as_deref(), &dir.join(SCRATCH), &stop, |_| {})
            else {
                panic!("no browser is not an unclear profile")
            };
            assert_eq!(found.bookmarks.map(|r| r.map(|v| v.len())), Some(Ok(0)));
            assert_eq!(found.history.map(|r| r.map(|v| v.len())), Some(Ok(0)));
            assert_eq!(found.extensions.map(|r| r.map(|v| v.len())), Some(Ok(0)));
        }
        remove(&dir);
    }

    #[test]
    fn an_unclear_profile_is_not_guessed() {
        let local = scratch_dir("unclear");
        let data = Browser::Chrome.user_data(&local);
        for profile in ["Default", "Profile 1"] {
            std::fs::create_dir_all(data.join(profile)).unwrap();
        }
        let stop = AtomicBool::new(false);
        let ticked = want(Some(Browser::Chrome), true, 1);
        let found = read(Browser::Chrome, &ticked, Some(&local), &local.join(SCRATCH), &stop, |_| {});
        assert!(matches!(found, Event::NoProfile(Browser::Chrome)), "{found:?}");
        // At a later start what is left to install stands.
        let later = Import { pending: Some(vec![pending(1, "One")]), tries: 2, ..ticked.clone() };
        let found = read(Browser::Chrome, &later, Some(&local), &local.join(SCRATCH), &stop, |_| {});
        let Event::Parts(found) = found else { panic!("{found:?}") };
        assert_eq!(found.bookmarks.map(|r| r.map(|v| v.len())), Some(Err(ReadError::Bad)));
        assert_eq!(found.history.map(|r| r.map(|v| v.len())), Some(Err(ReadError::Bad)));
        assert_eq!(found.extensions.map(|r| r.map(|v| v.len())), Some(Ok(1)));
        // With only a list read before left to do, no profile is needed.
        let listed =
            Import { bookmarks: false, history: false, pending: Some(vec![pending(1, "One")]), ..ticked.clone() };
        let found = read(Browser::Chrome, &listed, Some(&local), &local.join(SCRATCH), &stop, |_| {});
        assert!(matches!(found, Event::Parts(_)), "{found:?}");
        remove(&local);
    }

    #[test]
    fn a_later_start_installs_from_the_list_it_kept_not_the_browsers() {
        let local = scratch_dir("listed");
        let profile = Browser::Chrome.user_data(&local).join("Default");
        std::fs::create_dir_all(&profile).unwrap();
        let entry = r#"{"location":1,"from_webstore":true,"manifest":{"name":"n"}}"#;
        let prefs = format!(r#"{{"extensions":{{"settings":{{"{}":{entry},"{}":{entry}}}}}}}"#, id(1), id(2));
        std::fs::write(profile.join("Secure Preferences"), prefs).unwrap();
        let stop = AtomicBool::new(false);
        let ids = |want: &Import| {
            let mut early = None;
            let found = read(Browser::Chrome, want, Some(&local), &local.join(SCRATCH), &stop, |list| {
                early = Some(list.len());
            });
            let Event::Parts(found) = found else { panic!("one profile is not unclear") };
            let got: Vec<_> = found.extensions.unwrap().unwrap().iter().map(|e| e.id().to_owned()).collect();
            // Only a list read now is handed over early.
            assert_eq!(early, want.pending.is_none().then_some(got.len()));
            got
        };
        let first = Import { bookmarks: false, history: false, ..want(Some(Browser::Chrome), true, 1) };
        assert_eq!(ids(&first), [id(1), id(2)]);
        // One of the two was installed and then removed by the user.
        let later = Import { pending: Some(vec![pending(2, "n")]), ..first.clone() };
        assert_eq!(ids(&later), [id(2)]);
        let none = Import { pending: Some(Vec::new()), ..first };
        assert_eq!(ids(&none), Vec::<String>::new());
        remove(&local);
    }

    #[cfg(windows)]
    #[test]
    fn a_link_in_the_place_of_the_copy_folder_is_removed_not_used() {
        let dir = scratch_dir("link");
        let (outside, scratch, profile) = (dir.join("outside"), dir.join(SCRATCH), dir.join("profile"));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(outside.join("keep.txt"), "mine").unwrap();
        let link = || {
            let made = std::process::Command::new("cmd")
                .arg("/C")
                .arg("mklink")
                .arg("/J")
                .arg(&scratch)
                .arg(&outside)
                .output()
                .unwrap();
            assert!(made.status.success(), "{made:?}");
        };
        link();
        let got = visits(&profile, &scratch, &AtomicBool::new(false));
        assert_eq!(got.map(|v| v.len()), Ok(0), "no History file");
        assert!(crate::extensions::is_plain_folder(&scratch), "made anew");
        remove(&scratch);
        link();
        remove(&scratch);
        assert!(!scratch.exists());
        assert!(outside.join("keep.txt").exists(), "what the link pointed to is left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stopping_cuts_the_wait_for_a_second_try_short() {
        let began = Instant::now();
        assert!(!pause(Duration::from_secs(60), &AtomicBool::new(true)));
        assert!(began.elapsed() < Duration::from_secs(30));
        assert!(pause(Duration::from_millis(1), &AtomicBool::new(false)));
    }
}
