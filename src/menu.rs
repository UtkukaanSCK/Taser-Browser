//! The main menu (the toolbar's menu button, Alt+F, Alt+E): a list in the overlay.
//! It only chooses; every item calls what its own shortcut already calls
//! (`page_tools`, `overlay`, `downloads`, `reader`, `native::{find, print}`),
//! so there is no second copy of any of them.
//!
//! It holds the keyboard (↑/↓/Home/End/Enter in `ui/js/menu.js`, Esc through
//! the overlay's own Esc) and gives it back to the page when it closes.

use crate::app::App;
use crate::commands::Shortcut;
use crate::containers::ContainerId;
use crate::native;
use crate::nav_list;
use crate::overlay::{self, Mode};
use crate::page_tools::{self, PageKey};
use crate::strip::MenuAt;
use crate::toolbar::Button;
use crate::top_rows::TopRows;
use wry::{Rect, WebView};

/// Size of the list (logical px); must match overlay.html.
const MENU_W: f64 = 264.0;
const MENU_H: f64 = 708.0;
/// The container list: its rows, the note under them and the rest (paddings,
/// border, divider); must match overlay.html.
const ROW_H: f64 = 32.0;
const NOTE_H: f64 = 48.0;
const LIST_PAD: f64 = 11.0;
/// A row that is only there sometimes: "Update to Taser x.y.z", first while
/// one is offered, and "Home page" and "Extension pop-ups" while their toolbar
/// buttons are turned off (`toolbar`).
const EXTRA_ROW_H: f64 = 32.0;
/// Gap to the window's edges and the strip.
const EDGE: f64 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    /// "Update to Taser x.y.z": the update page (`update::page`).
    Update,
    NewTab,
    /// "New tab in container": the list of containers, in the same place.
    Containers,
    /// The list's "Manage containers": the settings, at that part.
    ManageContainers,
    /// The workspaces panel (`workspaces`).
    Workspaces,
    /// Another window, as Ctrl+N does.
    NewWindow,
    /// A private window, as Ctrl+Shift+N does.
    PrivateWindow,
    /// The toolbar's Home button, while that is turned off.
    Home,
    /// The toolbar's extensions button, while that is turned off.
    ExtensionPopups,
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
    FullPageScreenshot,
    History,
    Bookmarks,
    /// The reading list (`reading_list`).
    ReadingList,
    Downloads,
    /// The "Customize" panel beside a new tab page, which is opened for it
    /// when the active tab is none (`customize`).
    Customize,
    Settings,
    Extensions,
    /// Quits with every window open, as Ctrl+Shift+Q does.
    Exit,
}

