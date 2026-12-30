//! "Clear browsing data on exit": the chosen kinds of browsing data
//! (history, cookies and site data, cache) are cleared when Taser quits.
//!
//! A quit that is not clean (a crash, a killed process, the power going)
//! leaves them for the next start, which clears them before any tab loads.
//! That is what the marker file, `exit-clear.json`, is for: while the
//! setting is on it names the kinds still owed, and a clear that finished
//! (for history: the files are written) takes them off again. A missing
//! marker with the setting on counts as owing everything chosen.
//!
//! When Windows ends the session the same clear runs with the little time
//! there is (`quit`): no webview is made for it then, so a profile without an
//! open, awake tab stays owed, and so does whatever did not answer in time.
//!
//! Clearing never touches the extensions' own storage or their on/off state,
//! saved passwords, bookmarks, settings, the window's place or the download list (see
//! `native::clear_browsing_data_of`). Each wait is bounded: what did not
//! finish in time is logged and owed to the next start.
//!
//! With history chosen, the open tabs count as history: the last session is
//! not saved, so "Open the last session" starts with one blank tab.
//!
//! Containers hold cookies, site data and a cache of their own: a clear goes
//! through the default profile, each container that was ever used and each
//! deleted one whose data is still there (`clear_all_profiles`, which "Clear
//! browsing data" and "Delete all saved passwords" use too).

use crate::app::App;
use crate::containers::ContainerId;
use crate::history::History;
use crate::quit::Waits;
use crate::session::Persist;
use crate::settings::Settings;
use crate::site_list::Reply;
use crate::siteicons::SiteIcons;
use crate::store::{self, Store, Stored};
use crate::tabs::Rest;
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

/// Longest a quit waits for WebView2 to clear (the history file has its own
/// bounded write).
pub const EXIT_WAIT: Duration = Duration::from_secs(5);

/// Longest a start waits for what the last run left owed.
pub const START_WAIT: Duration = Duration::from_secs(5);

/// Longest a quit waits for the marker to reach the disk.
const MARKER_FLUSH: Duration = Duration::from_secs(1);

/// The kinds of data to clear (the settings' choices, or what is owed).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Kinds {
    /// Taser's history, the closed-tab list, the last session's tabs and
    /// WebView2's own browsing history.
    #[serde(deserialize_with = "crate::settings::lenient_off")]
    pub history: bool,
    /// Cookies and every kind of DOM storage of the pages' profile.
    #[serde(deserialize_with = "crate::settings::lenient_off")]
    pub cookies: bool,
    /// The disk cache.
    #[serde(deserialize_with = "crate::settings::lenient_off")]
    pub cache: bool,
}

impl Kinds {
    pub fn any(self) -> bool {
        self.history || self.cookies || self.cache
    }

    pub fn union(self, o: Self) -> Self {
        Self { history: self.history || o.history, cookies: self.cookies || o.cookies, cache: self.cache || o.cache }
    }

    /// What of these is WebView2's to clear.
    fn native(self) -> crate::native::ClearKinds {
        crate::native::ClearKinds {
            site_data: self.cookies,
            cache: self.cache,
            history: self.history,
            passwords: false,
        }
    }

    /// Names for the log.
    fn names(self) -> String {
        let all = [(self.history, "history"), (self.cookies, "cookies and site data"), (self.cache, "cache")];
        all.iter().filter(|(on, _)| *on).map(|(_, n)| *n).collect::<Vec<_>>().join(", ")
    }
}

impl Stored for Kinds {
    const NAME: &'static str = "exit-clear.json";
    const MAX_BYTES: u64 = 1024;

    fn sanitize(&mut self) {}
}

/// What the settings ask to clear at quit (nothing while the switch is off).
pub fn wanted(s: &Settings) -> Kinds {
    if !s.exit_clear {
        return Kinds::default();
    }
    Kinds { history: s.exit_clear_history, cookies: s.exit_clear_cookies, cache: s.exit_clear_cache }
}

