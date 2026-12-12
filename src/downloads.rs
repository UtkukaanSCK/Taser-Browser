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

#[derive(Debug)]
pub enum Event {
    /// A download began (WebView2 shows its flyout by itself).
    Started,
    /// The user paused it: it no longer counts as running. Not an end, so
    /// not a failure.
    Paused,
    /// A paused or stopped download runs again (the user resumed it, or
    /// WebView2 did). WebView2 sends no new start for it. A failure counted
    /// for it stays.
    Resumed,
    /// It ended: completed (`ok`) or stopped (interrupted, or cancelled).
    /// `was_paused`: a pause was counted for it and no resume, so it is not
    /// counted as running any more. `file` is where it was saved.
    Finished { ok: bool, file: Option<PathBuf>, was_paused: bool },
}

#[derive(Debug, Default)]
pub struct Downloads {
    /// Downloads begun this session.
    pub started: u32,
    /// Running right now: not done, not paused.
    pub active: u32,
    pub completed: u32,
    pub failed: u32,
    /// The file of the last completed one.
    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    pub last_file: Option<PathBuf>,
}

impl Downloads {
    fn apply(&mut self, ev: Event) {
        match ev {
            Event::Started => {
                self.started += 1;
                self.active += 1;
            }
            Event::Paused => self.active = self.active.saturating_sub(1),
            Event::Resumed => self.active += 1,
            Event::Finished { ok, file, was_paused } => {
                if !was_paused {
                    self.active = self.active.saturating_sub(1);
                }
                if ok {
                    self.completed += 1;
                    self.last_file = file;
                } else {
                    self.failed += 1;
                }
            }
        }
    }
}

pub fn on_event(app: &mut App, ev: Event) {
    app.downloads.apply(ev);
    sync_ui(app);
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

    fn counts(d: &Downloads) -> (u32, u32, u32, u32) {
        (d.started, d.active, d.completed, d.failed)
    }

    fn finished(ok: bool, was_paused: bool) -> Event {
        Event::Finished { ok, file: None, was_paused }
    }

    #[test]
    fn a_pause_stops_counting_it_as_running_and_is_no_failure() {
        let mut d = Downloads::default();
        d.apply(Event::Started);
        d.apply(Event::Paused);
        assert_eq!(counts(&d), (1, 0, 0, 0));
    }

    #[test]
    fn a_resume_counts_it_as_running_again() {
        let mut d = Downloads::default();
        d.apply(Event::Started);
        d.apply(Event::Paused);
        d.apply(Event::Resumed);
        assert_eq!(counts(&d), (1, 1, 0, 0));
        d.apply(finished(true, false));
        assert_eq!(counts(&d), (1, 0, 1, 0));
    }

    #[test]
    fn a_cancel_while_paused_is_failed_without_a_second_decrement() {
        let mut d = Downloads::default();
        d.apply(Event::Started);
        d.apply(Event::Started);
        d.apply(Event::Paused);
        d.apply(finished(false, true));
        assert_eq!(counts(&d), (2, 1, 0, 1), "the other download still runs");
    }

    #[test]
    fn a_completion_while_paused_counts_as_completed_without_a_second_decrement() {
        let mut d = Downloads::default();
        d.apply(Event::Started);
        d.apply(Event::Started);
        d.apply(Event::Paused);
        d.apply(finished(true, true));
        assert_eq!(counts(&d), (2, 1, 1, 0), "the other download still runs");
    }

    #[test]
    fn a_failed_download_that_runs_again_and_completes_keeps_its_failure() {
        let mut d = Downloads::default();
        d.apply(Event::Started);
        d.apply(Event::Started);
        d.apply(finished(false, false));
        d.apply(Event::Resumed);
        d.apply(finished(true, false));
        assert_eq!(counts(&d), (2, 1, 1, 1), "the other download still runs");
    }

    #[test]
    fn a_cancel_while_running_is_failed_and_no_longer_running() {
        let mut d = Downloads::default();
        d.apply(Event::Started);
        d.apply(finished(false, false));
        assert_eq!(counts(&d), (1, 0, 0, 1));
    }

    #[test]
    fn the_running_count_never_goes_below_zero() {
        let mut d = Downloads::default();
        d.apply(Event::Paused);
        d.apply(finished(false, false));
        assert_eq!(d.active, 0);
    }
}
