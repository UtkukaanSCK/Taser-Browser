//! The work of ending a run: what has to be on the disk, and what the user
//! asked to have cleared.
//!
//! It runs for a quit the user asked for, and when Windows ends the session
//! (a sign-out, a shutdown, an installer's Restart Manager). In the second
//! case tao answers `WM_ENDSESSION` by ending its loop and then the process
//! (`std::process::exit`), so `Event::LoopDestroyed` is the last thing Taser
//! runs, and Windows gives it only a few seconds. tao ignores a cancelled
//! sign-out (`wParam` FALSE), and Taser never holds one up: tao leaves
//! `WM_QUERYENDSESSION` to `DefWindowProc`, which agrees.
//!
//! One case stays out of reach: a `WM_ENDSESSION` that arrives while the
//! event handler is itself waiting on messages (a quit's own clear, a webview
//! being made). The handler is taken then, so tao panics where it would have
//! called it with `LoopDestroyed`, and a release build (`panic = "abort"`)
//! crashes. What was to be cleared stays owed.
//!
//! The work is done once, and ends the run: see [`hears`].

use std::time::{Duration, Instant};

use tao::event::Event;

use crate::app::App;
use crate::exit_log::{End, Fatal};
use crate::{exit_clear, import, screenshot, session, update};

/// Longest the work waits, in all, once Windows has said the session is ending.
/// Windows calls a program hung, and may kill it, after about 5 seconds.
const SESSION_END: Duration = Duration::from_secs(4);

/// Longest each file written in the background is waited for.
const FLUSH: Duration = Duration::from_secs(2);

/// How long the steps of the work may wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waits {
    /// Each step has its own limit and no other: a quit, and a start.
    PerStep,
    /// Windows is ending the process: waiting for a thread that writes, or
    /// for WebView2, is over by `until`, and no webview is made. The file
    /// work done on this thread (emptying the session, removing an import's
    /// copy) is not bounded.
    SessionEnd { until: Instant },
}

impl Waits {
    /// How long to wait now, in a step that on its own would wait `own`.
    pub fn cap(self, own: Duration) -> Duration {
        self.cap_at(own, Instant::now())
    }

    fn cap_at(self, own: Duration, now: Instant) -> Duration {
        match self {
            Waits::PerStep => own,
            Waits::SessionEnd { until } => own.min(until.saturating_duration_since(now)),
        }
    }
}

/// When the event loop is over: how the log calls this end, and, if the work
/// has not been done yet, how long it may take.
pub fn loop_over(fatal: Option<Fatal>, quit: bool, now: Instant) -> (End, Option<Waits>) {
    match fatal {
        // An error asks for a quit too: the work ran in that pass of the loop.
        Some(fatal) => (End::Failed(fatal.key()), None),
        None if quit => (End::Quit, None),
        // Nothing of Taser's asked for this.
        None => (End::ByWindows, Some(Waits::SessionEnd { until: now + SESSION_END })),
    }
}

/// Whether the event loop's handler still acts on `event`: not once the work
/// of ending the run is done (`worked`). tao goes on delivering what was
/// posted while that work waited on messages (a page's visit or icon, a new
/// title), and none of it may be recorded or written after a clear. Only the
/// loop's own end is still acted on.
pub fn hears<T>(worked: bool, event: &Event<'_, T>) -> bool {
    !worked || matches!(event, Event::LoopDestroyed)
}

/// Does the work. Safe to call again: what must happen once does.
pub fn run(app: &mut App, waits: Waits) {
    // An update under way stops; its download is not run.
    update::page::on_quit(app);
    // Last save, while every tab is still there.
    session::save_at_exit(app, waits);
    // With something to clear the waits can be long: the windows go first.
    if exit_clear::due_at_exit(app).any() {
        for (_, w) in app.wins.iter() {
            w.window.set_visible(false);
        }
    }
    // Before the clear: should that be cut short, these are on the disk.
    if !app.history.flush_now(waits.cap(FLUSH)) {
        log!("history not fully written at exit");
    }
    if !app.icons.flush_now(waits.cap(FLUSH)) {
        log!("site icons not fully written at exit");
    }
    if !screenshot::flush_now(waits.cap(FLUSH)) {
        log!("screenshot not fully written at exit");
    }
    // Before a clear on exit, so that nothing is still copying history.
    import::on_quit(app, waits);
    exit_clear::at_exit(app, waits);
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    /// tao delivers what was posted while the quit's work waited on messages
    /// even after `ControlFlow::Exit`. A visit among it must not reach the
    /// history that was just cleared.
    #[cfg(windows)]
    #[test]
    fn what_arrives_after_the_quits_work_is_not_recorded() {
        use tao::event_loop::ControlFlow;
        use tao::platform::run_return::EventLoopExtRunReturn;

        const QUIT: &str = "quit";
        let dir = crate::store::tests::temp_dir("quit-late");
        let mut history = crate::history::History::new(Some(&dir));
        history.preload();
        let mut events = crate::native::test_event_loop();
        let proxy = events.create_proxy();
        assert!(proxy.send_event(QUIT).is_ok());
        let (mut worked, mut turned_away) = (false, 0);
        events.run_return(|event, _, flow| {
            if !hears(worked, &event) {
                turned_away += usize::from(matches!(event, Event::UserEvent(_)));
                return;
            }
            *flow = ControlFlow::Wait;
            match event {
                Event::UserEvent(QUIT) => {
                    // A page reports a visit while the clear waits.
                    assert!(proxy.send_event("https://late.example/").is_ok());
                    crate::native::pump_until(Duration::from_millis(100), &|| false);
                    history.clear();
                    assert!(history.flush_now(5 * SECOND));
                    worked = true;
                    *flow = ControlFlow::Exit;
                }
                Event::UserEvent(url) => history.record(url, "Late", true),
                _ => {}
            }
        });
        assert_eq!(history.pages(), 0, "recorded after the clear");
        assert_eq!(turned_away, 1, "tao did deliver the late visit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_quit_that_was_asked_for_leaves_no_work() {
        let now = Instant::now();
        assert_eq!(loop_over(None, true, now), (End::Quit, None));
        for fatal in [Fatal::BrowserDied, Fatal::UiFailed] {
            assert_eq!(loop_over(Some(fatal), true, now), (End::Failed(fatal.key()), None));
        }
    }

    #[test]
    fn an_end_taser_did_not_ask_for_has_its_work_still_to_do() {
        let now = Instant::now();
        let (end, waits) = loop_over(None, false, now);
        assert_eq!(end, End::ByWindows);
        assert_eq!(waits, Some(Waits::SessionEnd { until: now + SESSION_END }));
        // Less than the 5 seconds after which Windows calls a program hung.
        assert!(SESSION_END < Duration::from_secs(5));
    }

    #[test]
    fn a_step_of_a_quit_waits_its_own_time() {
        assert_eq!(Waits::PerStep.cap_at(5 * SECOND, Instant::now()), 5 * SECOND);
    }

    #[test]
    fn at_the_end_of_a_session_all_steps_share_one_deadline() {
        let now = Instant::now();
        let waits = Waits::SessionEnd { until: now + 3 * SECOND };
        assert_eq!(waits.cap_at(2 * SECOND, now), 2 * SECOND, "never more than its own");
        assert_eq!(waits.cap_at(5 * SECOND, now), 3 * SECOND, "never past the deadline");
        assert_eq!(waits.cap_at(5 * SECOND, now + 2 * SECOND), SECOND);
        assert_eq!(waits.cap_at(5 * SECOND, now + 9 * SECOND), Duration::ZERO);
    }
}
