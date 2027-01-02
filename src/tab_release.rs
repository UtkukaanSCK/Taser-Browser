//! Long-asleep tabs: a sleeping page (`sleep`) is out of the RAM but Windows
//! still keeps all of its memory for it, so once a tab has slept for `AFTER`
//! its webview is closed, if nothing in it is lost by that. The tab stays in
//! the strip and its page is loaded again, scrolled to where it was, when the
//! tab is selected, as a restored tab's is (`App::sync_visibility`).
//!
//! Nothing is lost only in a page the user has not clicked or typed in since
//! it loaded (`navigator.userActivation`, which a press in any frame sets),
//! that no other page opened and that has nothing to go back or forward to.
//! The page is asked at the end of that time, for which it is woken a moment;
//! `may_go` has what Taser itself knows. A page that must stay sleeps on, and
//! is not asked again until it has been used and has slept as long again.
//!
//! `tick` runs after `sleep::tick` and adds its next time to `App::sleep_due`.

use crate::app::{App, PageEvent, UserEvent};
use crate::tabs::{Rest, Tab, TabId};
use crate::win::{Win, WinId};
use std::time::{Duration, Instant};

/// How long a tab sleeps before its page is closed.
const AFTER: Duration = Duration::from_secs(60 * 60);

/// How long the woken page has to answer, before it sleeps on.
const ANSWER: Duration = Duration::from_secs(5);

/// How far down the page is scrolled, or -1: it must stay. Run without a user
/// gesture, which would itself count as the user's.
const ASK_JS: &str = "(() => { try { return navigator.userActivation.hasBeenActive || window.opener ? -1 \
    : Math.max(0, Math.round(scrollY)) } catch { return -1 } })()";

/// How far a sleeping tab is on the way to having its page closed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Release {
    /// It does not sleep, or sleeps without a page.
    #[default]
    No,
    /// Asleep since then.
    Waiting(Instant),
    /// Its page was woken and asked then.
    Asked(Instant),
    /// It sleeps on until it is used.
    Kept,
}

impl Release {
    fn advance(self, asleep: bool, after: Duration, now: Instant) -> Release {
        if !asleep {
            return Release::No;
        }
        match self {
            Release::No => Release::Waiting(now),
            Release::Waiting(since) if now.saturating_duration_since(since) >= after => Release::Asked(now),
            Release::Asked(at) if now.saturating_duration_since(at) >= ANSWER => Release::Kept,
            other => other,
        }
    }

    fn due(self, after: Duration) -> Option<Instant> {
        match self {
            Release::Waiting(since) => since.checked_add(after),
            Release::Asked(at) => at.checked_add(ANSWER),
            Release::No | Release::Kept => None,
        }
    }
}

/// Whether loading `tab`'s address again gives what it shows, as far as Taser
/// knows. A pinned tab is one to come back to at once, a muted one would
/// sound again, and a container's session cookies may go with its last page.
fn may_go(tab: &Tab) -> bool {
    tab.is_web()
        && tab.rest == Rest::Asleep
        && !tab.pinned()
        && !tab.muted
        && !tab.reading
        && !tab.can_back
        && !tab.can_forward
        && tab.container.is_none()
        && tab.address_is_whole()
        && tab.address() == tab.page_url
}

/// Whether the normal profile has another page open than the one to go:
/// its session cookies may end with its last one, and what is done to the
/// profile goes through a page (`App::content_view`).
fn another_page(app: &App) -> bool {
    let open =
        |w: &Win| w.page_views().filter(|(id, _)| w.tabs.get(*id).is_some_and(|t| t.container.is_none())).count();
    app.wins.iter().filter(|(_, w)| !w.private).map(|(_, w)| open(w)).sum::<usize>() > 1
}

fn after(app: &App) -> Duration {
    #[cfg(feature = "selftest")]
    if let Some(after) = app.release_after_override {
        return after;
    }
    let _ = app;
    AFTER
}

/// Moves every tab on to its state at `now`, asking the pages that are due.
pub fn tick(app: &mut App, now: Instant) {
    let after = after(app);
    let mut changes: Vec<(WinId, TabId, Release)> = Vec::new();
    for (win_id, win) in app.wins.iter().filter(|(_, w)| !w.private) {
        for tab in win.tabs.iter() {
            let next = tab.release.advance(tab.rest == Rest::Asleep, after, now);
            if next != tab.release {
                changes.push((win_id, tab.id, next));
            }
        }
    }
    for (win_id, id, next) in changes {
        apply(app, win_id, id, next, now);
    }
    let due = app.wins.iter().flat_map(|(_, w)| w.tabs.iter()).filter_map(|t| t.release.due(after)).min();
    app.sleep_due = [app.sleep_due, due].into_iter().flatten().min();
}

