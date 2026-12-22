//! Sleeping tabs: a tab left unused for the time the setting says has its
//! page suspended (`native::suspend`), and is resumed when it is used again.
//! What the page holds stays; its scripts and timers stop meanwhile.
//!
//! A tab is in use, and its time starts over, while it is the active tab of
//! its window, is not a web page (`http`, `https`), is loading, plays sound
//! (muted or not), has a download under way or has asked for a permission
//! (`Tab::asked_permission`). WebView2 refuses the rest it must keep running;
//! a refused tab is asked again after the same time.
//!
//! `tick` runs at the end of every event-loop pass (`App::flush`), and `due`
//! says when the loop must wake for the next tab, so nothing polls.

use crate::app::App;
use crate::tabs::{Rest, Tab, TabId};
use crate::win::WinId;
use std::time::Instant;

/// The pages that can sleep: web pages, not blank tabs, extensions' pages or
/// pages of Taser's own.
fn can_sleep(tab: &Tab) -> bool {
    tab.is_web() && (tab.url.starts_with("https://") || tab.url.starts_with("http://"))
}

/// Moves every tab of every window on to its state at `now`, suspending and
/// resuming pages to match.
pub fn tick(app: &mut App, now: Instant) {
    let after = app.sleep_after();
    let mut changes: Vec<(WinId, TabId, Rest)> = Vec::new();
    let mut due: Option<Instant> = None;
    for (win_id, win) in app.wins.iter() {
        for tab in win.tabs.iter() {
            let in_use = win.tabs.active() == Some(tab.id)
                || !can_sleep(tab)
                || tab.loading
                || tab.audible
                || tab.asked_permission
                // A restored tab not shown yet has no page to suspend.
                || !win.views.iter().any(|(id, _)| *id == tab.id)
                || crate::downloads::keeps_view(app, tab.id);
            let rest = tab.rest.advance(after, in_use, now);
            due = [due, rest.due(after)].into_iter().flatten().min();
            if rest != tab.rest {
                changes.push((win_id, tab.id, rest));
            }
        }
    }
    app.sleep_due = due;
    for (win_id, id, rest) in changes {
        apply(app, win_id, id, rest, now);
    }
}

fn apply(app: &mut App, win_id: WinId, id: TabId, rest: Rest, now: Instant) {
    let after = app.sleep_after();
    let proxy = app.proxy().clone();
    let Some((_, win)) = app.wins.iter_mut().find(|(i, _)| *i == win_id) else { return };
    let Some(tab) = win.tabs.get_mut(id) else { return };
    let was = std::mem::replace(&mut tab.rest, rest);
    let Some((_, view)) = win.views.iter().find(|(v, _)| *v == id) else { return };
    if rest == Rest::Asleep {
        if crate::native::suspend(view, id, &proxy).is_err() {
            tab.rest = Rest::Unused(now);
            app.sleep_due = [app.sleep_due, tab.rest.due(after)].into_iter().flatten().min();
        }
    } else if was == Rest::Asleep {
        crate::native::resume(view);
    }
}

/// WebView2 did not suspend the tab after all: it is asked again once the
/// same time has passed.
pub fn refused(tab: &mut Tab, now: Instant) {
    if tab.rest == Rest::Asleep {
        tab.rest = Rest::Unused(now);
    }
}

impl App {
    /// How long a tab is unused before it sleeps; None: tabs do not sleep.
    pub fn sleep_after(&self) -> Option<std::time::Duration> {
        #[cfg(feature = "selftest")]
        if let Some(after) = self.sleep_after_override {
            // The self-test cannot wait minutes; "off" still means off.
            return self.settings.value.sleep_tabs.after().map(|_| after);
        }
        self.settings.value.sleep_tabs.after()
    }
}
