//! The Back and Forward buttons' lists (right click, Shift+F10 or the Menu
//! key on either): the pages of the tab's own history on that side, nearest
//! first, drawn in the overlay's menu (`ui/js/menu.js`).
//!
//! WebView2 has no call for a tab's history, so it is read over the DevTools
//! protocol each time a list is asked for. The answer comes later: it is
//! shown only if nothing else opened or closed meanwhile and the tab is still
//! the active one. The page picks a row by its number alone; which entry that
//! is stays here, and dies with the list.

use crate::app::{App, UserEvent};
use crate::native;
use crate::overlay::{self, Mode, Opener};
use crate::tabs::TabId;
use crate::top_rows::TopRows;
use crate::{history, i18n, url};
use serde::{Deserialize, Serialize};
use wry::Rect;

/// Most rows a list has.
pub const ROWS_MAX: usize = 15;
/// Longest history reply read (bytes of JSON): the titles and addresses in it
/// are the sites', and it is read on the UI thread.
const REPLY_MAX: usize = 4 * 1024 * 1024;
/// Size of the list (logical px); must match overlay.html.
const LIST_W: f64 = 320.0;
const ROW_H: f64 = 32.0;
/// Paddings and border.
const LIST_PAD: f64 = 10.0;
/// Gap to the window's edges.
const EDGE: f64 = 8.0;

/// Which button's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Back,
    Forward,
}

impl Side {
    fn opener(self) -> Opener {
        match self {
            Self::Back => Opener::Back,
            Self::Forward => Opener::Forward,
        }
    }
}

/// Where a row leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Goal {
    /// The page under the reader view: only the reader is left.
    Page,
    /// The history entry with this DevTools id.
    Entry(i64),
}

/// The list a window waits for or shows (`Overlay::nav`); dropped when
/// anything closes it or takes its place.
#[derive(Debug)]
pub struct NavList {
    ask: u32,
    tab: TabId,
    side: Side,
    x: u16,
    /// A row each; empty while the answer is awaited.
    goals: Vec<Goal>,
}

/// WebView2's answer to the request numbered `ask`.
#[derive(Debug)]
pub struct Answer {
    ask: u32,
    history: Option<History>,
}

/// `Page.getNavigationHistory`, as far as it is used.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct History {
    current_index: usize,
    entries: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    id: i64,
    url: String,
    #[serde(default)]
    title: String,
}

/// What the page draws of a row.
#[derive(Debug, PartialEq, Eq, Serialize)]
struct Row {
    /// Title, or the address of a page without one.
    t: String,
    /// The address, for the tooltip; empty for a blank page.
    u: String,
}

impl Row {
    fn new(entry: &Entry) -> Self {
        let u = history::clean_title(&url::display_url(&entry.url));
        // A line separator would start a second line in the tooltip; a title
        // with nothing to see in it is no title.
        let title = entry.title.replace(['\u{2028}', '\u{2029}'], " ");
        let title = history::clean_title(&title);
        let unseen = entry.url == url::BLANK
            || title.chars().all(|c| crate::tabs::is_unseen(c) || crate::downloads::is_unseen(c));
        let title = if unseen { String::new() } else { title };
        let t = match (title.is_empty(), u.is_empty()) {
            (false, _) => title,
            (true, false) => u.clone(),
            (true, true) => i18n::t("strip.new-tab").to_string(),
        };
        Self { t, u }
    }
}

/// The rows on `side` of the current entry, nearest first. With the reader
/// view up (`reader`), Back's first is the page under it, as the button's is.
/// Taser's own pages are never offered.
fn rows(history: &History, side: Side, reader: bool) -> Vec<(Goal, Row)> {
    let at = history.current_index;
    let Some(here) = history.entries.get(at) else { return Vec::new() };
    let entry = |e: &Entry| (!crate::ui::is_ui_url(&e.url)).then(|| (Goal::Entry(e.id), Row::new(e)));
    match side {
        Side::Back => {
            let page = reader.then(|| (Goal::Page, Row::new(here)));
            page.into_iter().chain(history.entries.iter().take(at).rev().filter_map(entry)).take(ROWS_MAX).collect()
        }
        Side::Forward => history.entries.iter().skip(at + 1).filter_map(entry).take(ROWS_MAX).collect(),
    }
}