/// Whether the open tabs are left out of the saved session.
pub fn forgets_tabs(s: &Settings) -> bool {
    wanted(s).history
}

/// What a start owes: the marker's kinds, or everything chosen when there is
/// no marker to say (it was lost, or the setting was turned on by hand).
fn owed_at_start(marker: Option<Kinds>, wanted: Kinds) -> Kinds {
    marker.unwrap_or(wanted)
}

/// The marker file and what it says (kept in `settings::State`).
#[derive(Default)]
pub struct Marker {
    store: Option<Store<Kinds>>,
    /// What the file said when it was read (None: no readable file).
    found: Option<Kinds>,
    /// Kinds a clear did not finish, owed whatever the setting says now.
    left: Kinds,
    /// The quit's clear ran (the quit is seen on more than one loop pass).
    quit_done: bool,
}

impl Marker {
    /// Reads `exit-clear.json` from `dir` (none: nothing kept).
    pub fn open(dir: Option<&Path>) -> Self {
        let Some(dir) = dir else { return Self::default() };
        let mut store = Store::<Kinds>::new(dir);
        let loaded = store.load();
        let found = (loaded.source != store::Source::Default).then_some(loaded.value);
        Self { store: Some(store), found, ..Self::default() }
    }

    /// Writes what a crash from now on would leave owed.
    fn arm(&mut self, wanted: Kinds) {
        let owed = self.left.union(wanted);
        if let Some(s) = &mut self.store {
            s.save(&owed);
        }
    }

    /// After the quit's clear: what did not finish (`left`) is what stays
    /// owed.
    fn settle(&mut self, left: Kinds) {
        self.left = left;
        self.arm(Kinds::default());
    }

    #[cfg(feature = "selftest")]
    pub fn path(&self) -> Option<&Path> {
        self.store.as_ref().map(|s| s.path())
    }
}

/// Clears `what` now, waiting at most about `wait` for each part, and no
/// longer than `waits` allows. Returns the kinds that did not finish.
pub fn run(app: &mut App, what: Kinds, wait: Duration, waits: Waits) -> Kinds {
    let mut failed = Kinds::default();
    if what.history {
        app.closed.clear();
        app.clear_history(None);
        failed = write_cleared(&mut app.history, &mut app.icons, &mut app.persist, wait, waits);
    }
    if (what.cookies || what.cache || what.history) && !clear_profiles(app, what.native(), wait, waits) {
        failed = failed.union(what);
    }
    failed
}

/// The files' part of clearing history, after `App::clear_history`: history is
/// still owed unless the history and icon files and the session are all on
/// disk without it.
fn write_cleared(
    history: &mut History,
    icons: &mut SiteIcons,
    persist: &mut Persist,
    wait: Duration,
    waits: Waits,
) -> Kinds {
    // Both files are written (and both are tried: no `||` short cut).
    let history = history.flush_now(waits.cap(wait));
    let icons = icons.flush_now(waits.cap(wait));
    // The open tabs are history too; `session.json.bak` holds the last run's.
    let session = match waits {
        Waits::PerStep => persist.wipe_session(),
        // The wipe itself waits for the saves queued before it, by its own
        // limit: they have to be through in time for it to be begun at all.
        Waits::SessionEnd { .. } => {
            let left = waits.cap(wait);
            !left.is_zero() && store::flush(left) && persist.wipe_session()
        }
    };
    Kinds { history: !(history && icons && session), ..Kinds::default() }
}

/// WebView2's part, waiting at most about `wait` for all profiles together.
fn clear_profiles(app: &mut App, what: crate::native::ClearKinds, wait: Duration, waits: Waits) -> bool {
    let result = Rc::new(Cell::new(None));
    let r = result.clone();
    // Held until the answers are in: a dropped view's clear may not finish.
    let _scratch = clear_each_profile(app, what, None, waits, move |ok| r.set(Some(ok)));
    let answered = || result.get().is_some();
    match waits {
        Waits::PerStep => crate::native::pump_until(wait, &answered),
        Waits::SessionEnd { .. } => crate::native::pump_until_loop_over(waits.cap(wait), &answered),
    };
    result.get() == Some(true)
}

