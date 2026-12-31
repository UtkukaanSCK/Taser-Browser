//! The update page in the overlay (`ui/js/update.js`), the menu's "Update to
//! Taser x.y.z", the menu button's dot, and the update itself.
//!
//! - The menu item and the dot show while the daily check is on, Taser has
//!   a profile folder, and a release newer than this build is known
//!   (`offered`). The page opens only then.
//! - "Update" (`up-start`) asks GitHub again on a thread of its own, with the
//!   daily check's request and limits (and the update's cancel flag): a
//!   release that is no longer newer is forgotten ("gone"); another release
//!   than the page showed is shown instead and waits for another "Update"; the
//!   one shown is downloaded and checked (`download::fetch`).
//! - Back on this thread: with the page up, Setup starts (its wizard) and
//!   Taser quits the way closing the window does. With the page closed in
//!   the meantime nothing closes under the user: the checked Setup is held
//!   ("ready") until "Update" is pressed on the page again.
//! - One update at a time. "Cancel", Esc while it downloads, turning the
//!   switch off and quitting stop it; a download that ends after that, or
//!   that no running update waits for, is deleted, never started. A held
//!   Setup is deleted when the switch goes off or Taser quits.
//! - The page sends only `up-*` commands without arguments: the version is
//!   always this side's, never the page's.
//! - A Taser that runs elevated (or cannot tell) never starts Setup: the page
//!   has no "Update" (`View::install`), `up-start` is ignored, and "Release
//!   page" is what is left. Setup would run elevated from a folder a program
//!   at the user's normal level can change.
//! - The self-test build never reaches the network: its update fails as a
//!   network failure at once. It can also fix the elevation `installable`
//!   goes by (`override_elevated`), so a run on an elevated CI session still
//!   presses "Update".

use super::download::{self, Failure, Verified};
use super::{Checked, Event, Release, Version};
use crate::app::{App, UserEvent};
use crate::close_ask::Closing;
use crate::overlay::{self, Mode};
use crate::tabs::Placement;
use crate::top_rows::TopRows;
use serde::Serialize;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use wry::Rect;

/// The page's size (logical px); must match `ui/overlay.html`.
const PAGE_W: f64 = 460.0;
const PAGE_H: f64 = 420.0;

/// Messages from the update page: closed, without arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateCmd {
    /// "Update" (also: start the Setup held ready).
    Start,
    /// "Cancel" while it downloads.
    Cancel,
    /// "Not now".
    Later,
    /// "Release page".
    Page,
}

impl UpdateCmd {
    pub const NAMES: &[&str] = &["up-start", "up-cancel", "up-later", "up-page"];

    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        if arg.is_some() {
            return None;
        }
        Some(match name {
            "up-start" => Self::Start,
            "up-cancel" => Self::Cancel,
            "up-later" => Self::Later,
            "up-page" => Self::Page,
            _ => return None,
        })
    }
}

/// How far the update has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Phase {
    #[default]
    Idle,
    /// Asking again, then downloading and checking.
    Downloading,
    /// A checked Setup is held, waiting for "Update" on the page.
    Ready,
    Starting,
    /// With the code the page words.
    Failed(&'static str),
}

/// The update under way, if any (in `update::State`).
#[derive(Default)]
pub(super) struct Job {
    pub(super) phase: Phase,
    /// Set to stop it; there while its thread runs.
    cancel: Option<Arc<AtomicBool>>,
    /// "Cancel" was heard; the thread has not ended yet.
    cancelling: bool,
    /// The checked Setup, while `Ready`.
    ready: Option<Verified>,
}

impl Job {
    /// What the page draws: `state` and `error`.
    fn view(&self) -> (&'static str, &'static str) {
        match self.phase {
            Phase::Idle => ("idle", ""),
            Phase::Downloading if self.cancelling => ("cancelling", ""),
            Phase::Downloading => ("downloading", ""),
            Phase::Ready => ("ready", ""),
            Phase::Starting => ("starting", ""),
            Phase::Failed(code) => ("failed", code),
        }
    }

    /// A failure is over once the page is opened anew or another release
    /// is known; an update under way or held is left as it is.
    fn forget_failure(&mut self) {
        if matches!(self.phase, Phase::Failed(_)) {
            self.phase = Phase::Idle;
        }
    }

