//! The browser's windows: what belongs to one window (`Win`) and the set of
//! them (`Windows`). `App` keeps what is shared by all windows (settings,
//! history, bookmarks, extensions, downloads, the update state) and reaches a
//! window's own state through `App::win` and `App::win_mut`.
//!
//! Each window has a `WinId` that Taser counts itself, and the window an
//! event belongs to is chosen first (`select`, from `App::handle`), after
//! which `win()` is that window. That window's id always comes from Rust: it is
//! held by the closure that made the webview (see `Origin` and "Events and the
//! trust model" in `docs/v0.5-design.md`), so no page says which window it is
//! in. One command names another window: the tab menu's "Move to window" sends
//! the target's number, which `Windows::numbered` looks up and
//! `App::transfer_tab` checks.

use crate::ext_ui::ExtStrip;
use crate::overlay::Overlay;
use crate::page_tools::Fullscreen;
use crate::popup::Popup;
use crate::session::WindowState;
use crate::site_info::SiteInfo;
use crate::tabs::{Split, Tab, TabId, Tabs};
use crate::toolbar::Toolbar;
use crate::top_rows::TopRows;
use crate::wallpaper::Backdrop;
use std::cell::Cell;
use tao::window::Window;
use wry::WebView;

/// At most this many windows are open at once (Ctrl+N asks for no more, and
/// a saved session opens no more).
pub const MAX_WINDOWS: usize = 20;

/// Names a window of the running Taser. Counted by Taser, never reused, and
/// not tao's `WindowId` (on Windows that is the window handle, which Windows
/// may give to a later window). The tab menu names another window to its page
/// by its number; `Windows::numbered` turns one back only while that window
/// is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WinId(u32);

impl WinId {
    /// The window the program starts with.
    pub const FIRST: WinId = WinId(1);

    /// What a page is told to name the window by.
    pub fn number(self) -> u32 {
        self.0
    }

    /// Another id than `FIRST`, for tests of code that only compares them.
    #[cfg(test)]
    pub fn next_for_test(self) -> WinId {
        WinId(self.0 + 1)
    }
}

impl std::fmt::Display for WinId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Where an event that carries no tab id of its own comes from: the closure
/// that handles a webview's callbacks holds it, so it is never page data. A
/// strip's or overlay's callbacks hold their window; a tab's hold the tab
/// (not its window: a tab may move to another window, and its hooks move
/// with the webview). A page's own tab id is Taser's counter, not a value
/// the page chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Win(WinId),
    Tab(TabId),
    /// A tab's reader view (`reader`): its failures are not the page's.
    Reader(TabId),
}