/// What is told how the clearing of every profile went.
type Done = Box<dyn FnOnce(bool)>;

/// The answers of the profiles being cleared, gathered into one.
struct Tally {
    left: Cell<usize>,
    ok: Cell<bool>,
    done: Cell<Option<Done>>,
}

impl Tally {
    /// Calls `done` when `legs` shares are in: true if all of them were.
    fn new(legs: usize, done: impl FnOnce(bool) + 'static) -> Rc<Self> {
        Rc::new(Self { left: Cell::new(legs), ok: Cell::new(true), done: Cell::new(Some(Box::new(done))) })
    }

    /// One profile's share. What it is set to counts when it is let go: a
    /// failure if it never was set, as when WebView2 drops a handler it will
    /// not call (its webview closed).
    fn leg(self: &Rc<Self>) -> Rc<Reply<bool>> {
        let tally = self.clone();
        Reply::new(move |ok| tally.answer(ok))
    }

    fn answer(&self, ok: bool) {
        self.ok.set(self.ok.get() && ok);
        self.left.set(self.left.get().saturating_sub(1));
        if self.left.get() == 0
            && let Some(done) = self.done.take()
        {
            done(self.ok.get());
        }
    }
}

/// An open page of the profile (`None`: the default one) that is not
/// suspended.
fn awake_view(app: &App, profile: Option<ContainerId>) -> Option<&wry::WebView> {
    app.wins.iter().filter(|(_, w)| !w.private).find_map(|(_, w)| {
        let of_it = |id| w.tabs.get(id).is_some_and(|t| t.container == profile && t.rest != Rest::Asleep);
        w.page_views().find(|(id, _)| of_it(*id)).map(|(_, v)| v)
    })
}

/// Clears `what` in the default profile and in each container that may hold
/// data (`Containers::to_clear`), through an open, awake tab of the profile or
/// else a hidden blank page made for it (never the UI's own profile). A
/// deleted container whose purge is under way is not cleared twice: the
/// purge's answer is taken. `done` is called once, when all have answered:
/// true if every one of them was cleared. Keep the returned views until then.
/// With `since` (seconds since the epoch), only what is from then on.
pub fn clear_all_profiles(
    app: &mut App,
    what: crate::native::ClearKinds,
    since: Option<u64>,
    done: impl FnOnce(bool) + 'static,
) -> Vec<wry::WebView> {
    clear_each_profile(app, what, since, Waits::PerStep, done)
}

/// `clear_all_profiles`; at a session's end a profile without an awake tab
/// is left out and counts as not cleared.
fn clear_each_profile(
    app: &mut App,
    what: crate::native::ClearKinds,
    since: Option<u64>,
    waits: Waits,
    done: impl FnOnce(bool) + 'static,
) -> Vec<wry::WebView> {
    let containers = app.containers.to_clear();
    let tally = Tally::new(1 + containers.len(), done);
    let mut scratch = Vec::new();
    for profile in std::iter::once(None).chain(containers.into_iter().map(Some)) {
        let leg = tally.leg();
        if let Some(purge) = profile.and_then(|c| app.containers.purging(c)) {
            purge.when_answered(move |ok| leg.value.set(ok));
            continue;
        }
        let view = match awake_view(app, profile) {
            Some(view) => view,
            None => {
                // A new webview runs messages until WebView2 has made it,
                // however long that takes: not at a session's end.
                let made = match (waits, profile) {
                    (Waits::SessionEnd { .. }, _) => None,
                    (Waits::PerStep, Some(c)) => crate::containers::scratch_view(app, c),
                    (Waits::PerStep, None) => scratch_view(app),
                };
                // (The leg let go unset counts as failed.)
                let Some(made) = made else { continue };
                scratch.push(made);
                &scratch[scratch.len() - 1]
            }
        };
        crate::native::clear_browsing_data_of(view, what, since, move |ok| leg.value.set(ok));
    }
    scratch
}

