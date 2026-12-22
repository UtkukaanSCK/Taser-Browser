//! The main menu (the toolbar's menu button, Alt+F, Alt+E): a list in the overlay.
//! It only chooses; every item calls what its own shortcut already calls
//! (`page_tools`, `overlay`, `downloads`, `reader`, `native::{find, print}`),
//! so there is no second copy of any of them.
//!
//! It holds the keyboard (↑/↓/Home/End/Enter in `ui/js/menu.js`, Esc through
//! the overlay's own Esc) and gives it back to the page when it closes.

use crate::app::{App, UI_HEIGHT};
use crate::commands::Shortcut;
use crate::native;
use crate::overlay::{self, Mode};
use crate::page_tools::{self, PageKey};
use wry::{Rect, WebView};

/// Size of the list (logical px); must match overlay.html.
const MENU_W: f64 = 264.0;
const MENU_H: f64 = 548.0;
/// The "Update to Taser x.y.z" row, first while one is offered.
const UPDATE_ROW_H: f64 = 32.0;
/// Gap to the window's edges and the strip.
const EDGE: f64 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    /// "Update to Taser x.y.z": the update page (`update::page`).
    Update,
    NewTab,
    /// Another window, as Ctrl+N does.
    NewWindow,
    /// A private window, as Ctrl+Shift+N does.
    PrivateWindow,
    /// Pins the active tab, or unpins it.
    PinTab,
    /// Opens the reader view of the active tab, or leaves it, as Ctrl+Shift+U does.
    Reader,
    Find,
    ZoomOut,
    ZoomIn,
    ZoomReset,
    Print,
    /// The page's video into the picture-in-picture window, or out of it,
    /// as Ctrl+Shift+Y does.
    PictureInPicture,
    /// A PNG of what the page shows, as Ctrl+Shift+S does.
    Screenshot,
    History,
    Bookmarks,
    Downloads,
    Settings,
    Extensions,
    /// Quits with every window open, as Ctrl+Shift+Q does.
    Exit,
}

impl Item {
    const ALL: [(&'static str, Item); 19] = [
        ("update", Item::Update),
        ("new-tab", Item::NewTab),
        ("new-window", Item::NewWindow),
        ("new-private-window", Item::PrivateWindow),
        ("pin-tab", Item::PinTab),
        ("reader-view", Item::Reader),
        ("find", Item::Find),
        ("zoom-out", Item::ZoomOut),
        ("zoom-in", Item::ZoomIn),
        ("zoom-reset", Item::ZoomReset),
        ("print", Item::Print),
        ("pip", Item::PictureInPicture),
        ("screenshot", Item::Screenshot),
        ("history", Item::History),
        ("bookmarks", Item::Bookmarks),
        ("downloads", Item::Downloads),
        ("settings", Item::Settings),
        ("extensions", Item::Extensions),
        ("exit", Item::Exit),
    ];

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().find(|(n, _)| *n == name).map(|&(_, i)| i)
    }
}

/// Messages from the strip and from the menu page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCmd {
    /// The ⋮ button.
    Toggle,
    /// An item was chosen (also: the strip's downloads button, and Ctrl+F or
    /// Ctrl+P typed in the strip, which WebView2 would answer in the strip).
    Pick(Item),
}

impl MenuCmd {
    pub const NAMES: &[&str] = &["menu-toggle", "menu-pick"];

    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        match (name, arg) {
            ("menu-toggle", None) => Some(Self::Toggle),
            ("menu-pick", Some(a)) => Item::from_name(a).map(Self::Pick),
            _ => None,
        }
    }
}

pub fn on_command(app: &mut App, cmd: MenuCmd) {
    match cmd {
        // (Only the strip's ⋮ button sends it: the keyboard is in the strip.)
        MenuCmd::Toggle => toggle_from(app, true),
        MenuCmd::Pick(item) => pick(app, item),
    }
}

/// Where the list goes: at the right, under the strip, inside the window;
/// a row taller with the update item.
fn menu_rect(size: tao::dpi::LogicalSize<f64>, update: bool) -> Rect {
    let w = MENU_W.min((size.width - 2.0 * EDGE).max(1.0));
    let y = UI_HEIGHT + 2.0;
    let full = if update { MENU_H + UPDATE_ROW_H } else { MENU_H };
    let h = full.min((size.height - y - EDGE).max(1.0));
    overlay::rect((size.width - w - EDGE).max(0.0), y, w, h)
}

/// Alt+F / Alt+E: opens the menu, or closes it.
pub fn toggle(app: &mut App) {
    toggle_from(app, false);
}