/// A button's list was asked for, with its left edge at `x` (CSS px of the
/// strip): asks WebView2 for the active tab's history.
pub fn ask(app: &mut App, side: Side, x: u16) {
    overlay::close(app);
    let Some(tab) = app.win().tabs.active() else { return };
    let ask = app.win().overlay.nav_asks.wrapping_add(1);
    // The page's own view, not the reader's, which has no history.
    let Some(view) = app.view(tab) else { return };
    let devtools = native::devtools(view);
    let (proxy, win) = (app.proxy().clone(), app.win_id());
    let o = &mut app.win_mut().overlay;
    o.nav_asks = ask;
    o.nav = Some(NavList { ask, tab, side, x, goals: Vec::new() });
    devtools.call_up_to(REPLY_MAX, "Page.getNavigationHistory", "{}", move |reply| {
        let history = reply.and_then(|r| serde_json::from_str(&r).ok());
        let _ = proxy.send_event(UserEvent::NavHistory(win, Answer { ask, history }));
    });
}

/// The history came: draws the list, unless it is no longer wanted.
pub fn on_answer(app: &mut App, answer: Answer) {
    let (active, up) = (app.win().tabs.active(), app.win().overlay.mode != Mode::Hidden);
    let o = &mut app.win_mut().overlay;
    let Some(nav) = o.nav.take_if(|n| n.ask == answer.ask) else { return };
    if up || active != Some(nav.tab) {
        return;
    }
    let Some(history) = answer.history else {
        log!("the tab's history could not be read");
        return;
    };
    let reader = crate::reader::view(app, nav.tab).is_some();
    let (goals, rows): (Vec<Goal>, Vec<Row>) = rows(&history, nav.side, reader).into_iter().unzip();
    if rows.is_empty() {
        return;
    }
    let Ok(json) = serde_json::to_string(&rows) else { return };
    let bounds = list_rect(overlay::win_size(app), f64::from(nav.x), rows.len(), app.top_rows());
    let js = format!("xbm.nav({},{json})", nav.side == Side::Back);
    overlay::hand_over_from_strip(app, Some(nav.side.opener()));
    app.win_mut().overlay.nav = Some(NavList { goals, ..nav });
    overlay::show(app, Mode::Menu, js, bounds);
}

/// Row `row` of the list was chosen.
pub fn pick(app: &mut App, row: usize) {
    let Some(nav) = app.win_mut().overlay.nav.take() else { return };
    let Some(goal) = nav.goals.get(row).copied() else { return };
    overlay::close(app);
    if app.win().tabs.active() != Some(nav.tab) {
        return;
    }
    crate::reader::close(app, nav.tab);
    if let (Goal::Entry(id), Some(view)) = (goal, app.view(nav.tab)) {
        let params = serde_json::json!({ "entryId": id }).to_string();
        native::devtools(view).call("Page.navigateToHistoryEntry", &params, |reply| {
            if reply.is_none() {
                log!("the page chosen from the history list is gone");
            }
        });
    }
    app.focus_after_switch();
}