/// A hidden content webview with nothing loaded, for when there is no tab.
pub fn scratch_view(app: &mut App) -> Option<wry::WebView> {
    scratch_view_in(app, None)
}

/// `scratch_view` in the profile named `profile`, or the default one. Nothing
/// says here that the runtime made it there: see `containers::scratch_view`.
pub fn scratch_view_in(app: &mut App, profile: Option<String>) -> Option<wry::WebView> {
    // Not focused: wry moves the keyboard to a new webview by default, and
    // the settings page that asked for a clear must keep it.
    let builder = wry::WebViewBuilder::new_with_web_context(&mut app.context).with_visible(false).with_focused(false);
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        let builder = builder.with_environment(app.environment.clone());
        match profile {
            Some(name) => builder.with_profile_name(name),
            None => builder,
        }
    };
    #[cfg(not(windows))]
    let _ = profile;
    match builder.build_as_child(&app.wins.current().window) {
        Ok(v) => Some(v),
        Err(e) => {
            log!("no webview to clear browsing data through: {e}");
            None
        }
    }
}

/// At start, before any tab is made: clears what the last run left owed
/// and arms the marker for this run. True if the last session's tabs are
/// not to be brought back.
pub fn at_start(app: &mut App) -> bool {
    let wanted = wanted(&app.settings.value);
    let owed = owed_at_start(app.settings.exit_marker.found.take(), wanted);
    if owed.any() {
        if owed.history {
            // `clear` starts the history and icons loads: they must wake the app
            // as the UI's own start would have (`UiCommand::Ready`).
            let proxy = app.proxy().clone();
            app.history.on_loaded(move || {
                let _ = proxy.send_event(crate::app::UserEvent::HistoryLoaded);
            });
            let proxy = app.proxy().clone();
            app.icons.on_loaded(move || {
                let _ = proxy.send_event(crate::app::UserEvent::IconsLoaded);
            });
        }
        let failed = run(app, owed, START_WAIT, Waits::PerStep);
        if failed.any() {
            log!("browsing data not cleared at start ({}); tried again at quit", failed.names());
        }
        app.settings.exit_marker.left = failed;
    }
    app.settings.exit_marker.arm(wanted);
    owed.history || wanted.history
}

/// What a quit has to clear: what the settings ask, and what is still owed.
pub fn due_at_exit(app: &App) -> Kinds {
    wanted(&app.settings.value).union(app.settings.exit_marker.left)
}

/// At quit, after the session's last save and with the windows already hidden
/// (`quit::run`): clears what is due, then writes what is still owed.
pub fn at_exit(app: &mut App, waits: Waits) {
    if std::mem::replace(&mut app.settings.exit_marker.quit_done, true) {
        return;
    }
    let want = due_at_exit(app);
    if !want.any() {
        return;
    }
    clear_for_quit(app, want, waits);
}

/// The quit's clear: clears `want`, then writes the marker to say what is
/// still owed (nothing, when it all finished). Returns what did not finish.
pub fn clear_for_quit(app: &mut App, want: Kinds, waits: Waits) -> Kinds {
    let failed = run(app, want, EXIT_WAIT, waits);
    if failed.any() {
        log!("browsing data not cleared at quit ({}); cleared at the next start", failed.names());
    }
    app.settings.exit_marker.settle(failed);
    if !store::flush(waits.cap(MARKER_FLUSH)) {
        log!("{} not written at quit; the next start clears again", Kinds::NAME);
    }
    failed
}

