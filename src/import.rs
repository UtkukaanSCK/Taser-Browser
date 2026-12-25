//! Bringing over bookmarks, history and extensions from Google Chrome,
//! Microsoft Edge or Brave, once, as Setup asked (`settings::Import`).
//!
//! - The profile is the one that browser used last. If which one is meant is
//!   unclear (`chromium::profile_dir`), nothing is read, the user is told and
//!   the answer is removed.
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
//! - Each part's box in `settings.json` is cleared once that part is done.
//!   Closed halfway, the next start does the parts still ticked again:
//!   bookmarks and history skip addresses they have, extensions those
//!   installed. A part that may go better later (the history file in use, the
//!   store not reached) stays ticked. After `MAX_TRIES` starts it gives up.
//! - Passwords, cookies and sign-ins are never read.

mod chromium;
mod history_db;

use crate::app::{App, UserEvent};
use crate::bookmarks::Bookmark;
use crate::browsers::{self, Browser};
use crate::history::{self, Visit};
use crate::i18n;
use crate::page_tools;
use crate::settings::Import;
use crate::webstore::{self, Failure, LastError};
use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::time::Duration;

/// Starts that may try an import before it is given up.
pub const MAX_TRIES: u8 = 3;
/// Extensions installed from another browser's list, at most.
const MAX_EXTENSIONS: usize = 100;
/// Failed extensions the notice line names, and how much of each name.
const NOTICE_NAMES: (usize, usize) = (3, 30);
/// The same for the line kept for the Extensions page.
const PAGE_NAMES: (usize, usize) = (10, 60);
/// How long the result is on screen: longer than other notices, to be read.
const NOTICE_TIME: Duration = Duration::from_secs(10);
/// The folder in the data folder the other browser's history is copied to
/// while it is read.
const SCRATCH: &str = "import-tmp";
/// Before a second copy of a history that did not read: a running browser can
/// write to it while it is being copied.
const AGAIN_AFTER: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Bookmarks,
    History,
    Extensions,
}

