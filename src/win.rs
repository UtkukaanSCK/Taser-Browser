//! The browser's windows: what belongs to one window (`Win`) and the set of
//! them (`Windows`). `App` keeps what is shared by all windows (settings,
//! history, bookmarks, extensions, downloads, the update state) and reaches a
//! window's own state through `App::win` and `App::win_mut`.
//!
//! There is one window for now. The set is made so that more can be added
//! without touching its users: each window has a `WinId` that Taser counts
//! itself, and the window an event belongs to is chosen first (`select`),
//! after which `win()` is that window. The id is for Rust code only: a page
//! or a strip never sends one (see "Events and the trust model" in
//! `docs/v0.5-design.md`).

use crate::ext_ui::ExtStrip;
use crate::overlay::Overlay;
use crate::page_tools::Fullscreen;
use crate::popup::Popup;
use crate::session::WindowState;
use crate::site_info::SiteInfo;
use crate::tabs::{TabId, Tabs};
use tao::window::Window;
use wry::WebView;

/// Names a window of the running Taser. Counted by Taser, never reused, and
/// not tao's `WindowId` (on Windows that is the window handle, which Windows
/// may give to a later window).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinId(u32);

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
    pub ui: WebView,
    /// Suggestions and the history list (see `overlay`), made on first use.
    pub overlay: Overlay,
    /// An extension's popup, made when it opens (see `popup`).
    pub popup: Popup,
    pub window: Window,
    pub tabs: Tabs,
    /// The window's last normal rect and maximized state (see `session`).
    pub placement: WindowState,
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
    /// Views still visible behind the shown one; hidden by `flush`.
    pub to_hide: Vec<TabId>,
    /// Keyboard focus follows a tab switch at the end of the pass (`flush`).
    pub focus_pending: bool,
}

impl Win {
    /// A window with its strip and no tabs yet.
    pub fn new(window: Window, ui: WebView) -> Self {
        Self {
            views: Vec::new(),
            ui,
            overlay: Overlay::default(),
            popup: Popup::default(),
            tabs: Tabs::new(),
            placement: WindowState::default(),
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
            to_hide: Vec::new(),
            focus_pending: false,
        }
    }
}

/// The windows, and which one is being worked on. Never empty: it is made
/// with a first window, and closing the last one ends the program.
///
/// `current` is sticky: it changes only through `select`, and today only an
/// `Event::WindowEvent` selects. A `UserEvent` runs against the window last
/// selected, which is right with one window. Before a second window exists,
/// stage 2 must route each `UserEvent` by a `WinId` the event carries.
///
/// Whoever removes a window (stage 2) must first pick a new `current` with
/// `select` if it is the one removed: `current` must always be in the list.
///
/// Generic only so the lookup can be tested without a window.
pub struct Windows<W> {
    list: Vec<(WinId, W)>,
    current: WinId,
}

impl<W> Windows<W> {
    pub fn new(first: W) -> Self {
        let id = WinId(1);
        Self { list: vec![(id, first)], current: id }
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
        w.list.push((WinId(2), "b"));
        w
    }

    #[test]
    fn starts_with_its_first_window_current() {
        let w = Windows::new("a");
        assert_eq!(*w.current(), "a");
    }

    #[test]
    fn selecting_a_window_makes_it_current() {
        let mut w = two();
        let b = w.find(|w| *w == "b").expect("b is there");
        assert!(w.select(b));
        assert_eq!(*w.current(), "b");
        *w.current_mut() = "c";
        assert_eq!(w.find(|w| *w == "c"), Some(b), "the change was made to the selected window");
        assert_eq!(w.find(|w| *w == "a"), Some(WinId(1)));
    }

    #[test]
    fn an_unknown_window_is_refused_and_nothing_changes() {
        let mut w = two();
        assert!(!w.select(WinId(9)));
        assert_eq!(*w.current(), "a");
        assert_eq!(w.find(|w| *w == "z"), None);
    }
}