/// The switch or a kind changed: the marker follows, and the session's tabs
/// are saved (or left out) as the history choice now says.
pub fn on_settings_changed(app: &mut App) {
    let wanted = wanted(&app.settings.value);
    app.settings.exit_marker.arm(wanted);
    app.persist.changed();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn on(history: bool, cookies: bool, cache: bool) -> Settings {
        Settings {
            exit_clear: true,
            exit_clear_history: history,
            exit_clear_cookies: cookies,
            exit_clear_cache: cache,
            ..Settings::default()
        }
    }

    #[test]
    fn nothing_is_wanted_while_the_switch_is_off() {
        let mut s = on(true, true, true);
        s.exit_clear = false;
        assert_eq!(wanted(&s), Kinds::default());
        assert!(!forgets_tabs(&s));
        assert!(!wanted(&Settings::default()).any());
    }

    #[test]
    fn the_chosen_kinds_are_wanted() {
        assert_eq!(wanted(&on(true, false, true)), Kinds { history: true, cookies: false, cache: true });
        assert!(forgets_tabs(&on(true, false, false)));
        assert!(!forgets_tabs(&on(false, true, true)));
        assert!(!wanted(&on(false, false, false)).any());
    }

    #[test]
    fn a_start_owes_the_marker_or_everything_chosen_without_one() {
        let cookies = Kinds { cookies: true, ..Kinds::default() };
        let all = Kinds { history: true, cookies: true, cache: true };
        // A clean quit left nothing owed: nothing to do, whatever is chosen.
        assert!(!owed_at_start(Some(Kinds::default()), all).any());
        // A crash left the kinds armed (even if the setting changed since).
        assert_eq!(owed_at_start(Some(cookies), Kinds::default()), cookies);
        // No marker: what the settings ask.
        assert_eq!(owed_at_start(None, all), all);
        assert!(!owed_at_start(None, Kinds::default()).any());
    }

    #[test]
    fn union_and_names() {
        let a = Kinds { history: true, ..Kinds::default() };
        let b = Kinds { cache: true, ..Kinds::default() };
        assert_eq!(a.union(b), Kinds { history: true, cookies: false, cache: true });
        assert_eq!(a.union(b).names(), "history, cache");
        assert_eq!(Kinds::default().names(), "");
    }

    #[test]
    fn a_hostile_marker_reads_as_owing_nothing_it_does_not_say() {
        let k: Kinds = serde_json::from_str(r#"{"v":1,"history":"yes","cookies":1,"cache":true,"x":[1]}"#).unwrap();
        assert_eq!(k, Kinds { history: false, cookies: false, cache: true });
        let k: Kinds = serde_json::from_str(r#"{"v":1}"#).unwrap();
        assert_eq!(k, Kinds::default());
    }

    #[test]
    fn the_marker_is_armed_and_disarmed_on_disk() {
        let dir = store::tests::temp_dir("exit-clear-marker");
        let m = Marker::open(Some(&dir));
        assert_eq!(m.found, None, "no file yet");

        let mut m = Marker::open(Some(&dir));
        m.arm(Kinds { cookies: true, ..Kinds::default() });
        assert!(store::flush(Duration::from_secs(5)));
        let m2 = Marker::open(Some(&dir));
        assert_eq!(m2.found, Some(Kinds { cookies: true, ..Kinds::default() }));

        // What a clear left is kept armed whatever is wanted now.
        m.left = Kinds { cache: true, ..Kinds::default() };
        m.arm(Kinds::default());
        assert!(store::flush(Duration::from_secs(5)));
        assert_eq!(Marker::open(Some(&dir)).found, Some(Kinds { cache: true, ..Kinds::default() }));

        m.left = Kinds::default();
        m.arm(Kinds::default());
        assert!(store::flush(Duration::from_secs(5)));
        assert_eq!(Marker::open(Some(&dir)).found, Some(Kinds::default()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn with_no_time_left_at_a_sessions_end_history_stays_owed() {
        let dir = store::tests::temp_dir("exit-clear-late");
        let wait = Duration::from_secs(5);
        let file = dir.join("session.json");
        let old = r#"{"v":1,"tabs":[{"url":"https://a.com/","title":"A"}],"active":0}"#;
        std::fs::write(&file, old).unwrap();
        let mut history = History::new(Some(&dir));
        history.preload();
        let mut icons = SiteIcons::new(Some(&dir));
        icons.preload();
        let (mut persist, ..) = Persist::open(Some(&dir));
        history.clear();
        icons.clear();

        let over = Waits::SessionEnd { until: std::time::Instant::now() };
        let failed = write_cleared(&mut history, &mut icons, &mut persist, wait, over);
        assert_eq!(failed, Kinds { history: true, ..Kinds::default() });
        assert_eq!(std::fs::read_to_string(&file).unwrap(), old, "no wipe was begun");

        // The same with time to spare does empty it and owes nothing.
        let in_time = Waits::SessionEnd { until: std::time::Instant::now() + wait };
        let failed = write_cleared(&mut history, &mut icons, &mut persist, wait, in_time);
        assert_eq!(failed, Kinds::default());
        assert!(!std::fs::read_to_string(&file).unwrap().contains("a.com"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_clear_whose_files_were_not_written_stays_owed() {
        let dir = store::tests::temp_dir("exit-clear-owed");
        let wait = Duration::from_secs(5);
        let owed_on_disk = || {
            assert!(store::flush(wait));
            Marker::open(Some(&dir)).found
        };
        let mut history = History::new(Some(&dir));
        history.preload();
        history.record("https://a.com/", "A", true);
        assert!(history.flush_now(wait));
        let mut icons = SiteIcons::new(Some(&dir));
        icons.preload();
        let mut persist = Persist::default();
        let mut marker = Marker::open(Some(&dir));
        let history_owed = Kinds { history: true, ..Kinds::default() };

        // A folder where each file's temporary file goes: neither is written.
        for name in [crate::history::FILE, crate::siteicons::FILE] {
            let tmp = dir.join(format!("{name}.tmp"));
            std::fs::create_dir(&tmp).unwrap();
            history.clear();
            icons.clear();
            marker.settle(write_cleared(&mut history, &mut icons, &mut persist, wait, Waits::PerStep));
            assert_eq!(owed_on_disk(), Some(history_owed), "{name} could not be written");
            std::fs::remove_dir(&tmp).unwrap();
        }

        history.clear();
        icons.clear();
        marker.settle(write_cleared(&mut history, &mut icons, &mut persist, wait, Waits::PerStep));
        assert_eq!(owed_on_disk(), Some(Kinds::default()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A tally of `legs`, and the answers it has given.
    fn tally(legs: usize) -> (Rc<Tally>, Rc<RefCell<Vec<bool>>>) {
        let heard = Rc::new(RefCell::new(Vec::new()));
        let h = heard.clone();
        (Tally::new(legs, move |ok| h.borrow_mut().push(ok)), heard)
    }

    #[test]
    fn a_clear_answers_once_when_every_profile_has() {
        let (t, heard) = tally(2);
        let (a, b) = (t.leg(), t.leg());
        a.value.set(true);
        drop(a);
        assert!(heard.borrow().is_empty());
        b.value.set(true);
        drop(b);
        assert_eq!(*heard.borrow(), [true]);
    }

    #[test]
    fn a_handler_dropped_without_an_answer_counts_as_failed() {
        let (t, heard) = tally(2);
        let a = t.leg();
        a.value.set(true);
        drop(a);
        // The handler holds its share; its webview closed before a call.
        let share = t.leg();
        let handler = move |ok| share.value.set(ok);
        assert!(heard.borrow().is_empty());
        drop(handler);
        assert_eq!(*heard.borrow(), [false]);
    }

    #[test]
    fn an_unreadable_marker_counts_as_missing() {
        let dir = store::tests::temp_dir("exit-clear-corrupt");
        std::fs::write(dir.join(Kinds::NAME), b"{not json").unwrap();
        assert_eq!(Marker::open(Some(&dir)).found, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