/// Everything that belongs to one window: its strip, its tabs and their
/// webviews, and the display state around them.
// Field order is drop order: every webview (the tabs', the strip, the
// overlay's, the popup's) goes before the window that hosts them. A webview
// left in a window that is dropped is dead: its next call fails with
// 0x8007139F (docs/v0.5-design.md, "What was tried on this PC"), and dropping
// the window first would destroy the webviews' host windows under wry. So
// `window` stays after every field that owns a webview.
pub struct Win {
    /// Content webviews, same order as nothing in particular; looked up by id.
    pub views: Vec<(TabId, WebView)>,
    /// Webviews of closed tabs with a download still on its way, kept hidden
    /// and muted until it ends (`downloads::park`): a download dies with its
    /// webview. Dropped with the others, before the window.
    pub parked: Vec<(TabId, WebView)>,
    pub ui: WebView,
    /// Reader views, open or being made (see `reader`).
    pub readers: Vec<(TabId, crate::reader::Reader)>,
    /// Suggestions and the history list (see `overlay`), made on first use.
    pub overlay: Overlay,
    /// The question before this window's tabs are lost (see `close_ask`).
    pub close_ask: Option<crate::close_ask::Ask>,
    /// An extension's popup, made when it opens (see `popup`).
    pub popup: Popup,
    pub window: Window,
    pub tabs: Tabs,
    /// The window's last normal rect and maximized state (see `session`).
    pub placement: WindowState,
    /// A private window (#29): its tabs live in the in-memory `XbPrivate`
    /// profile and are never saved, recorded or reopened (see `private`).
    pub private: bool,
    /// F11 / page fullscreen (see `page_tools`).
    pub fullscreen: Fullscreen,
    /// The site information panel (see `site_info`).
    pub site: SiteInfo,
    /// What this strip's extensions button shows and where its list hangs
    /// (see `ext_ui`).
    pub ext_strip: ExtStrip,
    /// Last caption given to the window, so it is only set when it changes.
    pub title: String,
    #[cfg(feature = "selftest")]
    pub title_sets: u32,
    /// Recent UI renderer failures (see `app::ui_failed_too_often`).
    pub ui_failures: Vec<std::time::Instant>,
    pub dirty: bool,
    pub ui_ready: bool,
    /// Tab shown right now (may lag `tabs.active()` until `sync_visibility`).
    pub shown: Option<TabId>,
    /// The pair on screen with it, as last laid out (`split_view`).
    pub panes: Option<Split>,
    /// What the UI page was last told of the panes; None after it loads
    /// (`App::send_split`).
    pub split_sent: Option<Option<crate::split_view::Drawn>>,
    /// Views still visible behind the shown one; hidden by `flush`.
    pub to_hide: Vec<TabId>,
    /// Keyboard focus follows a tab switch at the end of the pass (`flush`).
    pub focus_pending: bool,
    /// Where a keyboard taken without a press goes back to: the view that
    /// last had it by right (`split_view`). Set where Taser moves the focus
    /// itself (`App::focus_strip`, `App::focus_view`), as the focus event
    /// that says so can come after a page's `focus()`.
    pub keyboard: Cell<crate::split_view::KeyboardIn>,
    /// When the keyboard was last put back into the overlay: the blur it then
    /// reports closes nothing (`App::blur_from_a_grab`).
    pub grab_blur: Option<std::time::Instant>,
    /// What the strip's star was last told: (can bookmark this page, it is
    /// bookmarked); None after the strip loads (see `bookmarks`).
    pub star_sent: Option<(bool, bool)>,
    /// The tab column the strip was last told of (width, collapsed, widest);
    /// None after the strip loads (`App::send_side`).
    pub side_sent: Option<(f64, bool, f64)>,
    /// The rows the window was last laid out under, and those the strip was
    /// last told of, with whether they are the compact ones.
    pub laid_rows: Option<TopRows>,
    pub rows_sent: Option<(TopRows, bool)>,
    /// The toolbar choice the strip was told of last (`App::sync_toolbar`).
    pub toolbar_sent: Option<Toolbar>,
    /// What the strip was last told to wear and the height it is laid over
    /// (`App::send_wall`); None before it was told.
    pub wall_sent: Option<(Option<Backdrop>, f64)>,
    /// Whether the strip was told to show the "Customize" button and that its
    /// panel is open (`App::send_customize`); None before it was told.
    pub customize_sent: Option<(bool, bool)>,
    /// The bookmarks bar's items (`bookmarks::bar`).
    pub bar: crate::bookmarks::BarState,
}

impl Win {
    /// The webviews of web pages with their tabs' ids: not the page of a tab
    /// of Taser's own (settings), which is in the UI profile. What is done to
    /// the content profile's pages goes through these.
    pub fn page_views(&self) -> impl Iterator<Item = &(TabId, WebView)> {
        self.views.iter().filter(|(id, _)| self.tabs.get(*id).is_some_and(Tab::is_web))
    }

    /// A page view of the window's own profile, not a container's: the
    /// active tab's, else any.
    pub fn uncontained_view(&self) -> Option<&WebView> {
        let outside = |id: TabId| self.tabs.get(id).is_some_and(|t| t.container.is_none());
        let active = self.tabs.active();
        self.page_views()
            .find(|(id, _)| Some(*id) == active && outside(*id))
            .or_else(|| self.page_views().find(|(id, _)| outside(*id)))
            .map(|(_, v)| v)
    }

    /// A window with its strip and no tabs yet.
    pub fn new(window: Window, ui: WebView) -> Self {
        Self {
            views: Vec::new(),
            parked: Vec::new(),
            ui,
            readers: Vec::new(),
            overlay: Overlay::default(),
            close_ask: None,
            popup: Popup::default(),
            tabs: Tabs::new(),
            placement: WindowState::default(),
            private: false,
            fullscreen: Fullscreen::default(),
            site: SiteInfo::default(),
            ext_strip: ExtStrip::default(),
            title: window.title(),
            #[cfg(feature = "selftest")]
            title_sets: 0,
            window,
            ui_failures: Vec::new(),
            dirty: true,
            ui_ready: false,
            shown: None,
            panes: None,
            split_sent: None,
            to_hide: Vec::new(),
            focus_pending: false,
            keyboard: Default::default(),
            grab_blur: None,
            star_sent: None,
            side_sent: None,
            laid_rows: None,
            rows_sent: None,
            toolbar_sent: None,
            wall_sent: None,
            customize_sent: None,
            bar: Default::default(),
        }
    }
}