/// `strip`: the ⋮ button asked, so the keyboard is in the strip and the menu
/// must take it, even from a launch question still up (it does not close on
/// blur; showing the menu answers it "no").
fn toggle_from(app: &mut App, strip: bool) {
    if app.win().overlay.mode == Mode::Menu {
        overlay::close(app);
        app.focus_after_switch();
        return;
    }
    // (Another overlay page may be up: keep its webview, show the menu in it.)
    if strip {
        overlay::hand_over_from_strip(app, Some(overlay::Opener::Menu));
    } else {
        overlay::hand_over(app);
    }
    // The menu hangs under the strip, so fullscreen gives way (as for Ctrl+H).
    if app.win().fullscreen.on() {
        page_tools::leave_fullscreen(app);
    }
    // The newer version on offer, if any, as a JSON string ("" for none).
    let update = crate::update::page::menu_version(app);
    let bounds = menu_rect(overlay::win_size(app), !update.is_empty());
    let update = serde_json::to_string(&update).unwrap_or_else(|_| "\"\"".into());
    let pinned = app.win().tabs.active().and_then(|id| app.win().tabs.get(id)).is_some_and(|t| t.pinned());
    let private = app.win().private;
    let reader = reader_row(app);
    let js = format!("xbm.show({},{pinned},{update},{private},'{reader}')", active_zoom(app));
    overlay::show(app, Mode::Menu, js, bounds);
}

/// The reader row's state, `xbm.show`'s last argument: "on" while the active
/// tab has a reader view (the row leaves it), "off" where one can be opened,
/// else "none" (the row is greyed).
fn reader_row(app: &App) -> &'static str {
    match app.win().tabs.active() {
        Some(id) if crate::reader::is_open(app, id) => "on",
        Some(id) if crate::reader::available(app, id) => "off",
        _ => "none",
    }
}

/// The active tab's zoom in whole percent.
fn active_zoom(app: &App) -> u16 {
    app.win().tabs.active().and_then(|id| app.win().tabs.get(id)).map_or(100, |t| t.zoom)
}

/// Whether `item` draws a page in the overlay's own webview, which then stays
/// up between the menu and the page (`overlay::hand_over`: the caller must
/// show something). The update row may be stale (the offer went since the
/// menu was drawn): then no page follows, and the menu closes as for any
/// other item, or the overlay would stay up empty.
fn hands_over(item: Item, update_offered: bool) -> bool {
    match item {
        // (Exit may ask before it quits, in the overlay.)
        Item::History | Item::Bookmarks | Item::Extensions | Item::Downloads | Item::Exit => true,
        Item::Update => update_offered,
        Item::NewTab
        | Item::NewWindow
        | Item::PrivateWindow
        | Item::PinTab
        | Item::Reader
        | Item::Settings
        | Item::Find
        | Item::ZoomOut
        | Item::ZoomIn
        | Item::ZoomReset
        | Item::Print
        | Item::PictureInPicture
        | Item::Screenshot => false,
    }
}