    /// The daily check changed the release known: a failure is over, and a
    /// Setup held for the old one is deleted (it is not what the page
    /// shows any more).
    pub(super) fn release_changed(&mut self) {
        self.forget_failure();
        if let Some(setup) = self.ready.take() {
            setup.discard();
        }
        if self.phase == Phase::Ready {
            self.phase = Phase::Idle;
        }
    }

    /// The daily check found the release withdrawn: a page that offered it
    /// says so (an update under way or held is left to its own end).
    pub(super) fn withdrawn(&mut self) {
        if matches!(self.phase, Phase::Idle | Phase::Failed(_)) {
            self.end(Phase::Failed("gone"));
        }
    }

    /// An update's thread is running: its events are taken.
    fn running(&self) -> bool {
        self.phase == Phase::Downloading && self.cancel.is_some()
    }

    /// Stops a running update (its thread ends with `Cancelled`) and
    /// deletes a held Setup. True if there was something to stop.
    fn stop(&mut self) -> bool {
        let mut stopped = false;
        if let Some(flag) = &self.cancel {
            flag.store(true, Ordering::Relaxed);
            self.cancelling = true;
            stopped = true;
        }
        if let Some(setup) = self.ready.take() {
            setup.discard();
            self.phase = Phase::Idle;
            stopped = true;
        }
        stopped
    }

    /// A thread's last event came: the update is over, `phase` says how.
    fn end(&mut self, phase: Phase) {
        self.phase = phase;
        self.cancel = None;
        self.cancelling = false;
    }
}

/// What Esc does on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Esc {
    Cancel,
    Close,
}

fn esc_for(phase: Phase) -> Esc {
    match phase {
        Phase::Downloading => Esc::Cancel,
        Phase::Idle | Phase::Ready | Phase::Starting | Phase::Failed(_) => Esc::Close,
    }
}

/// What "Update" does in `phase`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    /// Ask again and download.
    Download,
    /// Start the Setup held ready.
    StartHeld,
    Nothing,
}

fn press_for(phase: Phase) -> Press {
    match phase {
        Phase::Idle | Phase::Failed(_) => Press::Download,
        Phase::Ready => Press::StartHeld,
        Phase::Downloading | Phase::Starting => Press::Nothing,
    }
}

/// What a finished download leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// No running update waits for it: the file goes, nothing changes.
    Stale,
    /// Cancelled (or Taser is closing): the file goes.
    Cancelled,
    /// Start Setup now (the page is up).
    Start,
    /// Hold Setup until "Update" is pressed (the page was closed).
    Ready,
    Fail(&'static str),
}

/// The decision for a download that ended with `got` (`Ok`: a checked
/// Setup). `flag`: the job's cancel flag (`None`: no running job).
fn next(got: Result<(), Failure>, phase: Phase, flag: Option<bool>, quitting: bool, page_up: bool) -> Next {
    // Fail closed: only the running update's own result is taken.
    if phase != Phase::Downloading || flag.is_none() {
        return Next::Stale;
    }
    if flag == Some(true) || quitting || got == Err(Failure::Cancelled) {
        return Next::Cancelled;
    }
    match got {
        Ok(()) if page_up => Next::Start,
        Ok(()) => Next::Ready,
        Err(f) => Next::Fail(f.code()),
    }
}

/// What the page is told.
#[derive(Serialize)]
struct View<'a> {
    current: &'a str,
    latest: String,
    notes: &'a str,
    state: &'static str,
    error: &'static str,
    /// Whether this Taser may start Setup (`installable`): the page draws
    /// "Update" only then.
    install: bool,
}

/// Whether this Taser may download and start Setup. Not when it runs
/// elevated: Setup would start elevated from `<profile>\update\`, a folder a
/// program at the user's normal level can change (the folders above the
/// held file are not pinned). Not when Windows would not say, either. Asked
/// once.
fn installable() -> bool {
    #[cfg(feature = "selftest")]
    if let Some(elevated) = elevated_override() {
        return installable_when(Some(elevated));
    }
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    *ALLOWED.get_or_init(|| {
        let elevated = crate::native::is_elevated();
        if elevated != Some(false) {
            log!("update: Taser runs elevated (or that is unknown); Setup is not offered");
        }
        installable_when(elevated)
    })
}