impl Part {
    fn untick(self, want: &mut Import) {
        match self {
            Part::Bookmarks => want.bookmarks = false,
            Part::History => want.history = false,
            Part::Extensions => want.extensions = false,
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
}

/// An extension to install: its id, checked, and a name fit to show.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Wanted {
    id: String,
    name: String,
}

/// What the reader came back with.
#[derive(Debug)]
pub enum Found {
    /// Which of the browser's profiles is meant is unclear: nothing was read.
    NoProfile(Browser),
    Parts(Parts),
}

/// What was read, per part asked for.
#[derive(Debug)]
pub struct Parts {
    from: Browser,
    bookmarks: Option<Result<Vec<Bookmark>, ReadError>>,
    history: Option<Result<Vec<Visit>, ReadError>>,
    extensions: Option<Result<Vec<Wanted>, ReadError>>,
}

/// What this start is doing about an import (not saved).
#[derive(Default)]
pub struct Session {
    started: bool,
    run: Option<Run>,
}

/// An import whose files have been read, not yet all taken in.
struct Run {
    from: Browser,
    /// History waiting for Taser's own to be read.
    history: Option<Vec<Visit>>,
    /// The extensions part, while it is open.
    extensions: Option<Queue>,
    report: Report,
}

struct Queue {
    waiting: VecDeque<Wanted>,
    installing: Option<Wanted>,
    /// One failed in a way a later start may not.
    later: bool,
}

/// What the user is told at the end.
#[derive(Default)]
struct Report {
    bookmarks: usize,
    history: usize,
    extensions: usize,
    failed: Vec<Wanted>,
    unread: Vec<Part>,
    /// Something is kept for the next start.
    again: bool,
}

// ------------------------------------------------------------ pure logic

#[derive(Debug, PartialEq, Eq)]
enum Start {
    Nothing,
    /// Nothing left to do, or tried too often: the answer is removed.
    Forget,
    /// Read these parts; the `Import` has this start counted.
    Read(Browser, Import),
}

fn start(want: Import) -> Start {
    let Some(from) = want.from else { return Start::Nothing };
    if !any_ticked(want) || want.tries >= MAX_TRIES {
        return Start::Forget;
    }
    Start::Read(from, Import { tries: want.tries.saturating_add(1), ..want })
}

fn any_ticked(want: Import) -> bool {
    want.bookmarks || want.history || want.extensions
}

/// The ids to install, each once, at most `MAX_EXTENSIONS`.
fn wanted(list: Vec<chromium::Extension>) -> Vec<Wanted> {
    let mut seen = HashSet::new();
    list.into_iter()
        .filter(|e| {
            crate::crx::is_extension_id(&e.id) && !crate::extensions::is_builtin(&e.id) && seen.insert(e.id.clone())
        })
        .take(MAX_EXTENSIONS)
        .map(|e| {
            let name = webstore::clean_name(&e.name);
            let name = if name.is_empty() { e.id.clone() } else { name };
            Wanted { id: e.id, name }
        })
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
fn names(failed: &[Wanted], (shown, each): (usize, usize)) -> String {
    let short = |name: &str| match name.char_indices().nth(each) {
        Some((cut, _)) => format!("{}…", name.get(..cut).unwrap_or(name).trim_end()),
        None => name.to_owned(),
    };
    let list = failed.iter().take(shown).map(|w| short(&w.name)).collect::<Vec<_>>().join(", ");
    match failed.len().saturating_sub(shown) {
        0 => list,
        more => i18n::tf("import.more", &[("names", &list), ("n", &more.to_string())]),
    }
}

/// The result, as one line.
fn message(report: &Report, browser: &str) -> String {
    let count = |n: usize| (n > 0).then_some(n as u64);
    let done: Vec<String> = [
        count(report.bookmarks).map(|n| i18n::plural("import.bookmarks", n, &[])),
        count(report.history).map(|n| i18n::plural("import.history", n, &[])),
        count(report.extensions).map(|n| i18n::plural("import.extensions", n, &[])),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut lines = Vec::new();
    if !done.is_empty() {
        lines.push(i18n::tf("import.done", &[("browser", browser), ("parts", &done.join(", "))]));
    }
    if !report.failed.is_empty() {
        lines.push(i18n::tf("import.failed", &[("names", &names(&report.failed, NOTICE_NAMES))]));
    }
    if !report.unread.is_empty() {
        let parts = report.unread.iter().map(|p| p.label()).collect::<Vec<_>>().join(", ");
        lines.push(i18n::tf("import.unread", &[("parts", &parts)]));
    }
    if report.again {
        lines.push(i18n::t("import.retry").to_owned());
    }
    if lines.is_empty() {
        return i18n::tf("import.nothing", &[("browser", browser)]);
    }
    lines.join(" ")
}

// ------------------------------------------------------------ the reader

/// Reads the ticked parts from the browser's profile under `local`, the folder
/// browsers keep their data in (worker thread).
fn read(from: Browser, want: Import, local: Option<&Path>, scratch: &Path) -> Found {
    // Without the browser's folder there is nothing to bring over.
    let profile = match local.map(|l| from.user_data(l)).filter(|data| data.is_dir()) {
        None => None,
        Some(data) => match chromium::profile_dir(&data) {
            Some(dir) => Some(dir),
            None => return Found::NoProfile(from),
        },
    };
    let profile = profile.as_deref();
    Found::Parts(Parts {
        from,
        bookmarks: want.bookmarks.then(|| profile.map_or(Ok(Vec::new()), bookmarks)),
        history: want.history.then(|| profile.map_or(Ok(Vec::new()), |p| visits(p, scratch))),
        extensions: want.extensions.then(|| profile.map_or(Ok(Vec::new()), extensions)),
    })
}

fn bookmarks(profile: &Path) -> Result<Vec<Bookmark>, ReadError> {
    match chromium::bookmarks(profile) {
        Ok(items) => Ok(items),
        Err(chromium::Error::Missing) => Ok(Vec::new()),
        Err(chromium::Error::TooBig | chromium::Error::Bad) => Err(ReadError::Bad),
    }
}

fn extensions(profile: &Path) -> Result<Vec<Wanted>, ReadError> {
    match chromium::extensions(profile) {
        Ok(list) => Ok(wanted(list)),
        Err(chromium::Error::Missing) => Ok(Vec::new()),
        Err(chromium::Error::TooBig | chromium::Error::Bad) => Err(ReadError::Bad),
    }
}

fn visits(profile: &Path, scratch: &Path) -> Result<Vec<Visit>, ReadError> {
    std::fs::create_dir_all(scratch).map_err(|e| {
        log!("import: no folder to copy history to: {e}");
        ReadError::Busy
    })?;
    let mut got = history_db::read(profile, scratch, history::COMPACT_TO);
    if got == Err(history_db::Error::Bad) {
        std::thread::sleep(AGAIN_AFTER);
        got = history_db::read(profile, scratch, history::COMPACT_TO);
    }
    match got {
        Ok(rows) => {
            Ok(rows.into_iter().map(|r| Visit { u: r.url, t: r.title, ts: r.ts, k: history::VISIT_USER }).collect())
        }
        Err(history_db::Error::Missing) => Ok(Vec::new()),
        Err(history_db::Error::Locked) => Err(ReadError::Busy),
        Err(history_db::Error::TooBig | history_db::Error::Bad) => Err(ReadError::Bad),
    }
}

/// Removes the copy folder: it holds history while it exists.
fn remove(scratch: &Path) {
    match std::fs::remove_dir_all(scratch) {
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
    let job = match start(app.settings.value.import) {
        Start::Nothing => None,
        Start::Forget => {
            app.settings.set_import(Import::default());
            None
        }
        // Counted before reading, so a start that dies on it counts.
        Start::Read(from, want) => {
            app.settings.set_import(want);
            Some((from, want))
        }
    };
    let scratch = dir.join(SCRATCH);
    let local = browsers::local_app_data();
    let proxy = app.proxy().clone();
    let spawned = std::thread::Builder::new().name("xb-import".into()).spawn(move || {
        // A copy a closed or crashed start left behind.
        remove(&scratch);
        let Some((from, want)) = job else { return };
        let found = read(from, want, local.as_deref(), &scratch);
        remove(&scratch);
        let _ = proxy.send_event(UserEvent::Import(Box::new(found)));
    });
    if let Err(e) = spawned {
        log!("no import thread: {e}");
    }
}

/// What the reader found (`UserEvent::Import`).
pub fn on_found(app: &mut App, found: Found) {
    let found = match found {
        Found::Parts(parts) => parts,
        Found::NoProfile(from) => {
            // Not tried again: choosing the browser in Setup asks anew.
            app.settings.set_import(Import::default());
            return say(app, &i18n::tf("import.no-profile", &[("browser", from.name())]));
        }
    };
    let mut run = Run { from: found.from, history: None, extensions: None, report: Report::default() };
    match found.bookmarks {
        Some(Ok(items)) => {
            run.report.bookmarks = app.bookmarks.import(items).0;
            done(app, Part::Bookmarks);
            app.each_window(crate::overlay::refresh);
            crate::newtab::refresh(app);
        }
        Some(Err(e)) => unread(app, &mut run.report, Part::Bookmarks, e),
        None => {}
    }
    match found.history {
        Some(Ok(visits)) => run.history = Some(visits),
        Some(Err(e)) => unread(app, &mut run.report, Part::History, e),
        None => {}
    }
    match found.extensions {
        Some(Ok(list)) => run.extensions = Some(Queue { waiting: list.into(), installing: None, later: false }),
        Some(Err(e)) => unread(app, &mut run.report, Part::Extensions, e),
        None => {}
    }
    app.import.run = Some(run);
    pump(app);
}

/// Whether another start is left for what stays ticked.
fn may_retry(app: &App) -> bool {
    app.settings.value.import.tries < MAX_TRIES
}

/// Unticks a finished part; with none left the answer is removed.
fn done(app: &mut App, part: Part) {
    let mut want = app.settings.value.import;
    part.untick(&mut want);
    if !any_ticked(want) {
        want = Import::default();
    }
    app.settings.set_import(want);
}

fn unread(app: &mut App, report: &mut Report, part: Part, why: ReadError) {
    report.unread.push(part);
    if why == ReadError::Busy && may_retry(app) {
        report.again = true;
    } else {
        done(app, part);
    }
}

/// Moves the import on: called when something it waits for may have happened
/// (history read, an extension event, a store job over, a webview made).
pub fn pump(app: &mut App) {
    let Some(mut run) = app.import.run.take() else { return };
    let install = advance(app, &mut run);
    if run.history.is_none() && run.extensions.is_none() {
        return tell(app, &run);
    }
    app.import.run = Some(run);
    if let Some(id) = install {
        webstore::install_from_store(app, &id, false);
    }
}

/// Takes in what can be taken now; the id to install next, if one is due.
fn advance(app: &mut App, run: &mut Run) -> Option<String> {
    if let Some(visits) = run.history.take() {
        match app.history.import(visits) {
            Ok(n) => {
                run.report.history = n;
                done(app, Part::History);
            }
            // Taser's own file cannot be read: not held up for it.
            Err(_) if app.history.is_unreadable() => unread(app, &mut run.report, Part::History, ReadError::Busy),
            Err(visits) => run.history = Some(visits),
        }
    }
    let queue = run.extensions.as_mut()?;
    if queue.installing.is_some() {
        return None;
    }
    // Those Taser has already are left out.
    while queue.waiting.front().is_some_and(|w| app.extensions.has_record(&w.id) || app.extensions.is_live(&w.id)) {
        queue.waiting.pop_front();
    }
    if queue.waiting.is_empty() {
        let later = queue.later;
        run.extensions = None;
        if later && may_retry(app) {
            run.report.again = true;
        } else {
            done(app, Part::Extensions);
        }
        return None;
    }
    if !webstore::idle(app) {
        return None;
    }
    let next = queue.waiting.pop_front()?;
    let id = next.id.clone();
    queue.installing = Some(next);
    Some(id)
}

/// A store install's result (`webstore::on_installed`), ours or not.
pub fn on_install_result(app: &mut App, id: &str, result: &Result<String, Failure>) {
    let Some(run) = app.import.run.as_mut() else { return };
    let Some(queue) = run.extensions.as_mut() else { return };
    let Some(ours) = queue.installing.take_if(|w| w.id == id) else { return };
    match result {
        Ok(_) => run.report.extensions = run.report.extensions.saturating_add(1),
        // Something else had the store's one place: asked again.
        Err(Failure::Busy) => queue.waiting.push_front(ours),
        Err(Failure::Cancelled) => {}
        Err(f) => {
            queue.later |= may_come_later(f);
            run.report.failed.push(ours);
        }
    }
}

/// Says what came over and what did not.
fn tell(app: &mut App, run: &Run) {
    let browser = run.from.name();
    // The line goes by; the Extensions page keeps the names.
    if let Some(last) = run.report.failed.last() {
        let list = names(&run.report.failed, PAGE_NAMES);
        let text = i18n::tf("import.last-error", &[("browser", browser), ("names", &list)]);
        if let Some(e) = LastError::new(&last.id, &text, history::now_secs()) {
            app.extensions.set_last_error(e);
        }
    }
    say(app, &message(&run.report, browser));
}

fn say(app: &mut App, text: &str) {
    if !app.win().private {
        page_tools::say_for(app, text, NOTICE_TIME);
    }
}

// ---------------------------------------------------------- self-test

/// Runs the import again, as the next start would.
#[cfg(feature = "selftest")]
pub fn run_again(app: &mut App) {
    app.import.started = false;
    on_reconcile_done(app);
}

/// Writes a `History` database for the self-test's made-up profile.
#[cfg(all(windows, feature = "selftest"))]
pub fn write_history(path: &Path, sql: &std::ffi::CStr) -> bool {
    history_db::write_fixture(path, sql).is_ok()
}

/// The folder the history is copied to, under the data folder.
#[cfg(feature = "selftest")]
pub const SCRATCH_FOLDER: &str = SCRATCH;

#[cfg(test)]
mod tests {
    use super::*;

    fn want(from: Option<Browser>, parts: bool, tries: u8) -> Import {
        Import { from, bookmarks: parts, history: parts, extensions: parts, tries }
    }

    fn ext(id: &str, name: &str) -> chromium::Extension {
        chromium::Extension { id: id.into(), name: name.into() }
    }

    fn id(n: usize) -> String {
        let letter = |v: usize| char::from(b'a' + (v % 16) as u8);
        std::iter::repeat_n('a', 29).chain([letter(n / 256), letter(n / 16), letter(n)]).collect()
    }

    #[test]
    fn each_start_is_counted_and_the_third_is_the_last() {
        assert_eq!(start(want(None, true, 0)), Start::Nothing);
        assert_eq!(start(want(Some(Browser::Edge), false, 0)), Start::Forget);
        assert_eq!(start(want(Some(Browser::Edge), true, MAX_TRIES)), Start::Forget);
        assert_eq!(start(want(Some(Browser::Edge), true, u8::MAX)), Start::Forget);
        let last = want(Some(Browser::Edge), true, MAX_TRIES - 1);
        assert_eq!(start(last), Start::Read(Browser::Edge, Import { tries: MAX_TRIES, ..last }));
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
        assert_eq!(
            got,
            [Wanted { id: id(1), name: "One two".into() }, Wanted { id: id(2), name: id(2) }],
            "names are cleaned, and the id stands for an empty one"
        );
        let many = (0..MAX_EXTENSIONS + 20).map(|n| ext(&id(n), "x")).collect();
        assert_eq!(wanted(many).len(), MAX_EXTENSIONS);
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
    fn the_result_says_what_came_and_what_did_not() {
        assert_eq!(message(&Report::default(), "Brave"), "Nothing new to import from Brave.");
        let failed = (0..5).map(|n| Wanted { id: id(n), name: format!("E{n} {}", "x".repeat(50)) }).collect();
        let report =
            Report { bookmarks: 1, history: 2, extensions: 0, failed, unread: vec![Part::History], again: true };
        let line = message(&report, "Google Chrome");
        assert!(line.starts_with("Imported from Google Chrome: 1 bookmark, 2 history entries."), "{line}");
        assert!(line.contains("E0 ") && line.contains("E2 ") && !line.contains("E3 "), "{line}");
        assert!(line.contains("and 2 more") && !line.contains(&"x".repeat(31)), "{line}");
        assert!(line.contains("history") && line.ends_with("next start."), "{line}");
    }

    #[test]
    fn a_missing_browser_is_nothing_to_bring_not_an_error() {
        let dir = std::env::temp_dir().join(format!("taser-import-none-{}", std::process::id()));
        let ticked = want(Some(Browser::Chrome), true, 1);
        for local in [None, Some(dir.join("nowhere"))] {
            let Found::Parts(found) = read(Browser::Chrome, ticked, local.as_deref(), &dir.join(SCRATCH)) else {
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
        let local = std::env::temp_dir().join(format!("taser-import-unclear-{}", std::process::id()));
        let data = Browser::Chrome.user_data(&local);
        for profile in ["Default", "Profile 1"] {
            std::fs::create_dir_all(data.join(profile)).unwrap();
        }
        let ticked = want(Some(Browser::Chrome), true, 1);
        let found = read(Browser::Chrome, ticked, Some(&local), &local.join(SCRATCH));
        assert!(matches!(found, Found::NoProfile(Browser::Chrome)), "{found:?}");
        remove(&local);
    }
}