impl Item {
    const ALL: [(&'static str, Item); 27] = [
        ("update", Item::Update),
        ("new-tab", Item::NewTab),
        ("containers", Item::Containers),
        ("manage-containers", Item::ManageContainers),
        ("workspaces", Item::Workspaces),
        ("new-window", Item::NewWindow),
        ("new-private-window", Item::PrivateWindow),
        ("home", Item::Home),
        ("ext-popups", Item::ExtensionPopups),
        ("pin-tab", Item::PinTab),
        ("reader-view", Item::Reader),
        ("find", Item::Find),
        ("zoom-out", Item::ZoomOut),
        ("zoom-in", Item::ZoomIn),
        ("zoom-reset", Item::ZoomReset),
        ("print", Item::Print),
        ("pip", Item::PictureInPicture),
        ("screenshot", Item::Screenshot),
        ("full-page-screenshot", Item::FullPageScreenshot),
        ("history", Item::History),
        ("bookmarks", Item::Bookmarks),
        ("reading-list", Item::ReadingList),
        ("downloads", Item::Downloads),
        ("customize", Item::Customize),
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
    /// The new tab button's context menu: the container list, with its left
    /// edge at `x` (CSS px of the strip): the button's along the top, or
    /// beside it in the tab column, at its height (`y`).
    Containers(MenuAt),
    /// A new tab in this container.
    NewTabIn(ContainerId),
    /// The Back or Forward button's context menu: the tab's history on that
    /// side, with its left edge at `x` as above (`nav_list`).
    NavList(nav_list::Side, u16),
    /// Row `.0` of that list.
    NavPick(usize),
}

impl MenuCmd {
    pub const NAMES: &[&str] =
        &["menu-toggle", "menu-pick", "menu-containers", "menu-container", "menu-back", "menu-forward", "menu-nav"];

    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        // (`parse` alone would take a "+" too.)
        let number = |a: &str| a.bytes().all(|b| b.is_ascii_digit()).then(|| a.parse::<u16>().ok()).flatten();
        match (name, arg) {
            ("menu-toggle", None) => Some(Self::Toggle),
            ("menu-pick", Some(a)) => Item::from_name(a).map(Self::Pick),
            ("menu-containers", Some(a)) if a.bytes().all(|b| b.is_ascii_digit() || b == b':') => {
                MenuAt::parse(a).map(Self::Containers)
            }
            ("menu-container", Some(a)) => ContainerId::parse(a).map(Self::NewTabIn),
            ("menu-back", Some(a)) => number(a).map(|x| Self::NavList(nav_list::Side::Back, x)),
            ("menu-forward", Some(a)) => number(a).map(|x| Self::NavList(nav_list::Side::Forward, x)),
            ("menu-nav", Some(a)) => {
                number(a).map(usize::from).filter(|row| *row < nav_list::ROWS_MAX).map(Self::NavPick)
            }
            _ => None,
        }
    }
}

pub fn on_command(app: &mut App, cmd: MenuCmd) {
    match cmd {
        // (Only the strip's ⋮ button sends it: the keyboard is in the strip.)
        MenuCmd::Toggle => toggle_from(app, true),
        MenuCmd::Pick(item) => pick(app, item),
        // A private window has no containers.
        MenuCmd::Containers(_) | MenuCmd::NewTabIn(_) if app.win().private => {}
        MenuCmd::Containers(at) => {
            overlay::hand_over_from_strip(app, Some(overlay::Opener::NewTab));
            show_containers(app, Some(at));
        }
        MenuCmd::NewTabIn(id) => {
            if app.containers.get(id).is_some() {
                overlay::close(app);
                app.new_blank_tab_in(Some(id));
            }
        }
        MenuCmd::NavList(side, x) => nav_list::ask(app, side, x),
        MenuCmd::NavPick(row) => nav_list::pick(app, row),
    }
}

/// Shows the containers to open a new tab in: where the new tab button asked
/// (`at`), or where the main menu is. Without a tab column `at.y` is not used.
fn show_containers(app: &mut App, at: Option<MenuAt>) {
    if app.win().fullscreen.on() {
        page_tools::leave_fullscreen(app);
    }
    let rows = app.containers.list().len();
    let x = at.map(|at| f64::from(at.x));
    let y = at.and_then(|at| at.y).filter(|_| app.side() > 0.0).map(f64::from);
    let bounds = containers_rect(overlay::win_size(app), x, y, rows, app.top_rows());
    let js = format!("xbm.containers({})", app.containers.strip_json());
    overlay::show(app, Mode::Menu, js, bounds);
}

/// The container list's place: at `x`, or at the right; under the strip, or
/// at `y` (the tab column), moved up as far as it takes to fit.
fn containers_rect(
    size: tao::dpi::LogicalSize<f64>,
    x: Option<f64>,
    y: Option<f64>,
    rows: usize,
    top: TopRows,
) -> Rect {
    let w = MENU_W.min((size.width - 2.0 * EDGE).max(1.0));
    let right = (size.width - w - EDGE).max(0.0);
    let x = x.map_or(right, |x| x.min(right));
    // The rows (a line saying there are none, where there are none) and
    // "Manage containers".
    let full = (rows.max(1) + 1) as f64 * ROW_H + NOTE_H + LIST_PAD;
    let (y, h) = match y {
        Some(y) => {
            let h = full.min((size.height - 2.0 * EDGE).max(1.0));
            (y.min(size.height - h - EDGE).max(0.0), h)
        }
        None => {
            let y = top.toolbar_bottom() + 2.0;
            (y, full.min((size.height - y - EDGE).max(1.0)))
        }
    };
    overlay::rect(x, y, w, h)
}

/// Where the list goes: at the right, under the strip, inside the window;
/// taller by each of its `extra` rows.
fn menu_rect(size: tao::dpi::LogicalSize<f64>, extra: u8, top: TopRows) -> Rect {
    let w = MENU_W.min((size.width - 2.0 * EDGE).max(1.0));
    let y = top.toolbar_bottom() + 2.0;
    let full = MENU_H + f64::from(extra) * EXTRA_ROW_H;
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
    let toolbar = app.settings.value.toolbar;
    let home = !toolbar.shows(Button::Home);
    let popups = !toolbar.shows(Button::Extensions) && crate::ext_ui::has_popups(app);
    let extra = u8::from(!update.is_empty()) + u8::from(home) + u8::from(popups);
    let bounds = menu_rect(overlay::win_size(app), extra, app.top_rows());
    let update = serde_json::to_string(&update).unwrap_or_else(|_| "\"\"".into());
    let pinned = app.win().tabs.active().and_then(|id| app.win().tabs.get(id)).is_some_and(|t| t.pinned());
    let private = app.win().private;
    let reader = reader_row(app);
    let js = format!(
        "{};xbm.show({},{pinned},{update},{private},'{reader}',{home},{popups})",
        crate::keymap::keys_js("xbm"),
        active_zoom(app)
    );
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
fn hands_over(item: Item, update_offered: bool, popups: bool) -> bool {
    match item {
        // (Exit may ask before it quits, in the overlay.)
        Item::Containers
        | Item::Workspaces
        | Item::History
        | Item::Bookmarks
        | Item::ReadingList
        | Item::Extensions
        | Item::Downloads
        | Item::Exit => true,
        Item::Update => update_offered,
        // With no popup left, no list follows.
        Item::ExtensionPopups => popups,
        Item::NewTab
        | Item::ManageContainers
        | Item::NewWindow
        | Item::PrivateWindow
        | Item::Home
        | Item::PinTab
        | Item::Reader
        | Item::Customize
        | Item::Settings
        | Item::Find
        | Item::ZoomOut
        | Item::ZoomIn
        | Item::ZoomReset
        | Item::Print
        | Item::PictureInPicture
        | Item::Screenshot
        | Item::FullPageScreenshot => false,
    }
}

/// Runs a menu item. All but the zoom items close the menu first; the zoom
/// ones leave it open to be pressed again, showing the new percentage.
pub fn pick(app: &mut App, item: Item) {
    // A private window has no containers (its menu has no such row).
    if app.win().private && matches!(item, Item::Containers | Item::ManageContainers) {
        return;
    }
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
    let popups = item == Item::ExtensionPopups && crate::ext_ui::has_popups(app);
    if hands_over(item, crate::update::page::offered(app).is_some(), popups) {
        overlay::hand_over(app);
    } else {
        overlay::close(app);
    }
    match item {
        Item::Update => crate::update::page::open(app),
        Item::NewTab => app.on_shortcut(Shortcut::NewTab),
        Item::Containers => show_containers(app, None),
        Item::ManageContainers => crate::settings::open(app, Some(crate::settings::Section::Containers)),
        Item::Workspaces => crate::workspaces::open_from_menu(app),
        Item::NewWindow => app.on_shortcut(Shortcut::NewWindow),
        Item::PrivateWindow => app.on_shortcut(Shortcut::PrivateWindow),
        Item::Home => {
            app.focus_after_switch();
            app.go_home();
        }
        Item::ExtensionPopups if popups => crate::ext_ui::open_from_menu(app),
        Item::ExtensionPopups => app.focus_after_switch(),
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
        Item::FullPageScreenshot => {
            app.focus_after_switch();
            crate::full_page::take(app);
        }
        Item::History => overlay::toggle_history(app),
        Item::Bookmarks => crate::bookmarks::open_list(app),
        Item::ReadingList => crate::reading_list::open(app),
        Item::Downloads => crate::downloads::open(app),
        Item::Customize => crate::customize::open_from_menu(app),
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
        assert!(hands_over(Item::Update, true, false));
        assert!(!hands_over(Item::Update, false, false), "no page follows: the overlay must be hidden");
        assert!(hands_over(Item::ExtensionPopups, false, true));
        assert!(!hands_over(Item::ExtensionPopups, false, false), "no list follows: the overlay must be hidden");
        // The other pages in the overlay's webview do not depend on the offer.
        for item in [Item::History, Item::Bookmarks, Item::ReadingList, Item::Extensions, Item::Downloads, Item::Exit] {
            assert!(hands_over(item, false, false) && hands_over(item, true, false), "{item:?}");
        }
        for item in [
            Item::NewTab,
            Item::NewWindow,
            Item::PrivateWindow,
            Item::PinTab,
            Item::Reader,
            Item::Customize,
            Item::Settings,
            Item::Find,
            Item::Print,
            Item::PictureInPicture,
            Item::Screenshot,
            Item::FullPageScreenshot,
        ] {
            assert!(!hands_over(item, true, true), "{item:?}");
        }
    }

    #[test]
    fn a_container_is_named_by_its_id_alone() {
        let id = ContainerId::new(7).expect("not zero");
        assert_eq!(MenuCmd::parse("menu-container", Some("7")), Some(MenuCmd::NewTabIn(id)));
        assert_eq!(MenuCmd::parse("menu-containers", None), None);
        let list = |x, y| Some(MenuCmd::Containers(MenuAt { x, y }));
        assert_eq!(MenuCmd::parse("menu-containers", Some("120")), list(120, None));
        assert_eq!(MenuCmd::parse("menu-containers", Some("214:640")), list(214, Some(640)));
        assert_eq!(MenuCmd::parse("menu-containers", Some("0:65535")), list(0, Some(u16::MAX)));
        for bad in [None, Some(""), Some("0"), Some("-1"), Some("7:1"), Some("Work"), Some("99999999999999999999")] {
            assert_eq!(MenuCmd::parse("menu-container", bad), None, "{bad:?}");
        }
        let bad = ["", "-1", "+1", "1.5", "x", "99999", "1:", ":1", "1:2:3", "1::2", "1:-2", "1:+2", "1:65536"];
        for bad in bad {
            assert_eq!(MenuCmd::parse("menu-containers", Some(bad)), None, "{bad:?}");
        }
        // The list stays in the window, wherever it was asked for.
        let size = LogicalSize::new(480.0, 240.0);
        for at in [None, Some(0.0), Some(470.0), Some(f64::from(u16::MAX))] {
            for y in [None, Some(0.0), Some(200.0), Some(f64::from(u16::MAX))] {
                let (left, top, width, height) = parts(containers_rect(size, at, y, 12, TopRows::NORMAL));
                assert!(left >= 0.0 && left + width <= 480.0, "{at:?} {y:?}");
                assert!(top >= 0.0 && top + height <= 240.0, "{at:?} {y:?}");
            }
        }
        // In the column it opens at the button's height while there is room.
        let tall = LogicalSize::new(1200.0, 800.0);
        assert_eq!(parts(containers_rect(tall, Some(214.0), Some(300.0), 4, TopRows::NORMAL)).1, 300.0);
    }

    #[test]
    fn a_history_list_is_asked_for_by_place_and_picked_by_row() {
        use nav_list::Side;
        assert_eq!(MenuCmd::parse("menu-back", Some("6")), Some(MenuCmd::NavList(Side::Back, 6)));
        assert_eq!(MenuCmd::parse("menu-forward", Some("38")), Some(MenuCmd::NavList(Side::Forward, 38)));
        assert_eq!(MenuCmd::parse("menu-nav", Some("0")), Some(MenuCmd::NavPick(0)));
        assert_eq!(MenuCmd::parse("menu-nav", Some("14")), Some(MenuCmd::NavPick(14)));
        assert_eq!(MenuCmd::parse("menu-nav", Some("15")), None);
        for name in ["menu-back", "menu-forward", "menu-nav"] {
            for bad in [None, Some(""), Some("-1"), Some("+1"), Some("1.5"), Some("1:2"), Some(" 1"), Some("65536")] {
                assert_eq!(MenuCmd::parse(name, bad), None, "{name} {bad:?}");
            }
        }
    }

    #[test]
    fn names_cover_every_command() {
        for n in MenuCmd::NAMES {
            let taken = [Some("find"), Some("1"), None].into_iter().any(|arg| MenuCmd::parse(n, arg).is_some());
            assert!(taken, "{n}");
        }
    }

    #[test]
    fn menu_sits_at_the_top_right_inside_the_window() {
        assert_eq!(parts(menu_rect(LogicalSize::new(1200.0, 900.0), 0, TopRows::NORMAL)), (928.0, 78.0, 264.0, 708.0));
        // The update row makes it a row taller.
        assert_eq!(parts(menu_rect(LogicalSize::new(1200.0, 900.0), 1, TopRows::NORMAL)), (928.0, 78.0, 264.0, 740.0));
        // So does each toolbar button that is turned off and has a row here.
        assert_eq!(parts(menu_rect(LogicalSize::new(1200.0, 900.0), 3, TopRows::NORMAL)), (928.0, 78.0, 264.0, 804.0));
        // A short window shortens it (it scrolls); a narrow one narrows it.
        assert_eq!(parts(menu_rect(LogicalSize::new(480.0, 240.0), 0, TopRows::NORMAL)), (208.0, 78.0, 264.0, 154.0));
        assert_eq!(parts(menu_rect(LogicalSize::new(480.0, 240.0), 3, TopRows::NORMAL)), (208.0, 78.0, 264.0, 154.0));
        assert_eq!(parts(menu_rect(LogicalSize::new(200.0, 240.0), 0, TopRows::NORMAL)), (8.0, 78.0, 184.0, 154.0));
        // Windows at least as large as the app's minimum (480x240) hold it.
        for (w, h) in [(480.0, 240.0), (500.0, 300.0), (1920.0, 1080.0)] {
            for extra in 0..=3 {
                let (x, y, mw, mh) = parts(menu_rect(LogicalSize::new(w, h), extra, TopRows::NORMAL));
                assert!(x >= 0.0 && y >= 0.0 && x + mw <= w && y + mh <= h, "{w}x{h}");
            }
        }
    }
}
