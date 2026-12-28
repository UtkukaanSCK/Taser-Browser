//! The work of ending a run: what has to be on the disk, and what the user
//! asked to have cleared.
//!
//! It runs for a quit the user asked for, and when Windows ends the session
//! (a sign-out, a shutdown, an installer's Restart Manager). In the second
//! case tao answers `WM_ENDSESSION` by ending its loop and then the process
//! (`std::process::exit`), so `Event::LoopDestroyed` is the last thing Taser
//! runs, and Windows gives it only a few seconds. A cancelled sign-out
//! (`wParam` FALSE) does not reach Taser at all, and Taser never holds one
//! up: tao leaves `WM_QUERYENDSESSION` to `DefWindowProc`, which agrees.
//!
//! One case stays out of reach: a `WM_ENDSESSION` that arrives while the
//! event handler is itself waiting on messages (a quit's own clear, a webview
//! being made) does not come as `LoopDestroyed`, and tao ends the process
//! inside that wait.

use std::time::{Duration, Instant};

use crate::app::App;
use crate::exit_log::{End, Fatal};
use crate::{exit_clear, import, screenshot, session, update};

/// Longest the work may take once Windows has said the session is ending.
/// Windows calls a program hung, and may kill it, after about 5 seconds.
const SESSION_END: Duration = Duration::from_secs(4);

/// Longest each file written in the background is waited for.
const FLUSH: Duration = Duration::from_secs(2);

/// How long the steps of the work may wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waits {
    /// Each step has its own limit and no other: a quit, and a start.
    PerStep,
    /// Windows is ending the process: every wait is over by `until`, and
    /// nothing that could run past it is begun.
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

/// Does the work. Safe to call again: what must happen once does.
pub fn run(app: &mut App, waits: Waits) {
    // An update under way stops; its download is not run.
    update::page::on_quit(app);
    // Last save, while every tab is still there.
    session::save_at_exit(app, waits);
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