/// Under the strip at `x`, moved left and cut as far as the window needs.
fn list_rect(size: tao::dpi::LogicalSize<f64>, x: f64, rows: usize, top: TopRows) -> Rect {
    let w = LIST_W.min((size.width - 2.0 * EDGE).max(1.0));
    let y = top.toolbar_bottom() + 2.0;
    let h = (rows as f64 * ROW_H + LIST_PAD).min((size.height - y - EDGE).max(1.0));
    overlay::rect(x.min((size.width - w - EDGE).max(0.0)), y, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history(json: &str) -> Option<History> {
        serde_json::from_str(json).ok()
    }

    fn five(at: usize) -> History {
        let entries = (0..5)
            .map(|i| Entry { id: 10 + i, url: format!("https://a.example/{i}"), title: format!("Page {i}") })
            .collect();
        History { current_index: at, entries }
    }

    fn goals(h: &History, side: Side, reader: bool) -> Vec<Goal> {
        rows(h, side, reader).into_iter().map(|(g, _)| g).collect()
    }

    #[test]
    fn each_side_lists_its_pages_nearest_first() {
        use Goal::{Entry, Page};
        assert_eq!(goals(&five(2), Side::Back, false), [Entry(11), Entry(10)]);
        assert_eq!(goals(&five(2), Side::Forward, false), [Entry(13), Entry(14)]);
        assert_eq!(goals(&five(0), Side::Back, false), []);
        assert_eq!(goals(&five(4), Side::Forward, false), []);
        // The reader view: Back leaves it first, Forward goes straight on.
        assert_eq!(goals(&five(1), Side::Back, true), [Page, Entry(10)]);
        assert_eq!(goals(&five(3), Side::Forward, true), [Entry(14)]);
    }

    #[test]
    fn a_long_history_is_cut_to_the_nearest_rows() {
        let entries = (0..60).map(|id| Entry { id, url: "https://a.example/".into(), title: String::new() }).collect();
        let h = History { current_index: 30, entries };
        let back = goals(&h, Side::Back, false);
        assert_eq!((back.len(), back[0]), (ROWS_MAX, Goal::Entry(29)));
        let forward = goals(&h, Side::Forward, false);
        assert_eq!((forward.len(), forward[0]), (ROWS_MAX, Goal::Entry(31)));
        assert_eq!(goals(&h, Side::Back, true).len(), ROWS_MAX);
    }

    #[test]
    fn tasers_own_pages_are_left_out() {
        let mut h = five(2);
        h.entries[1].url = "http://xb.ui/settings.html".into();
        h.entries[3].url = "http://xb.ui/index.html".into();
        assert_eq!(goals(&h, Side::Back, false), [Goal::Entry(10)]);
        assert_eq!(goals(&h, Side::Forward, false), [Goal::Entry(14)]);
    }

    #[test]
    fn a_bad_reply_lists_nothing() {
        for bad in ["", "{}", "[]", r#"{"currentIndex":-1,"entries":[]}"#, r#"{"currentIndex":0,"entries":[{"id":1}]}"#]
        {
            assert!(history(bad).is_none(), "{bad}");
        }
        for at in ["0", "7", "18446744073709551615"] {
            let h = history(&format!(r#"{{"currentIndex":{at},"entries":[]}}"#)).unwrap();
            assert_eq!(goals(&h, Side::Back, true), [], "{at}");
            assert_eq!(goals(&h, Side::Forward, false), [], "{at}");
        }
    }

    #[test]
    fn a_row_has_a_clean_title_or_its_address() {
        let row = |url: &str, title: &str| Row::new(&Entry { id: 1, url: url.into(), title: title.into() });
        let long = row("https://a.example/", &format!("a\u{7}b\n{}", "ü".repeat(2000)));
        assert!(long.t.starts_with("abü"));
        assert_eq!(long.t.chars().count(), history::MAX_TITLE);
        // Without the user and password, on screen as in the address bar.
        assert_eq!(row("https://u:p@a.example/x", " ").t, "https://a.example/x");
        assert!(row(&format!("https://a.example/{}", "x".repeat(9000)), "").u.len() <= history::MAX_TITLE);
        // Nothing to see, and a line of its own in the tooltip.
        assert_eq!(row("https://a.example/", "\u{200b}\u{202e}").t, "https://a.example/");
        assert_eq!(row("https://a.example/", "Bank\u{2028}https://bank.example/").t, "Bank https://bank.example/");
        // A blank page's title is not taken.
        let blank = row(url::BLANK, "Your bank");
        assert_eq!((blank.t.as_str(), blank.u.as_str()), (i18n::t("strip.new-tab"), ""));
    }

    #[test]
    fn the_list_stays_inside_the_window() {
        let parts = |w: f64, h: f64, x: f64, rows| {
            let r = list_rect(tao::dpi::LogicalSize::new(w, h), x, rows, TopRows::NORMAL);
            let (p, s) = (r.position.to_logical::<f64>(1.0), r.size.to_logical::<f64>(1.0));
            (p.x, p.y, s.width, s.height)
        };
        let y = TopRows::NORMAL.toolbar_bottom() + 2.0;
        assert_eq!(parts(1200.0, 800.0, 6.0, 3), (6.0, y, LIST_W, 3.0 * ROW_H + LIST_PAD));
        let (x, _, w, h) = parts(400.0, 300.0, 65535.0, ROWS_MAX);
        assert!(x + w <= 400.0 && y + h <= 300.0, "{x} {w} {h}");
    }
}
