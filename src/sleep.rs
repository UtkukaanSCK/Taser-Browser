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
//! A grant saved in the profile is not asked for again, so a due tab is
//! suspended only once the profile has said that its site may not notify.
//! The list is read then, not kept: a permission changed later counts. A tab
//! whose site may notify, or whose list could not be read, stays awake and is
//! asked about again after the same time.
//!
//! No tab is suspended while a picture-in-picture window is open (`checked`):
//! the video's page has to keep running, and which tab that is cannot be told
//! from outside it (a frame of another origin hides it even from the page).
//! The window is looked for only when a tab is about to be suspended, and a
//! failed look counts as one that is open.
//!
//! `tick` runs at the end of every event-loop pass (`App::flush`), and `due`
//! says when the loop must wake for the next tab, so nothing polls.

use crate::app::{App, PageEvent, UserEvent};
use crate::native::PermissionSetting;
use crate::tabs::{Rest, Tab, TabId};
use crate::win::{Win, WinId};
use std::time::Instant;
use wry::WebView;

/// The pages that can sleep: web pages, not blank tabs, extensions' pages or
/// pages of Taser's own.
fn can_sleep(tab: &Tab) -> bool {
    tab.is_web() && (tab.url.starts_with("https://") || tab.url.starts_with("http://"))
}

/// Whether `tab` of `win` is in use, so that its time has not begun.
fn in_use(app: &App, win: &Win, tab: &Tab) -> bool {
    win.tabs.active() == Some(tab.id)
        // The pane beside the active one is on screen too.
        || win.panes.is_some_and(|p| p.holds(tab.id))
        || !can_sleep(tab)
        || tab.loading
        || tab.audible
        || tab.asked_permission
        // A restored tab not shown yet has no page to suspend.
        || !win.views.iter().any(|(id, _)| *id == tab.id)
        || crate::downloads::keeps_view(app, tab.id)
}

/// Whether the site of the page at `url` may show notifications, by the
/// profile's permission settings. An unreadable list (`None`) says it may:
/// a tab left awake costs memory, one put to sleep wrongly loses messages.
fn may_notify(list: Option<&[PermissionSetting]>, url: &str) -> bool {
    use crate::site_info::{ALLOW, NOTIFICATIONS, origin_of, perms_of};
    let Some(list) = list else { return true };
    origin_of(url).is_some_and(|origin| perms_of(list, &origin).contains(&(NOTIFICATIONS, ALLOW)))
}

/// Moves every tab of every window on to its state at `now`, suspending and
/// resuming pages to match.
pub fn tick(app: &mut App, now: Instant) {
    let after = app.sleep_after();
    let mut changes: Vec<(WinId, TabId, Rest)> = Vec::new();
    let mut due: Option<Instant> = None;
    for (win_id, win) in app.wins.iter() {
        for tab in win.tabs.iter() {
            let rest = tab.rest.advance(after, in_use(app, win, tab), now);
            due = [due, rest.due(after)].into_iter().flatten().min();
            if rest != tab.rest {
                changes.push((win_id, tab.id, rest));
            }
        }
    }
    app.sleep_due = due;
    for (win_id, id, rest) in changes {
        apply(app, win_id, id, rest);
    }
}

fn apply(app: &mut App, win_id: WinId, id: TabId, rest: Rest) {
    let proxy = app.proxy().clone();
    let Some((_, win)) = app.wins.iter_mut().find(|(i, _)| *i == win_id) else { return };
    let Some(tab) = win.tabs.get_mut(id) else { return };
    let was = std::mem::replace(&mut tab.rest, rest);
    let Some((_, view)) = win.views.iter().find(|(v, _)| *v == id) else { return };
    if rest == Rest::Checking {
        crate::native::site_permissions(view, move |list| {
            let _ = proxy.send_event(UserEvent::Page(id, PageEvent::SleepCheck(list)));
        });
    } else if was == Rest::Asleep {
        crate::native::resume(view);
    }
}

/// The profile's permission settings, asked for when tab `id` of the current
/// window came due: its page is suspended unless its site may notify.
pub fn checked(app: &mut App, id: TabId, list: Option<&[PermissionSetting]>, now: Instant) {
    let win = app.win();
    let Some(tab) = win.tabs.get(id).filter(|t| t.rest == Rest::Checking) else { return };
    // The tab may have been used since the question.
    let (used, notifies) = (in_use(app, win, tab), may_notify(list, &tab.url));
    let floating = !used
        && !notifies
        && win.views.iter().find(|(v, _)| *v == id).is_none_or(|(_, view)| crate::native::floating_window_open(view));
    #[cfg(feature = "selftest")]
    let kept_floating = floating.then_some(id);
    let used = used || floating;
    let next = if used {
        Rest::Awake
    } else if notifies {
        Rest::Unused(now)
    } else {
        Rest::Asleep
    };
    #[cfg(feature = "selftest")]
    if !used && notifies && list.is_some() {
        app.kept_to_notify = Some(id);
    }
    #[cfg(feature = "selftest")]
    if kept_floating.is_some() {
        app.kept_floating = kept_floating;
    }
    let proxy = app.proxy().clone();
    let win = app.win_mut();
    let Some(tab) = win.tabs.get_mut(id) else { return };
    tab.rest = next;
    if next == Rest::Asleep
        && let Some((_, view)) = win.views.iter().find(|(v, _)| *v == id)
        && crate::native::suspend(view, id, &proxy).is_err()
    {
        tab.rest = Rest::Unused(now);
    }
}

/// Resumes a tab's page for something to be done in it while it is not the
/// shown one, and starts its time over.
pub fn wake(tab: &mut Tab, view: &WebView) {
    crate::native::resume(view);
    tab.rest = Rest::Awake;
}

/// Wakes the sleeping tabs of every window that are on `origin`.
pub fn wake_site(app: &mut App, origin: &str) {
    for (_, win) in app.wins.iter_mut() {
        for (id, view) in &win.views {
            let Some(tab) = win.tabs.get_mut(*id).filter(|t| t.rest == Rest::Asleep) else { continue };
            if crate::site_info::origin_of(&tab.url).as_deref() == Some(origin) {
                wake(tab, view);
            }
        }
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
        if let Some(ms) = std::env::var("XB_PROBE_SLEEP").ok().and_then(|s| s.parse().ok()) {
            return Some(std::time::Duration::from_millis(ms));
        }
        #[cfg(feature = "selftest")]
        if let Some(after) = self.sleep_after_override {
            // The self-test cannot wait minutes; "off" still means off.
            return self.settings.value.sleep_tabs.after().map(|_| after);
        }
        self.settings.value.sleep_tabs.after()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::site_info::{ALLOW, BLOCK, NOTIFICATIONS};

    #[test]
    fn a_site_may_notify_only_by_its_own_allow() {
        let list = |kind, state| vec![(kind, "https://example.com/".to_string(), state)];
        let url = "https://example.com/chat?x=1";
        assert!(may_notify(Some(&list(NOTIFICATIONS, ALLOW)), url));
        assert!(!may_notify(Some(&list(NOTIFICATIONS, BLOCK)), url));
        assert!(!may_notify(Some(&list(3, ALLOW)), url), "another permission");
        assert!(!may_notify(Some(&list(NOTIFICATIONS, ALLOW)), "https://example.org/"), "another site");
        assert!(!may_notify(Some(&list(NOTIFICATIONS, ALLOW)), "http://example.com/"), "another scheme");
        assert!(!may_notify(Some(&[]), url));
        assert!(may_notify(None, url), "unreadable: stays awake");
    }
}