/// Self-test only: what `installable` takes as the session's elevation
/// instead of asking Windows (0 = ask Windows, 1 = not elevated, 2 =
/// elevated). A hosted CI runner's session is always elevated, which would
/// otherwise hide "Update" from the steps that press it.
#[cfg(feature = "selftest")]
static ELEVATED_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Self-test only: fixes the elevation `installable` goes by (`None` = ask
/// Windows again). Asked before the answer `installable` keeps, so it works
/// whenever it is set.
#[cfg(feature = "selftest")]
pub fn override_elevated(elevated: Option<bool>) {
    let value = match elevated {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    ELEVATED_OVERRIDE.store(value, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(feature = "selftest")]
fn elevated_override() -> Option<bool> {
    match ELEVATED_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// `installable` for what Windows said (`None`: nothing).
fn installable_when(elevated: Option<bool>) -> bool {
    elevated == Some(false)
}

/// The version the menu item, the dot and the page offer, if any.
pub fn offered(app: &App) -> Option<Version> {
    if !app.settings.value.update_check {
        return None;
    }
    app.update.offer()
}

/// The menu's third `xbm.show` argument: the offered version, or "".
pub fn menu_version(app: &App) -> String {
    offered(app).map(|v| v.to_string()).unwrap_or_default()
}

/// The menu button's dot, in every window's strip (on UI ready, after a
/// check, and when the switch changes).
pub fn sync_ui(app: &App) {
    let js = format!("xb.update({})", offered(app).is_some());
    for (_, w) in app.wins.iter() {
        let _ = w.ui.evaluate_script(&js);
    }
}

/// Where the page goes: under the strip, in the middle.
fn page_rect(size: tao::dpi::LogicalSize<f64>, top: TopRows) -> Rect {
    let w = PAGE_W.min(size.width - 16.0);
    let y = top.height() + 4.0;
    let h = PAGE_H.min(size.height - y - 8.0);
    overlay::rect(((size.width - w) / 2.0).max(0.0), y, w, h)
}

/// The menu's update item: opens the page, if an update is on offer.
pub fn open(app: &mut App) {
    if offered(app).is_none() {
        return close(app);
    }
    if app.win().fullscreen.on() {
        crate::page_tools::leave_fullscreen(app);
    }
    app.update.job.forget_failure();
    render(app);
}

fn render(app: &mut App) {
    let json = {
        let u = &app.update;
        let (latest, notes) = u.latest.as_ref().map_or((String::new(), ""), |r| (r.version.to_string(), &r.notes));
        let (state, error) = u.job.view();
        let view = View { current: env!("CARGO_PKG_VERSION"), latest, notes, state, error, install: installable() };
        let Ok(json) = serde_json::to_string(&view) else { return };
        json
    };
    let bounds = page_rect(overlay::win_size(app), app.top_rows());
    overlay::show(app, Mode::Update, format!("xbUpdate.show({json})"), bounds);
}

/// Draws the page again if it is up (in any window).
pub(super) fn redraw(app: &mut App) {
    app.each_window(|app| {
        if app.win().overlay.mode == Mode::Update {
            render(app);
        }
    });
}

pub fn on_command(app: &mut App, cmd: UpdateCmd) {
    // Only the page sends these, and only while it is up.
    if app.win().overlay.mode != Mode::Update {
        return;
    }
    match cmd {
        UpdateCmd::Start => press(app),
        UpdateCmd::Cancel => cancel(app),
        // A held Setup stays held: the dot and the menu item lead back.
        UpdateCmd::Later => close(app),
        UpdateCmd::Page => open_release_page(app),
    }
}

/// Esc on the page: stops a download, else closes the page.
pub fn on_esc(app: &mut App) {
    match esc_for(app.update.job.phase) {
        Esc::Cancel => cancel(app),
        Esc::Close => close(app),
    }
}

fn close(app: &mut App) {
    overlay::close(app);
    app.focus_after_switch();
}

/// Taser is closing: a running update stops, and nothing downloaded runs.
pub fn on_quit(app: &mut App) {
    app.update.job.stop();
}

/// The switch went off (or was set again): with it off, an update under
/// way stops and a held Setup is deleted.
pub fn on_switch(app: &mut App) {
    if !app.settings.value.update_check && app.update.job.stop() {
        redraw(app);
    }
    sync_ui(app);
}

fn cancel(app: &mut App) {
    if app.update.job.phase == Phase::Downloading && app.update.job.stop() {
        redraw(app);
    }
}

/// "Update": asks again and downloads; or starts the Setup held ready.
fn press(app: &mut App) {
    // The page draws no "Update" then; a press that comes anyway is not heard.
    if !installable() {
        return;
    }
    match press_for(app.update.job.phase) {
        Press::Download => download(app),
        // Installing quits Taser: asked about first when tabs would be lost.
        Press::StartHeld => crate::close_ask::request(app, Closing::Update),
        Press::Nothing => {}
    }
}

fn download(app: &mut App) {
    let (Some(profile), Some(shown)) = (app.update.profile.clone(), offered(app)) else {
        app.update.job.end(Phase::Failed("gone"));
        return redraw(app);
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let proxy = app.proxy().clone();
    let spawned = std::thread::Builder::new().name("xb-taser-update".into()).spawn(move || {
        run(shown, &flag, &profile, &|event| {
            let _ = proxy.send_event(UserEvent::Update(event));
        });
    });
    match spawned {
        Ok(_) => app.update.job = Job { phase: Phase::Downloading, cancel: Some(cancel), ..Job::default() },
        Err(e) => {
            log!("update not started: {e}");
            app.update.job.end(Phase::Failed("network"));
        }
    }
    redraw(app);
}

/// The update's thread: GitHub is asked again for `shown` (the version the
/// page showed when "Update" was pressed), then Setup downloaded and
/// checked. Every outcome is sent back as an `Event`; exactly one of
/// `Superseded`, `Gone` and `Downloaded` ends it.
fn run(shown: Version, cancel: &Arc<AtomicBool>, profile: &Path, send: &dyn Fn(Event)) {
    // The self-test never reaches the network.
    if cfg!(feature = "selftest") {
        return send(Event::Downloaded(Err(Failure::Network)));
    }
    let checked = super::outcome(Version::current(), super::ask(Some(cancel.clone())));
    if cancel.load(Ordering::Relaxed) {
        return send(Event::Downloaded(Err(Failure::Cancelled)));
    }
    let release = match checked {
        Checked::Newer(release) => release,
        Checked::NotNewer => return send(Event::Gone),
        Checked::Failed => return send(Event::Downloaded(Err(Failure::Network))),
    };
    if release.version != shown {
        return send(Event::Superseded(release));
    }
    // From where this answer, not the one the page was drawn from, says.
    let repo = release.repo.clone();
    send(Event::Confirmed(release));
    send(Event::Downloaded(download::fetch(shown, &repo, cancel.clone(), profile)));
}

/// The update's own check found the release shown, still newer (its notes
/// may have changed). Not kept with the switch off.
pub(super) fn on_confirmed(app: &mut App, release: Release) {
    // Fail closed, as `next`: only the running update's own events.
    if !app.update.job.running() {
        return;
    }
    if app.settings.value.update_check {
        app.update.remember(Some(release));
        redraw(app);
    }
}

/// The update's own check found another release than the one shown (still
/// newer than this build): it is shown now, and "Update" is pressed for it
/// again.
pub(super) fn on_superseded(app: &mut App, release: Release) {
    if !app.update.job.running() {
        return;
    }
    if app.settings.value.update_check {
        app.update.remember(Some(release));
    }
    app.update.job.end(Phase::Idle);
    sync_ui(app);
    redraw(app);
}

/// The update's own check found nothing newer: the offer goes.
pub(super) fn on_gone(app: &mut App) {
    if !app.update.job.running() {
        return;
    }
    if app.settings.value.update_check {
        app.update.remember(None);
    }
    app.update.job.end(Phase::Failed("gone"));
    sync_ui(app);
    redraw(app);
}

/// The download ended: see `next`.
pub(super) fn on_downloaded(app: &mut App, result: Result<Verified, Failure>) {
    let job = &app.update.job;
    let flag = job.cancel.as_ref().map(|c| c.load(Ordering::Relaxed));
    let got = result.as_ref().map(|_| ()).map_err(|f| *f);
    let decided = next(got, job.phase, flag, app.quit, app.wins.iter().any(|(_, w)| w.overlay.mode == Mode::Update));
    let setup = result.ok();
    match decided {
        Next::Stale => {
            if let Some(setup) = setup {
                setup.discard();
            }
            return;
        }
        Next::Cancelled => {
            if let Some(setup) = setup {
                setup.discard();
            }
            app.update.job.end(Phase::Failed(Failure::Cancelled.code()));
        }
        Next::Fail(code) => app.update.job.end(Phase::Failed(code)),
        Next::Ready => {
            app.update.job.end(Phase::Ready);
            app.update.job.ready = setup;
        }
        Next::Start => {
            app.update.job.end(Phase::Ready);
            app.update.job.ready = setup;
            redraw(app);
            // The question, if one is due, goes where the page is.
            let was = app.wins.current_id();
            let asked_in = app.wins.iter().find(|(_, w)| w.overlay.mode == Mode::Update).map(|(id, _)| id);
            if let Some(id) = asked_in {
                app.wins.select(id);
            }
            crate::close_ask::request(app, Closing::Update);
            app.wins.select(was);
            return;
        }
    }
    redraw(app);
}

/// Starts the Setup held ready, if there is one (`close_ask` has no objection
/// left). The page is drawn again if it fails and the question had replaced it.
pub fn start_held(app: &mut App) {
    let Some(setup) = app.update.job.ready.take() else { return };
    start_setup(app, setup);
    if !app.quit && app.win().overlay.mode != Mode::Update {
        render(app);
    }
}

/// Starts Setup; on success Taser quits as closing the window does (Setup
/// refuses to install while Taser runs).
fn start_setup(app: &mut App, setup: Verified) {
    log!("update: Setup {} checked; starting it", setup.version);
    app.update.job.end(Phase::Starting);
    redraw(app);
    match setup.start() {
        Ok(()) => app.quit = true,
        Err(f) => {
            app.update.job.end(Phase::Failed(f.code()));
            redraw(app);
        }
    }
}

/// "Release page": the release's page on GitHub, in a new tab, in the
/// repository the check's answer named (`Repo::release_page`).
fn open_release_page(app: &mut App) {
    let page = app.update.latest.as_ref().map(|r| r.repo.release_page(r.version));
    overlay::close(app);
    let Some(page) = page else { return app.focus_after_switch() };
    if app.win().fullscreen.on() {
        crate::page_tools::leave_fullscreen(app);
    }
    if app.open_tab(&page, Placement::End, true).is_ok()
        && let Some(v) = app.active_view()
    {
        app.focus_view(v);
    }
}

/// The self-test's stand-in for a check that found `version` (in Taser's
/// own repository).
#[cfg(feature = "selftest")]
pub fn pretend_newer(app: &mut App, version: &str, notes: &str) {
    let repo = super::Repo::parse("UtkukaanSCK/Taser-Browser");
    app.update.latest =
        Version::parse(version).zip(repo).map(|(version, repo)| Release { version, notes: notes.to_string(), repo });
    app.update.job.stop();
    app.update.job = Job::default();
    sync_ui(app);
}

/// What the page would draw now: `state` and `error` (the self-test).
#[cfg(feature = "selftest")]
pub fn view_state(app: &App) -> (&'static str, &'static str) {
    app.update.job.view()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tao::dpi::LogicalSize;

    #[test]
    fn page_commands_are_a_closed_set_without_arguments() {
        let p = UpdateCmd::parse;
        assert_eq!(p("up-start", None), Some(UpdateCmd::Start));
        assert_eq!(p("up-cancel", None), Some(UpdateCmd::Cancel));
        assert_eq!(p("up-later", None), Some(UpdateCmd::Later));
        assert_eq!(p("up-page", None), Some(UpdateCmd::Page));
        for n in UpdateCmd::NAMES {
            assert!(p(n, None).is_some(), "{n}");
            assert_eq!(p(n, Some("")), None, "{n}");
            assert_eq!(p(n, Some("99.0.0")), None, "{n}");
        }
        for n in ["up-Start", "up-go", "up", "update", "up-start ", ""] {
            assert_eq!(p(n, None), None, "{n:?}");
        }
    }

    fn job(phase: Phase) -> Job {
        Job { phase, ..Job::default() }
    }

    #[test]
    fn the_page_is_told_the_phase() {
        assert_eq!(job(Phase::Idle).view(), ("idle", ""));
        assert_eq!(job(Phase::Downloading).view(), ("downloading", ""));
        let heard = Job { phase: Phase::Downloading, cancelling: true, ..Job::default() };
        assert_eq!(heard.view(), ("cancelling", ""));
        assert_eq!(job(Phase::Ready).view(), ("ready", ""));
        assert_eq!(job(Phase::Starting).view(), ("starting", ""));
        assert_eq!(job(Phase::Failed("gone")).view(), ("failed", "gone"));
    }

    #[test]
    fn a_failure_is_forgotten_but_nothing_under_way() {
        for (from, to) in [
            (Phase::Failed("gone"), Phase::Idle),
            (Phase::Failed("network"), Phase::Idle),
            (Phase::Idle, Phase::Idle),
            (Phase::Downloading, Phase::Downloading),
            (Phase::Ready, Phase::Ready),
            (Phase::Starting, Phase::Starting),
        ] {
            let mut j = job(from);
            j.forget_failure();
            assert_eq!(j.phase, to, "{from:?}");
        }
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "holds Setup through Windows sharing modes (#86)")]
    fn another_release_drops_a_failure_and_a_held_setup() {
        for (from, to) in [
            (Phase::Failed("gone"), Phase::Idle),
            (Phase::Ready, Phase::Idle),
            (Phase::Idle, Phase::Idle),
            (Phase::Downloading, Phase::Downloading),
            (Phase::Starting, Phase::Starting),
        ] {
            let mut j = job(from);
            j.release_changed();
            assert_eq!(j.phase, to, "{from:?}");
        }
        // A real held Setup is deleted with it.
        let profile = crate::store::tests::temp_dir("update-release-changed");
        let setup = download::keep(&profile, Version::parse("0.4.0").unwrap(), b"pretend setup").unwrap();
        let path = setup.path().to_path_buf();
        let mut j = Job { phase: Phase::Ready, ready: Some(setup), ..Job::default() };
        j.release_changed();
        assert!(j.ready.is_none() && j.phase == Phase::Idle);
        assert!(!path.exists(), "the old Setup is gone");
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    fn a_withdrawn_release_is_said_unless_an_update_runs() {
        for (from, to) in [
            (Phase::Idle, Phase::Failed("gone")),
            (Phase::Failed("network"), Phase::Failed("gone")),
            (Phase::Downloading, Phase::Downloading),
            (Phase::Ready, Phase::Ready),
            (Phase::Starting, Phase::Starting),
        ] {
            let mut j = job(from);
            j.withdrawn();
            assert_eq!(j.phase, to, "{from:?}");
        }
        assert_eq!(job(Phase::Idle).view(), ("idle", ""));
        let mut j = job(Phase::Idle);
        j.withdrawn();
        assert_eq!(j.view(), ("failed", "gone"), "what an open page draws");
    }

    #[test]
    fn only_the_running_update_takes_its_events() {
        let flag = || Some(Arc::new(AtomicBool::new(false)));
        assert!(Job { phase: Phase::Downloading, cancel: flag(), ..Job::default() }.running());
        assert!(!job(Phase::Downloading).running(), "no flag: not this update's");
        for p in [Phase::Idle, Phase::Ready, Phase::Starting, Phase::Failed("cancelled")] {
            assert!(!Job { phase: p, cancel: flag(), ..Job::default() }.running(), "{p:?}");
        }
    }

    #[test]
    fn stopping_sets_the_flag_and_ending_clears_it() {
        let mut j = Job { phase: Phase::Downloading, cancel: Some(Arc::new(AtomicBool::new(false))), ..Job::default() };
        let flag = j.cancel.clone().unwrap();
        assert!(j.stop());
        assert!(flag.load(Ordering::Relaxed) && j.cancelling && j.phase == Phase::Downloading);
        j.end(Phase::Failed("cancelled"));
        assert!(j.cancel.is_none() && !j.cancelling);
        assert!(!j.stop(), "nothing left to stop");
        assert!(!job(Phase::Idle).stop());
    }

    #[test]
    fn esc_cancels_a_download_and_closes_otherwise() {
        assert_eq!(esc_for(Phase::Downloading), Esc::Cancel);
        for p in [Phase::Idle, Phase::Ready, Phase::Starting, Phase::Failed("hash")] {
            assert_eq!(esc_for(p), Esc::Close, "{p:?}");
        }
    }

    #[test]
    fn an_elevated_taser_does_not_install() {
        assert!(installable_when(Some(false)));
        assert!(!installable_when(Some(true)));
        assert!(!installable_when(None), "unknown counts as elevated");
        // The page is told, and only `true` shows "Update".
        let view =
            View { current: "0.3.1", latest: "0.4.0".into(), notes: "", state: "idle", error: "", install: false };
        assert!(serde_json::to_string(&view).unwrap().ends_with(r#""install":false}"#));
    }

    #[test]
    fn update_downloads_starts_a_held_setup_or_waits() {
        assert_eq!(press_for(Phase::Idle), Press::Download);
        assert_eq!(press_for(Phase::Failed("network")), Press::Download);
        assert_eq!(press_for(Phase::Ready), Press::StartHeld);
        assert_eq!(press_for(Phase::Downloading), Press::Nothing, "one update at a time");
        assert_eq!(press_for(Phase::Starting), Press::Nothing);
    }

    #[test]
    fn a_finished_download_is_started_held_or_dropped() {
        use Failure::*;
        let d = Phase::Downloading;
        let ok: Result<(), Failure> = Ok(());
        // (result, phase, flag, quitting, page up) -> what happens
        let table = [
            (ok, d, Some(false), false, true, Next::Start),
            (ok, d, Some(false), false, false, Next::Ready),
            (ok, d, Some(true), false, true, Next::Cancelled),
            (ok, d, Some(false), true, true, Next::Cancelled),
            (ok, d, Some(false), true, false, Next::Cancelled),
            (Err(Cancelled), d, Some(false), false, true, Next::Cancelled),
            (Err(Network), d, Some(true), false, true, Next::Cancelled),
            (Err(Network), d, Some(false), false, true, Next::Fail("network")),
            (Err(Hash), d, Some(false), false, false, Next::Fail("hash")),
            (Err(Sums), d, Some(false), false, true, Next::Fail("sums")),
            // Fail closed: no running update to take it.
            (ok, d, None, false, true, Next::Stale),
            (ok, Phase::Idle, Some(false), false, true, Next::Stale),
            (ok, Phase::Ready, Some(false), false, true, Next::Stale),
            (ok, Phase::Failed("gone"), Some(false), false, true, Next::Stale),
            (Err(Network), Phase::Idle, None, false, true, Next::Stale),
        ];
        for (got, phase, flag, quitting, page, want) in table {
            assert_eq!(next(got, phase, flag, quitting, page), want, "{got:?} {phase:?} {flag:?} {quitting} {page}");
        }
    }

    fn parts(r: Rect) -> (f64, f64, f64, f64) {
        let (p, s) = (r.position.to_logical::<f64>(1.0), r.size.to_logical::<f64>(1.0));
        (p.x, p.y, s.width, s.height)
    }

    #[test]
    fn the_page_sits_under_the_strip_in_the_middle() {
        assert_eq!(parts(page_rect(LogicalSize::new(1200.0, 800.0), TopRows::NORMAL)), (370.0, 80.0, 460.0, 420.0));
        // A small window shrinks it to fit.
        let (x, y, w, h) = parts(page_rect(LogicalSize::new(570.0, 240.0), TopRows::NORMAL));
        assert_eq!((x, y, w, h), (55.0, 80.0, 460.0, 152.0));
        let (x, _, w, _) = parts(page_rect(LogicalSize::new(400.0, 600.0), TopRows::NORMAL));
        assert_eq!((x, w), (8.0, 384.0));
    }

    #[test]
    fn the_release_page_is_built_from_the_repository_and_the_version() {
        let v = Version::parse("0.4.0").unwrap();
        for (repo, want) in [
            ("UtkukaanSCK/Taser-Browser", "https://github.com/UtkukaanSCK/Taser-Browser/releases/tag/v0.4.0"),
            ("someone-else/new.name", "https://github.com/someone-else/new.name/releases/tag/v0.4.0"),
        ] {
            let page = super::super::Repo::parse(repo).unwrap().release_page(v);
            assert_eq!(page, want);
            assert!(crate::url::is_tab_url(&page));
        }
    }
}