/// The windows, and which one is being worked on. Never empty: it is made
/// with a first window, `remove` refuses to take the last, and closing the
/// last one ends the program (`App::close_window`).
///
/// `current` is sticky: it changes only through `select` (and `remove`, when
/// the current window is the one removed). `App::handle` selects the window
/// each event belongs to before it runs the event, and drops an event whose
/// window is gone. `current` is always in the list.
///
/// Generic only so the lookup can be tested without a window.
pub struct Windows<W> {
    list: Vec<(WinId, W)>,
    current: WinId,
    /// The next id to give out.
    next: u32,
    /// Every window, the one focused last first.
    focus: Vec<WinId>,
}

impl<W> Windows<W> {
    /// The set with its first window, which is `WinId::FIRST`.
    pub fn new(first: W) -> Self {
        let id = WinId::FIRST;
        Self { list: vec![(id, first)], current: id, next: id.0 + 1, focus: vec![id] }
    }

    /// An id no window has had, and none will have again. The window is
    /// added with `add` once it is made (its closures need the id first).
    pub fn next_id(&mut self) -> WinId {
        let id = WinId(self.next);
        self.next = self.next.saturating_add(1);
        id
    }

    /// Adds a window made under `id` (from `next_id`) and counts it as the
    /// one focused last, as a new window takes the focus. False, and nothing
    /// is added, if `id` is already there or the limit is reached.
    pub fn add(&mut self, id: WinId, window: W) -> bool {
        if self.list.len() >= MAX_WINDOWS || self.list.iter().any(|(i, _)| *i == id) {
            return false;
        }
        self.list.push((id, window));
        self.focus.insert(0, id);
        true
    }