fn apply(app: &mut App, win_id: WinId, id: TabId, next: Release, now: Instant) {
    let another = another_page(app);
    let proxy = app.proxy().clone();
    let Some((_, win)) = app.wins.iter_mut().find(|(i, _)| *i == win_id) else { return };
    let Some(tab) = win.tabs.get_mut(id) else { return };
    let was = std::mem::replace(&mut tab.release, next);
    let Some((_, view)) = win.views.iter().find(|(v, _)| *v == id) else { return };
    match next {
        Release::Asked(_) if another && may_go(tab) => {
            crate::native::resume(view);
            crate::native::run_without_gesture(view, ASK_JS, move |scroll| {
                let scroll = scroll.and_then(|v| u32::try_from(v.as_i64()?).ok());
                let _ = proxy.send_event(UserEvent::Page(id, PageEvent::ReleaseCheck(scroll)));
            });
        }
        // Not even asked: it sleeps as it did.
        Release::Asked(_) => tab.release = Release::Kept,
        Release::Kept if matches!(was, Release::Asked(_)) => sleep_on(tab, view, &proxy, now),
        _ => {}
    }
}

/// Puts a page that was woken to be asked back to sleep.
fn sleep_on(tab: &mut Tab, view: &wry::WebView, proxy: &crate::native::Proxy, now: Instant) {
    tab.release = Release::Kept;
    if crate::native::suspend(view, tab.id, proxy).is_err() {
        crate::sleep::refused(tab, now);
    }
}

/// The page of tab `id` of the current window answered: it is closed if it
/// gave its `scroll`, and sleeps on if not. Nothing happens if the tab was
/// used meanwhile.
pub fn answered(app: &mut App, id: TabId, scroll: Option<u32>, now: Instant) {
    let another = another_page(app);
    let proxy = app.proxy().clone();
    let win = app.win_mut();
    let Some(tab) = win.tabs.get_mut(id) else { return };
    if tab.rest != Rest::Asleep || !matches!(tab.release, Release::Asked(_)) {
        return;
    }
    let Some(at) = win.views.iter().position(|(v, _)| *v == id) else { return };
    let Some(scroll) = scroll.filter(|_| another && may_go(tab)) else {
        return sleep_on(tab, &win.views[at].1, &proxy, now);
    };
    tab.release = Release::No;
    tab.rest = Rest::Awake;
    tab.scroll_to = (scroll > 0).then(|| (tab.page_url.clone(), scroll));
    let (_, view) = win.views.remove(at);
    // What was kept for the webview, as when the tab closes (`App::close_tab`).
    crate::full_page::forget_view(app, id, None);
    crate::privacy::forget(id);
    crate::native::forget_gpc(id);
    crate::page_tools::forget_tab(id);
    crate::downloads::forget_tab(app, id);
    drop(view);
}

/// Tab `id` of the current window has loaded: a page that was closed here is
/// scrolled to where it was, unless the user has scrolled it already.
pub fn loaded(app: &mut App, id: TabId) {
    let Some(tab) = app.win_mut().tabs.get_mut(id) else { return };
    let Some((url, scroll)) = tab.scroll_to.take() else { return };
    if tab.page_url == url
        && let Some(view) = app.view(id)
    {
        crate::native::run_without_gesture(view, &format!("scrollY || scrollTo(0, {scroll})"), |_| {});
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::{Placement, Tabs};

    #[test]
    fn a_tab_is_asked_once_after_its_time_asleep() {
        let t0 = Instant::now();
        let step = |r: Release, asleep, at| r.advance(asleep, AFTER, t0 + at);
        assert_eq!(step(Release::No, false, AFTER), Release::No, "awake");
        let waiting = step(Release::No, true, Duration::ZERO);
        assert_eq!(waiting, Release::Waiting(t0));
        assert_eq!(waiting.due(AFTER), Some(t0 + AFTER));
        assert_eq!(step(waiting, true, AFTER / 2), waiting);
        assert_eq!(step(waiting, false, AFTER), Release::No, "used in time");
        let asked = step(waiting, true, AFTER);
        assert_eq!(asked, Release::Asked(t0 + AFTER));
        assert_eq!(asked.due(AFTER), Some(t0 + AFTER + ANSWER));
        assert_eq!(step(asked, true, AFTER + ANSWER), Release::Kept, "no answer");
        assert_eq!(step(Release::Kept, true, AFTER * 9), Release::Kept, "not asked again");
        assert_eq!(Release::Kept.due(AFTER), None);
        assert_eq!(step(Release::Kept, false, AFTER * 9), Release::No, "used: from the start");
    }

    #[test]
    fn only_a_page_its_address_brings_back_may_go() {
        let tab = |change: fn(&mut Tab)| {
            let mut tabs = Tabs::new();
            let id = tabs.add("https://example.com/", Placement::End);
            let tab = tabs.get_mut(id).unwrap();
            tab.page_url = "https://example.com/".into();
            tab.rest = Rest::Asleep;
            change(tab);
            may_go(tab)
        };
        assert!(tab(|_| {}));
        assert!(!tab(|t| t.rest = Rest::Awake));
        assert!(!tab(|t| t.can_back = true));
        assert!(!tab(|t| t.can_forward = true));
        assert!(!tab(|t| t.muted = true));
        assert!(!tab(|t| t.reading = true));
        assert!(!tab(|t| t.page_url = "https://example.com/other".into()), "typed, not loaded");
    }
}