/// Runs a menu item. All but the zoom items close the menu first; the zoom
/// ones leave it open to be pressed again, showing the new percentage.
pub fn pick(app: &mut App, item: Item) {
    let zoom = match item {
        Item::ZoomOut => Some(PageKey::ZoomOut),
        Item::ZoomIn => Some(PageKey::ZoomIn),
        Item::ZoomReset => Some(PageKey::ZoomReset),
        _ => None,
    };
    if let Some(key) = zoom {
        page_tools::on_key(app, key);
        let js = format!("xbm.zoom({})", active_zoom(app));
        overlay::run(app, Mode::Menu, &js);
        return;
    }
    // These draw in the overlay's own webview: it stays up between pages.
    if hands_over(item, crate::update::page::offered(app).is_some()) {
        overlay::hand_over(app);
    } else {
        overlay::close(app);
    }
    match item {
        Item::Update => crate::update::page::open(app),
        Item::NewTab => app.on_shortcut(Shortcut::NewTab),
        Item::NewWindow => app.on_shortcut(Shortcut::NewWindow),
        Item::PrivateWindow => app.on_shortcut(Shortcut::PrivateWindow),
        Item::PinTab => {
            if let Some(id) = app.win().tabs.active() {
                crate::strip::on_command(app, crate::strip::StripCmd::TogglePin(id));
            }
            app.focus_after_switch();
        }
        Item::Reader => {
            app.focus_after_switch();
            crate::reader::toggle(app);
        }
        Item::Find => {
            // The find bar is the page's: it needs the keyboard there.
            if let Some(v) = app.shown_page() {
                let _ = WebView::focus(v);
                native::find(v);
            }
        }
        Item::Print => {
            app.focus_after_switch();
            if let Some(v) = app.shown_page() {
                native::print(v);
            }
        }
        Item::PictureInPicture => {
            app.focus_after_switch();
            app.on_shortcut(Shortcut::PictureInPicture);
        }
        Item::Screenshot => {
            app.focus_after_switch();
            app.on_shortcut(Shortcut::Screenshot);
        }
        Item::History => overlay::toggle_history(app),
        Item::Bookmarks => crate::bookmarks::open_list(app),
        Item::Downloads => crate::downloads::open(app),
        Item::Settings => crate::settings::open(app, None),
        Item::Extensions => crate::ext_ui::open(app),
        Item::Exit => app.on_shortcut(Shortcut::Quit),
        Item::ZoomOut | Item::ZoomIn | Item::ZoomReset => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tao::dpi::LogicalSize;

    fn parts(r: Rect) -> (f64, f64, f64, f64) {
        let (p, s) = (r.position.to_logical::<f64>(1.0), r.size.to_logical::<f64>(1.0));
        (p.x, p.y, s.width, s.height)
    }

    #[test]
    fn parses_menu_messages() {
        assert_eq!(MenuCmd::parse("menu-toggle", None), Some(MenuCmd::Toggle));
        assert_eq!(MenuCmd::parse("menu-pick", Some("find")), Some(MenuCmd::Pick(Item::Find)));
        for (name, item) in Item::ALL {
            assert_eq!(MenuCmd::parse("menu-pick", Some(name)), Some(MenuCmd::Pick(item)), "{name}");
        }
        for (n, a) in [
            ("menu-toggle", Some("1")),
            ("menu-pick", None),
            ("menu-pick", Some("")),
            ("menu-pick", Some("Find")),
            ("menu-pick", Some("quit")),
            ("menu-pick", Some("find:1")),
            ("menu-open", None),
        ] {
            assert_eq!(MenuCmd::parse(n, a), None, "{n} {a:?}");
        }
    }

    #[test]
    fn a_stale_update_row_closes_the_menu_instead_of_handing_over() {
        assert!(hands_over(Item::Update, true));
        assert!(!hands_over(Item::Update, false), "no page follows: the overlay must be hidden");
        // The other pages in the overlay's webview do not depend on the offer.
        for item in [Item::History, Item::Bookmarks, Item::Extensions, Item::Downloads, Item::Exit] {
            assert!(hands_over(item, false) && hands_over(item, true), "{item:?}");
        }
        for item in [
            Item::NewTab,
            Item::NewWindow,
            Item::PrivateWindow,
            Item::PinTab,
            Item::Reader,
            Item::Settings,
            Item::Find,
            Item::Print,
            Item::PictureInPicture,
            Item::Screenshot,
        ] {
            assert!(!hands_over(item, true), "{item:?}");
        }
    }

    #[test]
    fn names_cover_every_command() {
        for n in MenuCmd::NAMES {
            assert!(MenuCmd::parse(n, Some("find")).is_some() || MenuCmd::parse(n, None).is_some(), "{n}");
        }
    }

    #[test]
    fn menu_sits_at_the_top_right_inside_the_window() {
        assert_eq!(parts(menu_rect(LogicalSize::new(1200.0, 800.0), false)), (928.0, 78.0, 264.0, 548.0));
        // The update row makes it a row taller.
        assert_eq!(parts(menu_rect(LogicalSize::new(1200.0, 800.0), true)), (928.0, 78.0, 264.0, 580.0));
        // A short window shortens it (it scrolls); a narrow one narrows it.
        assert_eq!(parts(menu_rect(LogicalSize::new(480.0, 240.0), false)), (208.0, 78.0, 264.0, 154.0));
        assert_eq!(parts(menu_rect(LogicalSize::new(480.0, 240.0), true)), (208.0, 78.0, 264.0, 154.0));
        assert_eq!(parts(menu_rect(LogicalSize::new(200.0, 240.0), false)), (8.0, 78.0, 184.0, 154.0));
        // Windows at least as large as the app's minimum (480x240) hold it.
        for (w, h) in [(480.0, 240.0), (500.0, 300.0), (1920.0, 1080.0)] {
            for update in [false, true] {
                let (x, y, mw, mh) = parts(menu_rect(LogicalSize::new(w, h), update));
                assert!(x >= 0.0 && y >= 0.0 && x + mw <= w && y + mh <= h, "{w}x{h}");
            }
        }
    }
}