    /// Takes window `id` out, and makes the one focused last the current
    /// one if `id` was. None, and nothing changes, for a window that is not
    /// there and for the last one (the program ends with it instead).
    pub fn remove(&mut self, id: WinId) -> Option<W> {
        if self.list.len() <= 1 {
            return None;
        }
        let at = self.list.iter().position(|(i, _)| *i == id)?;
        let (_, window) = self.list.remove(at);
        self.focus.retain(|i| *i != id);
        if self.current == id {
            // `focus` has every window left, so it is not empty.
            self.current = self.focus.first().copied().unwrap_or(self.list[0].0);
        }
        Some(window)
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// The window being worked on.
    pub fn current(&self) -> &W {
        // `current` is always in `list` (see the type).
        let found = self.list.iter().find(|(id, _)| *id == self.current);
        &found.expect("`current` is always one of the windows: removing one selects another first").1
    }

    pub fn current_mut(&mut self) -> &mut W {
        let found = self.list.iter_mut().find(|(id, _)| *id == self.current);
        &mut found.expect("`current` is always one of the windows: removing one selects another first").1
    }

    pub fn current_id(&self) -> WinId {
        self.current
    }

    pub fn get(&self, id: WinId) -> Option<&W> {
        self.list.iter().find(|(i, _)| *i == id).map(|(_, w)| w)
    }

    /// The open window with this number, if there is one.
    pub fn numbered(&self, number: u32) -> Option<WinId> {
        self.list.iter().map(|(id, _)| *id).find(|id| id.0 == number)
    }

    /// Every window, in the order they were made.
    pub fn iter(&self) -> impl Iterator<Item = (WinId, &W)> {
        self.list.iter().map(|(id, w)| (*id, w))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (WinId, &mut W)> {
        self.list.iter_mut().map(|(id, w)| (*id, w))
    }

    /// The ids of the windows, in the order they were made.
    pub fn ids(&self) -> Vec<WinId> {
        self.list.iter().map(|(id, _)| *id).collect()
    }

    /// The ids of the windows, the one focused last first.
    #[cfg(test)]
    pub fn by_focus(&self) -> &[WinId] {
        &self.focus
    }

    /// The window focused last (a window that was made counts as focused).
    pub fn focused(&self) -> WinId {
        self.focus.first().copied().unwrap_or(self.current)
    }

    /// The window focused last that `is` accepts, if any.
    pub fn focused_where(&self, is: impl Fn(&W) -> bool) -> Option<WinId> {
        self.focus.iter().copied().find(|id| self.get(*id).is_some_and(&is))
    }

    /// Window `id` has the focus now. Nothing happens for one that is gone.
    /// True when it was not the window focused last, so the order changed.
    pub fn focus(&mut self, id: WinId) -> bool {
        if !self.list.iter().any(|(i, _)| *i == id) || self.focus.first() == Some(&id) {
            return false;
        }
        self.focus.retain(|i| *i != id);
        self.focus.insert(0, id);
        true
    }

    /// The first window `is` accepts, if any.
    pub fn find(&self, is: impl Fn(&W) -> bool) -> Option<WinId> {
        self.list.iter().find(|(_, w)| is(w)).map(|(id, _)| *id)
    }

    /// Makes `id` the window being worked on. False, and nothing changes,
    /// for a window that is not (or no longer) there.
    pub fn select(&mut self, id: WinId) -> bool {
        let known = self.list.iter().any(|(i, _)| *i == id);
        if known {
            self.current = id;
        }
        known
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two windows, as a later stage will have them.
    fn two() -> Windows<&'static str> {
        let mut w = Windows::new("a");
        let id = w.next_id();
        assert!(w.add(id, "b"));
        w
    }

    #[test]
    fn starts_with_its_first_window_current() {
        let w = Windows::new("a");
        assert_eq!(*w.current(), "a");
        assert_eq!(w.current_id(), WinId::FIRST);
    }

    #[test]
    fn selecting_a_window_makes_it_current() {
        let mut w = two();
        let b = w.find(|w| *w == "b").expect("b is there");
        assert!(w.select(b));
        assert_eq!(*w.current(), "b");
        *w.current_mut() = "c";
        assert_eq!(w.find(|w| *w == "c"), Some(b), "the change was made to the selected window");
        assert_eq!(w.find(|w| *w == "a"), Some(WinId::FIRST));
    }

    #[test]
    fn an_unknown_window_is_refused_and_nothing_changes() {
        let mut w = two();
        assert!(!w.select(WinId(9)));
        assert_eq!(*w.current(), "a");
        assert_eq!(w.find(|w| *w == "z"), None);
        assert_eq!(w.get(WinId(9)), None);
    }

    #[test]
    fn the_window_focused_last_that_fits_is_found() {
        let mut w = two();
        let b = w.find(|w| *w == "b").expect("b is there");
        assert_eq!(w.focused(), b, "a window that was made counts as focused");
        assert_eq!(w.focused_where(|w| *w == "a"), Some(WinId::FIRST));
        assert_eq!(w.focused_where(|_| true), Some(b));
        assert_eq!(w.focused_where(|_| false), None);
        w.focus(WinId::FIRST);
        assert_eq!(w.focused_where(|_| true), Some(WinId::FIRST));
    }

    #[test]
    fn a_number_names_a_window_only_while_it_is_open() {
        let mut w = two();
        let b = w.find(|w| *w == "b").expect("b is there");
        assert_eq!(w.numbered(b.number()), Some(b));
        assert_eq!(w.numbered(9), None);
        assert!(w.remove(b).is_some());
        assert_eq!(w.numbered(b.number()), None);
    }

    #[test]
    fn ids_are_never_reused() {
        let mut w = two();
        let b = w.find(|w| *w == "b").expect("b is there");
        assert!(w.remove(b).is_some());
        let again = w.next_id();
        assert_ne!(again, b, "the id of a closed window is not given out again");
        assert!(w.add(again, "c"));
        assert!(!w.add(again, "d"), "an id names one window");
        assert_eq!(w.len(), 2);
    }

    #[test]
    fn the_window_focused_last_is_first_and_a_new_one_counts_as_focused() {
        let mut w = two();
        let b = w.find(|w| *w == "b").expect("b is there");
        assert_eq!(w.focused(), b, "a window just made has the focus");
        assert!(w.focus(WinId::FIRST), "a change of window is reported");
        assert!(!w.focus(WinId::FIRST), "the window focused last again is not one");
        assert_eq!(w.by_focus(), [WinId::FIRST, b]);
        assert!(!w.focus(WinId(9)));
        assert_eq!(w.by_focus(), [WinId::FIRST, b], "an unknown window changes nothing");
    }

    #[test]
    fn removing_the_current_window_selects_the_one_focused_last() {
        let mut w = Windows::new("a");
        let (b, c) = (w.next_id(), w.next_id());
        assert!(w.add(b, "b") && w.add(c, "c"));
        w.focus(b);
        w.focus(c);
        assert!(w.select(c));
        assert_eq!(w.remove(c), Some("c"));
        assert_eq!(w.current_id(), b, "the one focused before it");
        assert_eq!(*w.current(), "b");
        // Removing another window leaves the current one alone.
        assert_eq!(w.remove(WinId::FIRST), Some("a"));
        assert_eq!(w.current_id(), b);
    }

    #[test]
    fn the_last_window_is_never_removed() {
        let mut w = Windows::new("a");
        assert_eq!(w.remove(WinId::FIRST), None);
        assert_eq!(*w.current(), "a");
        let mut w = two();
        assert_eq!(w.remove(WinId(9)), None, "a window that is not there");
        assert_eq!(w.len(), 2);
    }

    #[test]
    fn there_is_a_limit_to_the_windows() {
        let mut w = Windows::new(0usize);
        while w.len() < MAX_WINDOWS {
            let id = w.next_id();
            assert!(w.add(id, w.len()));
        }
        let id = w.next_id();
        assert!(!w.add(id, 99), "no more than MAX_WINDOWS");
        assert_eq!(w.len(), MAX_WINDOWS);
    }
}
