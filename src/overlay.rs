//! The overlay: a third child webview, made on first use, that floats over
//! the page for the address-bar suggestions, the Ctrl+H history list and the
//! question before another application is started (`policy`)
//! (design doc §1). Same origin, CSP and IPC as the UI webview.
//!
//! Suggestions never take focus: the address input keeps it and the UI
//! forwards ↑/↓/Enter/Esc here. The history list takes focus (its search box).
//! Either closes on Esc, a focus move elsewhere (the pages' DOM blur), window
//! deactivation, resize, move, scale change, tab switch, navigation and a UI
//! renderer failure.

use crate::app::{App, UserEvent};
use crate::bookmarks::Marked;
use crate::commands::{MAX_NAV_INPUT, UiCommand};
use crate::containers::ContainerId;
use crate::history::Entry;
use crate::native;
use crate::search::{CustomEngine, Search};
use crate::settings::Engine;
use crate::split_view::KeyboardIn;
use crate::store::Answer;
use crate::strip::{Closed, ClosedKey, ClosedTabs};
use crate::tabs::TabId;
use crate::top_rows::TopRows;
use crate::ui;
use crate::win::Origin;
use serde::Serialize;
use std::time::{Duration, Instant};
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::window::Theme;
use wry::{Rect, WebView};

/// Longest history-list search text (bytes).
pub const MAX_FILTER: usize = 512;
/// Row height and padding of the suggestion list (logical px); must match
/// overlay.html.
const ROW_H: f64 = 30.0;
const LIST_PAD: f64 = 10.0;
/// The typed text a search row shows at most (characters); the search itself
/// is for all of it.
const SEARCH_SHOWN_MAX: usize = 200;
/// Typed text longer than this (bytes) gets no search row.
const MAX_SEARCH_TEXT: usize = 2048;
/// The suggestion list is at least this wide, the history panel at most.
const SUGGEST_MIN_W: f64 = 360.0;
const PANEL_W: f64 = 520.0;
const PANEL_H: f64 = 560.0;
/// The launch question's size.
const LAUNCH_W: f64 = 440.0;
const LAUNCH_H: f64 = 230.0;
const CLOSE_ASK_H: f64 = 190.0;
/// How far the launch question may be moved from the middle (sideways, each
/// way) and down from under the strip, where the window has the room.
const LAUNCH_SHIFT_X: f64 = 120.0;
const LAUNCH_SHIFT_Y: f64 = 60.0;
/// The Web Store question's size (it moves as the launch question does).
const STORE_W: f64 = 460.0;
const STORE_H: f64 = 380.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
}

/// Messages from the UI's address bar and from the overlay page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayCmd {
    /// The address text changed: `x`, `w` are the address box's left edge and
    /// width (CSS px of the UI webview, which is never zoomed).
    Suggest {
        x: u16,
        w: u16,
        text: String,
    },
    /// ↑ or ↓, which the address input forwarded while suggestions are open.
    Key(Key),
    /// Enter in the address input while suggestions are open, with the text
    /// the input shows (the typed text and the completion after it, if one is
    /// shown); a row chosen with ↑/↓ wins over it.
    Enter(String),
    /// `Enter` with Alt: what it opens goes into a new tab.
    EnterTab(String),
    /// Esc, an emptied input or the input's blur.
    SuggestClose,
    /// The overlay page has loaded.
    Ready,
    /// Row `i` of the list drawn as `serial` was picked; `tab`: into a new
    /// tab behind the active one (Ctrl+click, middle click).
    Open {
        serial: u32,
        i: usize,
        tab: bool,
    },
    /// The history list lost focus.
    Close,
    /// Esc in the history list.
    Esc,
    Filter(String),
    Delete {
        serial: u32,
        i: usize,
    },
    DeleteAll,
    /// Row `i` of the "Recently closed" block of the list drawn as `serial`
    /// was picked.
    Reopen {
        serial: u32,
        i: usize,
    },
    /// The × of that row: the entry goes, its visits stay.
    Forget {
        serial: u32,
        i: usize,
    },
    ClearData,
    /// Internal: ClearBrowsingData finished (true: it succeeded). Never parsed.
    DataCleared(bool),
    /// Internal: a delete in the history list is on disk (true), or could not
    /// be written. Never parsed.
    HistoryDeleted(bool),
}

impl OverlayCmd {
    pub const NAMES: &[&str] = &[
        "suggest",
        "suggest-key",
        "suggest-enter",
        "suggest-enter-tab",
        "suggest-close",
        "ov-ready",
        "ov-open",
        "ov-close",
        "ov-esc",
        "ov-filter",
        "ov-delete",
        "ov-delete-all",
        "ov-reopen",
        "ov-forget",
        "ov-clear-data",
    ];

    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        let row = |a: &str| {
            let (g, i) = a.split_once(':')?;
            Some((g.parse::<u32>().ok()?, i.parse::<usize>().ok()?))
        };
        Some(match (name, arg) {
            ("suggest", Some(a)) => {
                let (x, rest) = a.split_once(':')?;
                let (w, text) = rest.split_once(':')?;
                if text.len() > MAX_NAV_INPUT {
                    return None;
                }
                Self::Suggest { x: x.parse().ok()?, w: w.parse().ok()?, text: text.to_string() }
            }
            ("suggest-key", Some("up")) => Self::Key(Key::Up),
            ("suggest-key", Some("down")) => Self::Key(Key::Down),
            ("suggest-enter", Some(a)) if a.len() <= MAX_NAV_INPUT => Self::Enter(a.to_string()),
            ("suggest-enter-tab", Some(a)) if a.len() <= MAX_NAV_INPUT => Self::EnterTab(a.to_string()),
            ("suggest-close", None) => Self::SuggestClose,
            ("ov-ready", None) => Self::Ready,
            ("ov-open", Some(a)) => {
                let (rest, how) = a.rsplit_once(':')?;
                let (serial, i) = row(rest)?;
                let tab = match how {
                    "t" => true,
                    "s" => false,
                    _ => return None,
                };
                Self::Open { serial, i, tab }
            }
            ("ov-close", None) => Self::Close,
            ("ov-esc", None) => Self::Esc,
            ("ov-filter", None) => Self::Filter(String::new()),
            ("ov-filter", Some(a)) if a.len() <= MAX_FILTER => Self::Filter(a.to_string()),
            ("ov-delete", Some(a)) => {
                let (serial, i) = row(a)?;
                Self::Delete { serial, i }
            }
            ("ov-delete-all", None) => Self::DeleteAll,
            ("ov-reopen", Some(a)) => {
                let (serial, i) = row(a)?;
                Self::Reopen { serial, i }
            }
            ("ov-forget", Some(a)) => {
                let (serial, i) = row(a)?;
                Self::Forget { serial, i }
            }
            ("ov-clear-data", None) => Self::ClearData,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Hidden,
    Suggest,
    History,
    /// The bookmark editor or list (see `bookmarks`).
    Bookmarks,
    /// The reading list (see `reading_list`).
    Reading,
    /// The main menu (see `menu`).
    Menu,
    /// The question before another application is started (see `policy`).
    Launch,
    /// The question before tabs are lost (see `close_ask`).
    CloseAsk,
    /// The Web Store install or removal question (see `webstore`).
    Store,
    /// The extensions page (see `ext_ui`).
    Extensions,
    /// The strip's extensions button's list (see `ext_ui`).
    ExtActions,
    /// The site information panel under the connection mark (see `site_info`).
    SiteInfo,
    /// The context menu of a tab in the strip (see `strip`).
    TabMenu,
    /// The menu of a tab group's chip in the strip (see `tab_groups`).
    GroupMenu,
    /// The workspaces panel (see `workspaces`).
    Workspaces,
    /// The update page (see `update::page`).
    Update,
    /// The downloads page (see `downloads`).
    Downloads,
    /// The "Customize" panel beside the new tab page (see `customize`).
    Customize,
}

impl Mode {
    /// A question, placed by the window's size alone: closing it answers "no".
    pub(crate) fn asks(self) -> bool {
        match self {
            Mode::Launch | Mode::CloseAsk | Mode::Store => true,
            Mode::Hidden
            | Mode::Suggest
            | Mode::History
            | Mode::Bookmarks
            | Mode::Reading
            | Mode::Menu
            | Mode::Extensions
            | Mode::ExtActions
            | Mode::SiteInfo
            | Mode::TabMenu
            | Mode::GroupMenu
            | Mode::Workspaces
            | Mode::Update
            | Mode::Downloads
            | Mode::Customize => false,
        }
    }

    /// Stays up while the window is moved or resized, its rows change or
    /// another window comes in front (a file dialog of its own): it is moved
    /// with them, and closed by what it is beside (`customize::keep`).
    pub(crate) fn stays(self) -> bool {
        match self {
            Mode::Customize => true,
            Mode::Hidden
            | Mode::Suggest
            | Mode::History
            | Mode::Bookmarks
            | Mode::Reading
            | Mode::Menu
            | Mode::Launch
            | Mode::CloseAsk
            | Mode::Store
            | Mode::Extensions
            | Mode::ExtActions
            | Mode::SiteInfo
            | Mode::TabMenu
            | Mode::GroupMenu
            | Mode::Workspaces
            | Mode::Update
            | Mode::Downloads => false,
        }
    }

    /// The list takes the keyboard (a search box, arrow keys), as opposed to
    /// the suggestions, which the address bar keeps typing into. The launch
    /// question takes it too: no keystroke may reach it from elsewhere.
    pub(crate) fn owns_keyboard(self) -> bool {
        matches!(
            self,
            Mode::History
                | Mode::Bookmarks
                | Mode::Reading
                | Mode::Menu
                | Mode::Launch
                | Mode::CloseAsk
                | Mode::Store
                | Mode::Extensions
                | Mode::ExtActions
                | Mode::SiteInfo
                | Mode::TabMenu
                | Mode::GroupMenu
                | Mode::Workspaces
                | Mode::Update
                | Mode::Downloads
                | Mode::Customize
        )
    }
}

/// A strip button that opens an overlay page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opener {
    /// The ⋮ button: the main menu.
    Menu,
    /// The extensions button: its list.
    Extensions,
    /// The padlock: the site information panel.
    Site,
    /// The new tab button: the container list.
    NewTab,
    /// The Back and Forward buttons: the tab's history (`nav_list`).
    Back,
    Forward,
    /// An item of the bookmarks bar: its menu or list (`bookmarks::bar`).
    Bar,
    /// The "Customize" button, beside the new tab page's address.
    Customize,
    /// The workspace button: its panel (`workspaces`).
    Workspaces,
}

impl Opener {
    /// The name `xb.focusButton` knows it by.
    fn name(self) -> &'static str {
        match self {
            Self::Menu => "menu",
            Self::Extensions => "extensions",
            Self::Site => "site",
            Self::NewTab => "new-tab",
            Self::Back => "back",
            Self::Forward => "forward",
            Self::Bar => "bar",
            Self::Customize => "customize",
            Self::Workspaces => "workspaces",
        }
    }
}

#[derive(Default)]
pub struct Overlay {
    view: Option<WebView>,
    ready: bool,
    pub mode: Mode,
    /// Bumped whenever a new list is drawn; picks name the list they were on.
    serial: u32,
    /// The addresses of the list drawn as `serial`.
    items: Vec<String>,
    /// The closed tabs of the history list drawn as `serial`, a row each.
    closed: Vec<ClosedKey>,
    /// For the suggestions: the open tab each row switches to (None: the
    /// row's address is loaded). Empty for other lists.
    switch: Vec<Option<SwitchRow>>,
    /// Suggestion row chosen with ↑/↓.
    sel: Option<usize>,
    /// The last suggestion row searches for the typed text (its address is
    /// the engine's search address, but ↑/↓ show the typed text for it).
    search: bool,
    /// The text typed in the address bar.
    query: String,
    /// The completion sent for `query`, if one was: the box's text with it,
    /// and the address Enter opens for that text (`history::Completion`).
    completion: Option<(String, String)>,
    /// The texts Rust has put in the address box for this list (the strip may
    /// still be catching up with the last ones).
    put: PutTexts,
    /// The address box the suggestions hang under: x and width.
    anchor: (u16, u16),
    filter: String,
    /// The window's place (position, size, scale) when it was last shown.
    placed: Option<Place>,
    /// The rows it was last shown under.
    under: Option<TopRows>,
    /// Shown once the page is ready: script and bounds.
    pending: Option<(String, Rect)>,
    built_at: Option<Instant>,
    /// From the start of the build to the first show.
    pub first_show: Option<Duration>,
    /// The webview was kept up and focused for the next page (`hand_over`).
    handed: bool,
    /// The tab whose context menu is up (`Mode::TabMenu`).
    pub menu_tab: Option<crate::tabs::TabId>,
    /// The group whose menu is up (`Mode::GroupMenu`).
    pub menu_group: Option<crate::tabs::GroupId>,
    /// The Back or Forward list asked for or up, and how many were asked for.
    pub nav: Option<crate::nav_list::NavList>,
    pub nav_asks: u32,
    /// The strip button that opened the page up, if one did: Esc gives the
    /// keyboard back to it (`OverlayCmd::Esc`). Dropped when the overlay closes
    /// and when a menu item hands the page over to another (⋮ > History): that
    /// page was not opened by the button, so Esc there puts the keyboard where
    /// a tab switch would.
    pub opener: Option<Opener>,
    /// Where a docked page (`Mode::stays`) was last moved to (`follow`), and
    /// the window then.
    followed: Option<(Place, crate::customize::Area)>,
    /// Result of the last ClearBrowsingData.
    #[cfg(feature = "selftest")]
    pub cleared: Option<bool>,
}

impl Overlay {
    pub fn view(&self) -> Option<&WebView> {
        self.view.as_ref()
    }

    /// The overlay's page has loaded (it said `ov-ready`).
    #[cfg(feature = "selftest")]
    pub fn is_ready(&self) -> bool {
        self.view.is_some() && self.ready
    }
}

/// A suggestion row as the page draws it: the address, title and marks of a
/// `Marked`, and the site's icon if one is kept.
#[derive(Serialize)]
struct Row<'a> {
    #[serde(flatten)]
    row: &'a Marked,
    /// A `data:image/png;base64,` URL (`site_icon` checks it); the page draws
    /// a page glyph without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    i: Option<String>,
}

/// The row after the others that searches for the typed text: `t` (cut to
/// `SEARCH_SHOWN_MAX` characters) with the engine `e` (`Engine::id`), and for
/// the added engine its name `n`.
#[derive(Serialize)]
struct SearchRow<'a> {
    t: &'a str,
    e: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    n: Option<&'a str>,
}

#[derive(Serialize)]
struct SuggestView<'a> {
    serial: u32,
    items: Vec<Row<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    search: Option<SearchRow<'a>>,
}

/// What `xbSuggest.set` is told besides the row count and the chosen row.
#[derive(Serialize, Default)]
struct Extra<'a> {
    /// Text to complete the address box's with: only if it still holds
    /// `Completion::t`, with the caret at its end.
    #[serde(skip_serializing_if = "Option::is_none")]
    complete: Option<Completion<'a>>,
    /// The chosen row is the search row.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    search: bool,
}

/// The texts Rust has put in the address box since the list was drawn: the
/// typed text, its completion, and each row's address (or the typed text, for
/// the search row) as ↑/↓ chose it. Enter reports the box's text, which with
/// quick keys is any of them: the strip has not yet received the later ones,
/// but a chosen row still counts. Text that is none of them was typed since.
#[derive(Debug, Default, PartialEq, Eq)]
struct PutTexts(Vec<String>);

impl PutTexts {
    /// The most texts kept: a key press adds one, and a list lives for a
    /// few presses.
    const MAX: usize = 64;

    /// A new list: the typed text, and the box's text with its completion.
    fn start(typed: &str, completed: Option<&str>) -> Self {
        Self(std::iter::once(typed).chain(completed).map(str::to_string).collect())
    }

    fn add(&mut self, text: &str) {
        if self.0.len() < Self::MAX && !self.holds(text) {
            self.0.push(text.to_string());
        }
    }

    fn holds(&self, text: &str) -> bool {
        self.0.iter().any(|t| t == text)
    }
}

/// An inline completion: `c` goes after `t`, the text it was worked out for.
#[derive(Serialize)]
struct Completion<'a> {
    t: &'a str,
    c: &'a str,
}

/// Rows of the history list's "Recently closed" block.
const CLOSED_ROWS: usize = 8;

/// A row of that block.
#[derive(Serialize)]
struct ClosedRow {
    /// The page's title; empty when it had none.
    t: String,
    /// The address as suggestions show it: no `user:password@`.
    u: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    i: Option<String>,
    /// The name and colour of the container it was in, as the strip has them.
    #[serde(skip_serializing_if = "Option::is_none")]
    c: Option<(String, &'static str)>,
    /// Tabs closed together, or a window: how many tabs. The rest of the row
    /// is the first one's, or the window's shown one.
    #[serde(skip_serializing_if = "Option::is_none")]
    n: Option<usize>,
    /// A closed window (`n` is sent then, one tab or more).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    w: bool,
}

#[derive(Serialize)]
struct HistoryView<'a> {
    serial: u32,
    closed: &'a [ClosedRow],
    items: &'a [Entry],
    total: usize,
    filter: &'a str,
    /// A private window's page has no "Clear browsing data".
    private: bool,
}

/// Background before the first paint: the panel's surface colour.
pub(crate) fn surface(theme: Theme) -> (u8, u8, u8, u8) {
    crate::theme::current().palette(matches!(theme, Theme::Dark)).surface.rgba()
}

pub(crate) fn win_size(app: &App) -> LogicalSize<f64> {
    app.win().window.inner_size().to_logical(app.win().window.scale_factor())
}

pub(crate) fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { position: LogicalPosition::new(x, y).into(), size: LogicalSize::new(w.max(1.0), h.max(1.0)).into() }
}

/// Where `rows` suggestions go, under an address box at `x` of width `w`.
fn suggest_rect(size: LogicalSize<f64>, x: f64, w: f64, rows: usize, top: TopRows) -> Rect {
    let w = w.max(SUGGEST_MIN_W).min(size.width);
    let x = x.min(size.width - w).max(0.0);
    let y = top.toolbar_bottom() - 4.0;
    let h = (rows as f64 * ROW_H + LIST_PAD).min((size.height - y).max(1.0));
    rect(x, y, w, h)
}

/// The history panel: at the right, under the strip.
pub(crate) fn panel_rect(size: LogicalSize<f64>, top: TopRows) -> Rect {
    let w = PANEL_W.min(size.width - 16.0);
    let y = top.height() + 4.0;
    rect((size.width - w - 8.0).max(0.0), y, w, PANEL_H.min(size.height - y - 8.0))
}

/// Makes the overlay webview if there is none. False if it cannot be made.
fn ensure_view(app: &mut App) -> bool {
    if app.win().overlay.view.is_some() {
        return true;
    }
    let proxy = app.proxy().clone();
    let started = Instant::now();
    let bg = surface(app.win().window.theme());
    let one = rect(0.0, 0.0, 1.0, 1.0);
    let id = app.win_id();
    #[cfg(windows)]
    let built = ui::build_overlay(&app.wins.current().window, &mut app.context, &app.environment, &proxy, id, one, bg);
    #[cfg(not(windows))]
    let built = ui::build_overlay(&app.wins.current().window, &mut app.context, &proxy, id, one, bg);
    let view = match built {
        Ok(v) => v,
        Err(e) => {
            log!("cannot create the overlay: {e}");
            return false;
        }
    };
    // Its renderer is the UI's kind: a failure reloads the UI (and drops it).
    let _ = native::attach_accelerators(&view, Origin::Win(id), &proxy);
    let _ = native::attach_overlay_process_failed(&view, id, &proxy);
    if let Err(e) = native::attach_focus(&view, move || UserEvent::OverlayFocused(id), &proxy) {
        log!("cannot watch the overlay's focus: {e:?}");
    }
    let o = &mut app.win_mut().overlay;
    o.view = Some(view);
    o.ready = false;
    o.built_at = Some(started);
    true
}

/// The radius of the overlay's corners: that of `body` in `overlay.html`
/// (`--panel-radius`).
pub(crate) fn corner() -> f64 {
    crate::theme::current().corners.panel_radius()
}

/// The window's outer position, inner size and scale factor.
type Place = (Option<(i32, i32)>, (u32, u32), u64);

fn place(app: &App) -> Place {
    let pos = app.win().window.outer_position().ok().map(|p| (p.x, p.y));
    let size = app.win().window.inner_size();
    (pos, (size.width, size.height), app.win().window.scale_factor().to_bits())
}

/// The radius the webview is clipped to in `mode`, in physical pixels: none
/// for a docked page, which runs into the window's edges.
fn clip_radius(mode: Mode, scale: f64) -> i32 {
    if mode.stays() { 0 } else { (corner() * scale).round() as i32 }
}

/// Moves the docked page that is up to `area`, if the window or its place in
/// it changed since it was last moved there. (A page still loading gets its
/// place when it is drawn, and is moved on the next pass.)
pub(crate) fn follow(app: &mut App, area: crate::customize::Area) {
    let now = (place(app), area);
    let top = app.top_rows();
    let scale = app.win().window.scale_factor();
    let o = &mut app.win_mut().overlay;
    if !o.mode.stays() || o.pending.is_some() || o.followed == Some(now) {
        return;
    }
    let Some(view) = &o.view else { return };
    let _ = view.set_bounds(area.rect());
    native::round(view, clip_radius(o.mode, scale));
    native::raise(view);
    o.followed = Some(now);
    o.placed = Some(now.0);
    o.under = Some(top);
}

/// Draws `js` in the overlay at `bounds` in `mode` (once the page is ready).
pub(crate) fn show(app: &mut App, mode: Mode, js: String, bounds: Rect) {
    if !ensure_view(app) {
        app.win_mut().overlay.handed = false;
        return;
    }
    app.win_mut().overlay.placed = Some(place(app));
    app.win_mut().overlay.under = Some(app.top_rows());
    let was = app.win().overlay.mode;
    app.win_mut().overlay.mode = mode;
    if was == Mode::Launch && mode != Mode::Launch {
        // The question is no longer on screen: it is answered "no".
        crate::policy::on_question_closed(app);
    }
    if was == Mode::Store && mode != Mode::Store {
        // The same for the Web Store question.
        crate::webstore::on_question_closed(app);
    }
    if was == Mode::CloseAsk && mode != Mode::CloseAsk {
        // And for the close question.
        crate::close_ask::on_question_closed(app);
    }
    if was.stays() && mode != was {
        // The panel does not close by itself, so a page that takes its place
        // clears it (for the others `reset` has done that).
        let o = &mut app.win_mut().overlay;
        o.opener = None;
        o.followed = None;
        if let Some(view) = &o.view {
            let _ = view.evaluate_script("xbo.clear()");
        }
    }
    if !app.win().overlay.ready {
        // The page is (re)loading: whatever focus was handed over went with
        // the old page, so the new one takes the keyboard once it is ready.
        app.win_mut().overlay.handed = false;
        app.win_mut().overlay.pending = Some((js, bounds));
        return;
    }
    let scale = app.win().window.scale_factor();
    if present(&mut app.win_mut().overlay, was, &js, bounds, scale) {
        app.win().keyboard.set(KeyboardIn::Overlay);
    }
    presented(app);
}

/// Something was just put on screen: the launch question's wait for an
/// answer starts now (not when it was asked: the page may load long after).
fn presented(app: &mut App) {
    match app.win().overlay.mode {
        Mode::Launch => crate::policy::on_question_shown(app),
        Mode::Store => crate::webstore::on_question_shown(app),
        _ => {}
    }
}

/// Runs `js` in the overlay page while it shows the launch question
/// (`policy`: the wait before "Open" starts again, the launch failed).
pub fn tell_launch(app: &App, js: &str) {
    if let (Mode::Launch, true, Some(view)) = (app.win().overlay.mode, app.win().overlay.ready, &app.win().overlay.view)
    {
        let _ = view.evaluate_script(js);
    }
}

/// The overlay, if it shows anything, above the views raised after it was.
pub fn raise(app: &App) {
    let o = &app.win().overlay;
    if o.mode != Mode::Hidden
        && let Some(view) = &o.view
    {
        native::raise(view);
    }
}

/// Draws the page. True when the keyboard has become the overlay's.
fn present(o: &mut Overlay, was: Mode, js: &str, bounds: Rect, scale: f64) -> bool {
    let Some(view) = &o.view else { return false };
    let _ = view.evaluate_script(js);
    let _ = view.set_bounds(bounds);
    native::round(view, clip_radius(o.mode, scale));
    native::raise(view);
    if was == Mode::Hidden {
        let _ = view.set_visible(true);
        if o.first_show.is_none() {
            o.first_show = o.built_at.map(|t| t.elapsed());
            crate::timing::mark("overlay-shown");
        }
    }
    // (A handed-over webview has the focus already; moving it there again
    // would blur the page, and the blur would close it.)
    let handed = std::mem::take(&mut o.handed);
    let takes = o.mode.owns_keyboard() && was != o.mode;
    takes && (handed || view.focus().is_ok())
}

/// Runs `js` in the overlay while it shows `mode` (a menu redrawing a number).
pub(crate) fn run(app: &App, mode: Mode, js: &str) {
    if app.win().overlay.mode == mode
        && let Some(view) = &app.win().overlay.view
    {
        let _ = view.evaluate_script(js);
    }
}

/// The launch question (`policy`): under the strip, near the middle. `at`
/// says where in the room around the middle (`LAUNCH_SHIFT_X`, `_Y`), each
/// from 0 to 1.
fn launch_rect(size: LogicalSize<f64>, at: (f64, f64), top: TopRows) -> Rect {
    question_rect(size, at, (LAUNCH_W, LAUNCH_H), top)
}

/// A question of `w` × `h` placed as `launch_rect` says. In a window too low
/// for all of it under the bookmarks bar, it covers the bar and starts at the
/// toolbar's lower edge.
fn question_rect(size: LogicalSize<f64>, at: (f64, f64), (w, h): (f64, f64), top: TopRows) -> Rect {
    let w = w.min(size.width - 16.0);
    let under_bar = top.height() + 4.0;
    let top = if size.height - under_bar - 8.0 < h { top.toolbar_bottom() + 4.0 } else { under_bar };
    let room = size.height - top - 8.0;
    let h = h.min(room);
    let free_x = (size.width - w).max(0.0);
    let span_x = free_x.min(2.0 * LAUNCH_SHIFT_X);
    let span_y = (room - h).clamp(0.0, LAUNCH_SHIFT_Y);
    let (ax, ay) = (at.0.clamp(0.0, 1.0), at.1.clamp(0.0, 1.0));
    rect((free_x - span_x) / 2.0 + span_x * ax, top + span_y * ay, w, h)
}

/// A place for the launch question no page can know beforehand: SipHash
/// with this process's secret random keys (`RandomState`), fresh each call.
fn launch_spot() -> (f64, f64) {
    use std::hash::BuildHasher;
    let n = std::collections::hash_map::RandomState::new().hash_one(0u8);
    ((n & 0xFFFF) as f64 / 65535.0, ((n >> 16) & 0xFFFF) as f64 / 65535.0)
}

/// Shows the launch question drawn by `js` (an `xbo.launch(..)` call) and
/// gives it the keyboard. Whatever closes the overlay answers it "no".
pub fn show_launch(app: &mut App, js: String) {
    // A page's question does not replace the user's own close question; it
    // is answered "no" instead (`policy::sync_question`).
    if app.win().overlay.mode == Mode::CloseAsk {
        return;
    }
    if app.win().overlay.mode != Mode::Launch {
        close(app);
    }
    if app.win().fullscreen.on() {
        crate::page_tools::leave_fullscreen(app);
    }
    // Somewhere new each time: a page that makes the user click one spot
    // again and again cannot know that "Open" will be there.
    let bounds = launch_rect(win_size(app), launch_spot(), app.top_rows());
    show(app, Mode::Launch, js, bounds);
}

/// Shows the close question drawn by `js` (an `xbo.closeAsk(..)` call) in the
/// middle and gives it the keyboard, wherever the keyboard was. Whatever
/// closes the overlay answers it "no".
pub fn show_close_ask(app: &mut App, js: String) {
    if app.win().fullscreen.on() {
        crate::page_tools::leave_fullscreen(app);
    }
    let bounds = question_rect(win_size(app), (0.5, 0.0), (LAUNCH_W, CLOSE_ASK_H), app.top_rows());
    show(app, Mode::CloseAsk, js, bounds);
    let o = &app.win().overlay;
    if let (Mode::CloseAsk, true, Some(view)) = (o.mode, o.ready, &o.view)
        && view.focus().is_ok()
    {
        app.win().keyboard.set(KeyboardIn::Overlay);
    }
}

/// A place for the Web Store question, as `launch_spot`; a job keeps one for
/// all its stages.
pub fn store_spot() -> (f64, f64) {
    launch_spot()
}

/// Shows the Web Store question drawn by `js` (an `xbExt.show(..)` call) at
/// `spot` and gives it the keyboard. Whatever closes the overlay answers it
/// "no" (`webstore::on_question_closed`).
pub fn show_store(app: &mut App, js: String, spot: (f64, f64)) {
    if app.win().overlay.mode != Mode::Store {
        close(app);
    }
    if app.win().fullscreen.on() {
        crate::page_tools::leave_fullscreen(app);
    }
    let bounds = question_rect(win_size(app), spot, (STORE_W, STORE_H), app.top_rows());
    show(app, Mode::Store, js, bounds);
}

/// Hides the overlay. Its last list stays known, so a pick that races the
/// close (a click blurs the address input first) still lands.
#[track_caller]
pub fn close(app: &mut App) {
    #[cfg(feature = "selftest")]
    if matches!(app.win().overlay.mode, Mode::Extensions | Mode::ExtActions | Mode::Update) {
        crate::selftest::trace(&format!(
            "{:?} page closed from {} (focus {})",
            app.win().overlay.mode,
            std::panic::Location::caller(),
            native::focus_class()
        ));
    }
    reset(app, true);
}

/// Clears the overlay's page and mode but leaves its webview shown and
/// focused, for a menu item that opens another page in it right away
/// (hiding and showing the webview blurs its page, and that blur, arriving
/// after the new page is up, would close it again). The caller must show
/// something.
pub(crate) fn hand_over(app: &mut App) {
    // The panel stays up while the keyboard is elsewhere, so whether it is in
    // the overlay is not known: closed, and the next page takes it itself.
    if app.win().overlay.mode.stays() {
        return close(app);
    }
    // Only a page that owns the keyboard is handed over; Suggest leaves the
    // keyboard in the address input, so the next page must take it.
    let was_up = app.win().overlay.mode.owns_keyboard() && app.win().overlay.view.is_some();
    reset(app, false);
    app.win_mut().overlay.opener = None;
    // (`|=`: a second hand-over of the same page, now Hidden, keeps the first.)
    app.win_mut().overlay.handed |= was_up;
}

/// As `hand_over`, for a page asked for from a row of another overlay page,
/// whose Esc goes back to the strip button `opener`: the keyboard is in the
/// overlay, so it stays where it is.
pub(crate) fn hand_over_for(app: &mut App, opener: Opener) {
    hand_over(app);
    app.win_mut().overlay.opener = Some(opener);
}

/// As `hand_over`, for a page asked for from the strip (its ⋮ button): the
/// keyboard is in the strip then, not in the overlay, even when an overlay
/// page that does not close on blur (the launch question) is still up. So
/// the next page takes the keyboard.
pub(crate) fn hand_over_from_strip(app: &mut App, opener: Option<Opener>) {
    reset(app, false);
    app.win_mut().overlay.handed = false;
    app.win_mut().overlay.opener = opener;
}

/// Gives the keyboard back to the strip button that opened the page `opener`,
/// after Esc closed it. False when there is none or the strip is hidden
/// (fullscreen): the caller puts it where a tab switch would.
fn focus_opener(app: &App, opener: Option<Opener>) -> bool {
    let Some(opener) = opener else { return false };
    if app.win().fullscreen.on() {
        return false;
    }
    app.focus_strip();
    app.win().ui.evaluate_script(&format!("xb.focusButton('{}')", opener.name())).is_ok()
}

fn reset(app: &mut App, hide: bool) {
    let o = &mut app.win_mut().overlay;
    if hide {
        o.opener = None;
    }
    let was = std::mem::take(&mut o.mode);
    o.pending = None;
    o.sel = None;
    o.nav = None;
    o.followed = None;
    // (Hidden: nothing is up, or a handed-over webview waits for its next
    // page, which must still find `handed`; a `close` before that show
    // leaves it as it is.)
    if was == Mode::Hidden {
        return;
    }
    if hide {
        // Hidden now: the next page shown must take the keyboard itself.
        o.handed = false;
    }
    if was == Mode::Launch {
        crate::policy::on_question_closed(app);
    }
    if was == Mode::Store {
        crate::webstore::on_question_closed(app);
    }
    if was == Mode::CloseAsk {
        crate::close_ask::on_question_closed(app);
    }
    let o = &mut app.win_mut().overlay;
    if let Some(view) = &o.view {
        let _ = view.evaluate_script("xbo.clear();xbBm.hide()");
        if hide {
            let _ = view.set_visible(false);
        }
    }
    if was == Mode::Suggest {
        let _ = app.win().ui.evaluate_script("xbSuggest.set(false,null)");
    }
    if was == Mode::ExtActions {
        let _ = app.win().ui.evaluate_script("xbExtBtn.expanded(false)");
    }
    if was == Mode::SiteInfo {
        let _ = app.win().ui.evaluate_script("xbSecurity.expanded(false)");
    }
}

/// Closes the overlay for a reason of its own (a page started loading, the
/// window moved or was resized, the UI failed). The history list held the
/// keyboard, so it goes back where Esc would put it, as long as Taser is
/// still the foreground window.
#[track_caller]
pub fn dismiss(app: &mut App) {
    let had_keyboard = app.win().overlay.mode.owns_keyboard();
    close(app);
    if had_keyboard && native::is_foreground(&app.win().window) {
        app.focus_after_switch();
    }
}

/// The window was resized, moved or rescaled. Closes the overlay only if the
/// window is no longer where it was when the overlay was drawn: leaving F11
/// for Ctrl+H resizes it before the list is drawn, and those events arrive
/// after it.
pub fn on_window_changed(app: &mut App) {
    let mode = app.win().overlay.mode;
    if mode != Mode::Hidden && !mode.stays() && app.win().overlay.placed != Some(place(app)) {
        dismiss(app);
    }
}

/// The rows changed height: closes what was drawn under the old ones. A
/// question stays where it is, as closing it would answer it.
pub fn on_rows_changed(app: &mut App) {
    let overlay = &app.win().overlay;
    let closes = overlay.mode != Mode::Hidden && !overlay.mode.asks() && !overlay.mode.stays();
    if closes && overlay.under != Some(app.top_rows()) {
        dismiss(app);
    }
}

/// The window lost activation. Clicks inside the window keep it active, but
/// tao also reports a child webview taking focus; so only close when another
/// window really is in front.
pub fn on_window_unfocused(app: &mut App) {
    let mode = app.win().overlay.mode;
    if mode != Mode::Hidden && !mode.stays() && !app.in_front() {
        close(app);
    }
}

/// The UI (or overlay) renderer failed, or the language changed (the pages
/// read their text when they load): drop the overlay; it is made again on
/// next use.
pub fn on_ui_failed(app: &mut App) {
    dismiss(app);
    // (The count goes on, so that an answer still on its way fits no new ask.)
    let (first_show, nav_asks) = (app.win().overlay.first_show, app.win().overlay.nav_asks);
    if let Some(view) = app.win_mut().overlay.view.take() {
        let _ = view.set_visible(false);
    }
    app.win_mut().overlay = Overlay { first_show, nav_asks, ..Overlay::default() };
}

/// Ctrl+H: opens the history list, or closes it.
pub fn toggle_history(app: &mut App) {
    if app.win().overlay.mode == Mode::History {
        close(app);
        app.focus_after_switch();
        return;
    }
    close(app);
    // Karar: the list belongs to the browser frame, so fullscreen gives way
    // first (as Ctrl+L does), and Esc never has two meanings.
    if app.win().fullscreen.on() {
        crate::page_tools::leave_fullscreen(app);
    }
    app.win_mut().overlay.filter.clear();
    render_history(app, false);
}

/// The closed tabs the history list shows above the visits: the newest
/// `CLOSED_ROWS`; none in a private window (the stack is the normal
/// windows'), and none while the search box has text in it.
fn closed_block<'a>(
    closed: &'a ClosedTabs,
    private: bool,
    filter: &str,
) -> impl Iterator<Item = (ClosedKey, &'a Closed)> {
    let rows = if private || !filter.is_empty() { 0 } else { CLOSED_ROWS };
    closed.newest_first().take(rows)
}

impl Overlay {
    /// The closed tab that row `i` of the block drawn as `serial` showed.
    fn closed_row(&self, private: bool, serial: u32, i: usize) -> Option<ClosedKey> {
        if self.mode != Mode::History || private || serial != self.serial {
            return None;
        }
        self.closed.get(i).copied()
    }
}

fn render_history(app: &mut App, keep: bool) {
    let (items, total) = app.history.list(&app.win().overlay.filter);
    let private = app.win().private;
    let (keys, closed): (Vec<ClosedKey>, Vec<ClosedRow>) =
        closed_block(&app.closed, private, &app.win().overlay.filter)
            .map(|(key, entry)| {
                let tab = entry.face();
                let w = matches!(entry, Closed::Window(_));
                let n = Some(entry.count()).filter(|&n| w || n > 1);
                let u = crate::tabs::shown_address(tab.url);
                let i = site_icon(app, &u);
                // A row for several tabs names no one container.
                let c = tab.container.filter(|_| n.is_none()).and_then(|id| app.containers.get(id));
                let c = c.map(|c| (c.name().to_owned(), c.color.name()));
                (key, ClosedRow { t: tab.title.to_owned(), u, i, c, n, w })
            })
            .unzip();
    let o = &mut app.win_mut().overlay;
    o.serial = o.serial.wrapping_add(1);
    o.items = items.iter().map(|e| e.u.clone()).collect();
    o.closed = keys;
    o.switch.clear();
    let view = HistoryView { serial: o.serial, closed: &closed, items: &items, total, filter: &o.filter, private };
    let Ok(json) = serde_json::to_string(&view) else { return };
    let js = format!("xbo.history({json},{keep})");
    let bounds = panel_rect(win_size(app), app.top_rows());
    show(app, Mode::History, js, bounds);
}

fn suggest(app: &mut App, x: u16, w: u16, text: String) {
    // No page that holds the keyboard gives way to suggestions (the launch
    // question would be answered by a keystroke). The panel does: it stays up
    // while the keyboard is in the address box, and typing there starts a
    // visit.
    let mode = app.win().overlay.mode;
    if app.win().fullscreen.on() || (mode.owns_keyboard() && !mode.stays()) {
        return;
    }
    // "?words" asks for a search: the rows are matched on the words, and the
    // mark alone has none.
    let words = crate::url::after_search_mark(&text);
    if words == Some("") {
        close(app);
        return;
    }
    let words = words.unwrap_or(&text);
    // First: it loads the bookmarks the tab rows' stars are read from.
    let others = crate::bookmarks::suggest(app, words);
    let tabs: Vec<(TabId, Marked)> = app
        .win()
        .tabs
        .matching(words, crate::tabs::MAX_TAB_SUGGESTIONS)
        .into_iter()
        .map(|m| {
            let raw = app.win().tabs.get(m.id).map_or(m.url.as_str(), |t| t.url.as_str());
            let b = app.bookmarks.contains(raw) || app.bookmarks.contains(&m.url);
            (m.id, Marked { u: m.url, t: m.title, b, s: true })
        })
        .collect();
    let (found, switch) = with_open_tabs(tabs, others, crate::history::SUGGESTIONS);
    let switch =
        switch.into_iter().map(|tab| tab.map(|tab| SwitchRow { tab, container: app.container_of(tab) })).collect();
    let engines = crate::search::current();
    let search = search_row(&engines, &text);
    // What the address box may complete the typed text with, from the best
    // row that starts with it; the strip applies it if the text is unchanged.
    let completion = crate::history::completion(&text, found.iter().map(|m| m.u.as_str()));
    let extra = Extra { complete: completion.as_ref().map(|c| Completion { t: &text, c: &c.rest }), search: false };
    let extra = serde_json::to_string(&extra).unwrap_or_else(|_| "null".into());
    let completed = completion.map(|c| (format!("{text}{}", c.rest), c.open));
    let icons: Vec<Option<String>> = found.iter().map(|m| site_icon(app, &m.u)).collect();
    let rows = found.len() + usize::from(search.is_some());
    let shown: String = search.iter().flat_map(|s| s.words.chars()).take(SEARCH_SHOWN_MAX).collect();
    let view = SuggestView {
        serial: 0,
        items: found.iter().zip(icons).map(|(row, i)| Row { row, i }).collect(),
        search: search.as_ref().map(|s| SearchRow {
            t: &shown,
            e: s.engine.id(),
            n: engines.custom.as_ref().filter(|_| s.engine == Engine::Custom).map(CustomEngine::name),
        }),
    };
    let o = &mut app.win_mut().overlay;
    o.anchor = (x, w);
    o.put = PutTexts::start(&text, completed.as_ref().map(|(shown, _)| shown.as_str()));
    o.query = text;
    o.completion = completed;
    o.sel = None;
    if rows == 0 {
        close(app);
        return;
    }
    o.serial = o.serial.wrapping_add(1);
    o.items = found.iter().map(|s| s.u.clone()).chain(search.map(|s| s.url)).collect();
    o.switch = switch;
    o.search = view.search.is_some();
    let view = SuggestView { serial: o.serial, ..view };
    let Ok(json) = serde_json::to_string(&view) else { return };
    let bounds = suggest_rect(win_size(app), f64::from(x), f64::from(w), rows, app.top_rows());
    show(app, Mode::Suggest, format!("xbo.suggest({json})"), bounds);
    if app.win().overlay.mode == Mode::Suggest {
        // The row count, no row chosen: the strip announces "N suggestions".
        let _ = app.win().ui.evaluate_script(&format!("xbSuggest.set(true,null,null,-1,{rows},{extra})"));
    }
}

/// What the search row searches for, and where.
#[derive(Debug, PartialEq, Eq)]
struct TypedSearch {
    engine: Engine,
    words: String,
    url: String,
}

/// The search row for typed `text`, as Enter would search: a keyword's engine
/// for the words after it, else the chosen engine for all of the text. None
/// where the address bar would not search: nothing typed, an address it
/// refuses (`javascript:`), or more than `MAX_SEARCH_TEXT` bytes (such text
/// is still opened with Enter).
fn search_row(search: &Search, text: &str) -> Option<TypedSearch> {
    if text.len() > MAX_SEARCH_TEXT {
        return None;
    }
    match crate::url::resolve_address_bar(text, search) {
        crate::url::Resolved::Url(_) => {
            let text = crate::url::cleaned(crate::url::after_search_mark(text).unwrap_or(text));
            let (engine, words) = search.keyword(&text).unwrap_or((search.engine, &text));
            Some(TypedSearch { engine, words: words.to_string(), url: search.url_on(engine, words) })
        }
        crate::url::Resolved::Empty | crate::url::Resolved::Blocked | crate::url::Resolved::Settings(_) => None,
    }
}

/// The icon kept for the site of a suggestion's address, found as the new
/// tab page finds it (the site's own, else the registrable domain's): a
/// `data:image/png;base64,` URL, which is all the overlay page puts in an
/// image, so it is checked here once more.
pub(crate) fn site_icon(app: &App, url: &str) -> Option<String> {
    if !crate::url::is_web_url(url) {
        return None;
    }
    app.icons
        .get(crate::history::site_of(url))
        .or_else(|| app.icons.get(&crate::history::group_of(url)))
        .filter(|icon| icon.starts_with(crate::native::PNG_DATA_PREFIX))
}

/// The suggestion rows: the open tabs that match first ("Switch to tab"),
/// then history and bookmarks without the addresses those tabs already
/// show (compared as `tabs::shown_address` gives them, so a bookmark with a
/// `#fragment` is the same page), at most `limit` in all; and the tab each
/// row switches to.
fn with_open_tabs(tabs: Vec<(TabId, Marked)>, others: Vec<Marked>, limit: usize) -> (Vec<Marked>, Vec<Option<TabId>>) {
    let mut rows = Vec::with_capacity(limit);
    let mut switch = Vec::with_capacity(limit);
    let mut open = Vec::new();
    for (id, row) in tabs.into_iter().take(limit) {
        open.push(crate::tabs::shown_address(&row.u));
        rows.push(row);
        switch.push(Some(id));
    }
    for row in others {
        if rows.len() >= limit {
            break;
        }
        if !open.contains(&crate::tabs::shown_address(&row.u)) {
            rows.push(row);
            switch.push(None);
        }
    }
    (rows, switch)
}

/// The open tab a "switch to tab" row stands for, and its container when the
/// list was drawn: known also when the tab has closed since.
#[derive(Debug, Clone, Copy)]
struct SwitchRow {
    tab: TabId,
    container: Option<ContainerId>,
}

/// Where a picked or entered address opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenIn {
    /// The active tab; a "switch to tab" row brings its own tab instead.
    Here,
    /// A new tab behind the active one (Ctrl+click, middle click).
    Behind,
    /// A new tab in front (Alt+Enter).
    Front,
}

/// Closes the list and opens `url` there. `of` is set for a "switch to tab"
/// row.
fn open_at(app: &mut App, url: &str, place: OpenIn, of: Option<SwitchRow>) {
    // A new tab is in the container of the tab whose row was picked; else
    // Alt+Enter stays in the active tab's, and a row clicked into the
    // background is outside containers.
    let container = match of {
        Some(row) => row.container,
        None => match place {
            OpenIn::Front => app.active_container(),
            OpenIn::Here | OpenIn::Behind => None,
        },
    };
    close(app);
    match place {
        OpenIn::Here => app.navigate(url),
        OpenIn::Front => app.navigate_new_tab(url, true, container),
        OpenIn::Behind => {
            app.navigate_new_tab(url, false, container);
            // The click was in the list, which is hidden now: the page shown
            // gets the keyboard (a blank one: the address bar).
            app.focus_after_switch();
        }
    }
}

/// Row `i` of the suggestions was picked: its tab comes to the front, or
/// its address opens (also when that tab has closed since, or when a new
/// tab was asked for).
fn pick_suggestion(app: &mut App, i: usize, url: String, place: OpenIn) {
    let row = app.win().overlay.switch.get(i).copied().flatten();
    let o = &mut app.win_mut().overlay;
    o.query.clear();
    o.completion = None;
    match row {
        Some(row) if place == OpenIn::Here && app.win().tabs.get(row.tab).is_some() => {
            close(app);
            app.activate(row.tab);
        }
        _ => open_at(app, &url, place, row),
    }
}

/// Enter in the address input while the UI had the suggestions open. `shown`
/// is what the input holds (the typed text and its completion), so Enter opens
/// what the user sees.
fn on_enter(app: &mut App, shown: String, place: OpenIn) {
    let o = &mut app.win_mut().overlay;
    // Karar: Enter goes through here, so a ↓ just before it is never lost. The
    // chosen row counts only while the box holds a text Rust put there (the
    // strip may not have the latest yet: ↓ ↓ Enter in a blink). Text typed
    // since is what Enter opens, whatever row was chosen before it. An empty
    // text is one too long to send: the row stands.
    let chosen = o.sel.filter(|_| o.mode == Mode::Suggest).and_then(|i| Some((i, o.items.get(i)?.clone())));
    if let Some((i, url)) = chosen
        && (shown.is_empty() || o.put.holds(&shown))
    {
        return pick_suggestion(app, i, url, place);
    }
    let query = std::mem::take(&mut o.query);
    // A completion opens the address it came from, not the text read again
    // (`http://nas/` is not a search for "nas").
    let target = match o.completion.take() {
        Some((text, open)) if text == shown => open,
        _ if shown.trim().is_empty() => query,
        _ => shown,
    };
    // With the list closed, the UI forwarded Enter just before learning of
    // it: it kept the key from navigating, so do it here.
    if o.mode == Mode::Suggest || !target.is_empty() {
        open_at(app, &target, place, None);
    }
}

fn on_key(app: &mut App, key: Key) {
    let win = app.wins.current_mut();
    let o = &mut win.overlay;
    if o.mode != Mode::Suggest {
        return;
    }
    let n = o.items.len();
    o.sel = match (key, o.sel) {
        (Key::Down, None) => Some(0),
        (Key::Down, Some(i)) if i + 1 < n => Some(i + 1),
        (Key::Up, None) => n.checked_sub(1),
        (Key::Up, Some(i)) if i > 0 => Some(i - 1),
        _ => None,
    };
    // The search row has an address of its own; the input shows the typed text.
    let search = o.search && o.sel.is_some_and(|i| i + 1 == n);
    let shown = o.sel.filter(|_| !search).and_then(|i| o.items.get(i)).unwrap_or(&o.query);
    o.put.add(shown);
    let text = serde_json::to_string(shown).unwrap_or_else(|_| "null".into());
    // A row that switches tabs is announced as such (the list never takes
    // focus, so a screen reader hears only the address box): its tab's title.
    let tab = o.sel.and_then(|i| o.switch.get(i).copied().flatten()).and_then(|row| win.tabs.get(row.tab));
    let tab = tab.map(|t| if t.title.trim().is_empty() { shown.clone() } else { t.title.clone() });
    let tab = serde_json::to_string(&tab).unwrap_or_else(|_| "null".into());
    let sel = o.sel.map_or(-1, |i| i as i64);
    if let Some(view) = &o.view {
        let _ = view.evaluate_script(&format!("xbo.select({sel})"));
    }
    let extra = serde_json::to_string(&Extra { complete: None, search }).unwrap_or_else(|_| "null".into());
    let _ = app.win().ui.evaluate_script(&format!("xbSuggest.set(true,{text},{tab},{sel},{n},{extra})"));
}

pub fn on_command(app: &mut App, cmd: OverlayCmd) {
    match cmd {
        OverlayCmd::Suggest { x, w, text } => suggest(app, x, w, text),
        OverlayCmd::Key(key) => on_key(app, key),
        OverlayCmd::Enter(shown) => on_enter(app, shown, OpenIn::Here),
        OverlayCmd::EnterTab(shown) => on_enter(app, shown, OpenIn::Front),
        OverlayCmd::SuggestClose => {
            if app.win().overlay.mode == Mode::Suggest {
                close(app);
            }
        }
        OverlayCmd::Ready => {
            let scale = app.win().window.scale_factor();
            let o = &mut app.win_mut().overlay;
            o.ready = true;
            if let Some((js, bounds)) = o.pending.take() {
                if present(o, Mode::Hidden, &js, bounds, scale) {
                    app.win().keyboard.set(KeyboardIn::Overlay);
                }
                presented(app);
                // A setting may have changed while the page loaded.
                crate::customize::redraw(app);
            }
        }
        OverlayCmd::Open { serial, i, tab } => {
            let place = if tab { OpenIn::Behind } else { OpenIn::Here };
            let o = &mut app.win_mut().overlay;
            if serial == o.serial
                && let Some(url) = o.items.get(i).cloned()
            {
                if o.mode == Mode::Suggest {
                    pick_suggestion(app, i, url, place);
                } else {
                    o.query.clear();
                    open_at(app, &url, place, None);
                }
            }
        }
        OverlayCmd::Close => {
            // Sent on blur. A page that took the keyboard without a press
            // closes nothing: it is handed back (`App::on_view_focused`).
            if app.blur_from_a_grab() {
                return;
            }
            // (The launch question answers its own blur: "launch-cancel",
            // after a moment to see whether the keyboard comes back. The
            // close question stays up.)
            // While the self-test has Taser count as in front
            // (`App::foreground`), a blur that only comes from the window
            // really being behind another program is no focus move.
            #[cfg(feature = "selftest")]
            let pretend = app.foreground == Some(true) && !native::is_foreground(&app.win().window);
            #[cfg(not(feature = "selftest"))]
            let pretend = false;
            if !pretend
                && app.win().overlay.mode.owns_keyboard()
                && !app.win().overlay.mode.stays()
                && !matches!(app.win().overlay.mode, Mode::Launch | Mode::CloseAsk | Mode::Store)
            {
                crate::bookmarks::closing_on_blur(app);
                close(app);
            }
        }
        OverlayCmd::Esc if app.win().overlay.mode == Mode::TabMenu => crate::strip::leave_menu(app),
        OverlayCmd::Esc if app.win().overlay.mode == Mode::GroupMenu => crate::tab_groups::leave_menu(app),
        // While it downloads, Esc is "Cancel"; else it closes the page.
        OverlayCmd::Esc if app.win().overlay.mode == Mode::Update => crate::update::page::on_esc(app),
        OverlayCmd::Esc => {
            if app.win().overlay.mode == Mode::Store {
                crate::webstore::on_user_no(app);
            }
            // Back to the strip button that opened the page, if one did.
            let opener = app.win().overlay.opener;
            close(app);
            if !focus_opener(app, opener) {
                app.focus_after_switch();
            }
        }
        OverlayCmd::Filter(text) => {
            if app.win().overlay.mode == Mode::History {
                app.win_mut().overlay.filter = text;
                render_history(app, true);
            }
        }
        OverlayCmd::Delete { serial, i } => {
            let o = &app.win().overlay;
            if o.mode == Mode::History
                && serial == o.serial
                && let Some(url) = o.items.get(i).cloned()
            {
                app.history.delete_url(&url);
                crate::import::on_history_deleted(app);
                // Nor may Ctrl+Shift+T bring back the address just deleted.
                app.closed.forget(&url);
                render_history(app, true);
                // The row is gone from the list: only a failure is said.
                let tell = history_deleted(app);
                app.history.on_written(Answer::new(move |ok| {
                    if !ok {
                        tell(false);
                    }
                }));
            }
        }
        OverlayCmd::DeleteAll => {
            if app.win().overlay.mode == Mode::History {
                app.clear_history(None);
                // Ctrl+Shift+T must not bring back what was just deleted.
                app.closed.clear();
                render_history(app, true);
                // Said to be deleted once both files are written.
                let [history, icons] = Answer::new(history_deleted(app)).split();
                app.history.on_written(history);
                app.icons.on_written(icons);
            }
        }
        // The row names a tab, not a place in the stack (another window may
        // have closed or reopened one since): the tab it showed, or nothing.
        // A tab that left the stack or did not open: draw the list as it is.
        OverlayCmd::Reopen { serial, i } => {
            let private = app.win().private;
            if let Some(key) = app.win().overlay.closed_row(private, serial, i)
                && !crate::strip::reopen(app, key)
            {
                refresh(app);
            }
        }
        OverlayCmd::Forget { serial, i } => {
            let private = app.win().private;
            if let Some(key) = app.win().overlay.closed_row(private, serial, i) {
                app.closed.take(key);
                render_history(app, true);
            }
        }
        // It clears the normal profile: not from a private window, whose page
        // has no button for it (a command that comes anyway is not obeyed).
        OverlayCmd::ClearData if app.win().private => {}
        OverlayCmd::ClearData => {
            if app.win().overlay.mode == Mode::History {
                clear_data(app, crate::settings::ClearRange::All);
                render_history(app, true);
            }
        }
        OverlayCmd::DataCleared(ok) => {
            #[cfg(feature = "selftest")]
            {
                app.win_mut().overlay.cleared = Some(ok);
            }
            // The settings tab that asked words the outcome itself.
            crate::settings::on_cleared(app, ok);
            if let Some(view) = &app.win().overlay.view {
                let _ = view.evaluate_script(&format!("xbo.cleared({ok})"));
            }
        }
        OverlayCmd::HistoryDeleted(ok) => {
            if let Some(view) = &app.win().overlay.view {
                let _ = view.evaluate_script(&format!("xbo.deleted({ok})"));
            }
        }
    }
}

/// Sends the window's history list the outcome of a delete it asked for, from
/// whichever thread learns it.
fn history_deleted(app: &App) -> impl FnOnce(bool) + Send + 'static {
    let proxy = app.proxy().clone();
    let win = app.win_id();
    move |ok| {
        let _ = proxy.send_event(UserEvent::Ui(win, UiCommand::Overlay(OverlayCmd::HistoryDeleted(ok))));
    }
}

/// Redraws the open list or suggestions from the history as it is now
/// (the file finished loading after they were drawn).
pub fn refresh(app: &mut App) {
    match app.win().overlay.mode {
        Mode::History => render_history(app, true),
        // Not while ↑/↓ has a row chosen: the list would move under it.
        Mode::Suggest if app.win().overlay.sel.is_none() => {
            let (x, w) = app.win().overlay.anchor;
            let text = app.win().overlay.query.clone();
            suggest(app, x, w, text);
        }
        // The bookmark list is redrawn by `bookmarks` itself on every change.
        Mode::Suggest
        | Mode::Hidden
        | Mode::Bookmarks
        | Mode::Reading
        | Mode::Menu
        | Mode::Launch
        | Mode::CloseAsk
        | Mode::Store
        | Mode::Extensions
        | Mode::ExtActions
        | Mode::SiteInfo
        | Mode::TabMenu
        | Mode::GroupMenu
        | Mode::Workspaces
        | Mode::Update
        // The downloads page is redrawn by `downloads` itself on every change,
        // the panel with the settings it shows (`customize::render`).
        | Mode::Downloads
        | Mode::Customize => {}
    }
}

/// "Clear browsing data": the history file, and the profiles' cookies
/// and DOM storage plus the disk cache, not the extensions' own storage
/// (see `native::clear_browsing_data_of`); of `range` only. The recently
/// closed tabs have no time of their own: any range forgets all of them.
pub fn clear_data(app: &mut App, range: crate::settings::ClearRange) {
    let since = range.start(crate::history::now_secs());
    let history = app.clear_history(since);
    app.closed.clear();
    let proxy = app.proxy().clone();
    let win = app.win_id();
    // Told once the two files are written and WebView2 has answered, so that
    // nothing is called cleared while the disk still has it.
    let done = Answer::new(move |ok| {
        let _ = proxy.send_event(UserEvent::Ui(win, UiCommand::Overlay(OverlayCmd::DataCleared(ok && history))));
    });
    let [history_file, icons_file, profiles] = done.split();
    app.history.on_written(history_file);
    app.icons.on_written(icons_file);
    // The pages' profiles (the default one and the containers'), never the
    // UI's own (`ui::UI_PROFILE`). Where a profile has no page open, a hidden
    // blank one is made for it and kept until the answer comes
    // (`settings::on_cleared`).
    app.settings.scratch =
        crate::exit_clear::clear_all_profiles(app, native::ClearKinds::ALL, since, move |ok| profiles.send(ok));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Density;

    #[test]
    fn only_pages_that_own_the_keyboard_are_handed_over() {
        // Suggest keeps the keyboard in the address input: the page that
        // replaces it must take the focus itself.
        assert!(!Mode::Suggest.owns_keyboard() && !Mode::Hidden.owns_keyboard());
        for m in [
            Mode::History,
            Mode::Bookmarks,
            Mode::Menu,
            Mode::Launch,
            Mode::CloseAsk,
            Mode::Store,
            Mode::Extensions,
            Mode::ExtActions,
            Mode::SiteInfo,
            Mode::TabMenu,
            Mode::GroupMenu,
            Mode::Workspaces,
            Mode::Update,
            Mode::Downloads,
            Mode::Customize,
        ] {
            assert!(m.owns_keyboard());
        }
    }

    fn row(u: &str, s: bool) -> Marked {
        Marked { u: u.into(), t: String::new(), b: false, s }
    }

    #[test]
    fn open_tabs_come_first_and_their_addresses_once() {
        let tabs = vec![(7, row("https://a.example/", true)), (9, row("https://b.example/", true))];
        let others: Vec<Marked> = [
            "https://b.example/",
            "https://a.example/#part",
            "https://c.example/",
            "https://a.example/",
            "https://d.example/",
            "https://e.example/",
        ]
        .iter()
        .map(|u| row(u, false))
        .collect();
        let (rows, switch) = with_open_tabs(tabs.clone(), others.clone(), 4);
        let urls: Vec<&str> = rows.iter().map(|r| r.u.as_str()).collect();
        assert_eq!(urls, ["https://a.example/", "https://b.example/", "https://c.example/", "https://d.example/"]);
        assert_eq!(switch, [Some(7), Some(9), None, None]);
        assert_eq!(rows.iter().map(|r| r.s).collect::<Vec<_>>(), [true, true, false, false]);
        // No open tab matches: the list is history and bookmarks as before.
        let (rows, switch) = with_open_tabs(Vec::new(), others.clone(), 8);
        assert_eq!(rows, others);
        assert_eq!(switch, [None; 6]);
        // Never more than the limit, tabs included.
        let (rows, switch) = with_open_tabs(tabs, others, 1);
        assert_eq!((rows.len(), switch), (1, vec![Some(7)]));
        assert!(with_open_tabs(Vec::new(), Vec::new(), 8).0.is_empty());
    }

    #[test]
    fn only_a_tab_row_says_it_switches() {
        let json = serde_json::to_string(&[row("https://a.example/", true), row("https://b.example/", false)]).unwrap();
        assert_eq!(
            json,
            r#"[{"u":"https://a.example/","t":"","b":false,"s":true},{"u":"https://b.example/","t":"","b":false}]"#
        );
    }

    fn parts(r: Rect) -> (f64, f64, f64, f64) {
        let (p, s) = (r.position.to_logical::<f64>(1.0), r.size.to_logical::<f64>(1.0));
        (p.x, p.y, s.width, s.height)
    }

    #[test]
    fn parses_overlay_messages() {
        let p = OverlayCmd::parse;
        assert_eq!(p("suggest-key", Some("down")), Some(OverlayCmd::Key(Key::Down)));
        assert_eq!(p("suggest-enter", Some("youtube.com")), Some(OverlayCmd::Enter("youtube.com".into())));
        assert_eq!(p("suggest-enter", Some("")), Some(OverlayCmd::Enter(String::new())));
        assert_eq!(p("suggest-enter", Some("a:b c")), Some(OverlayCmd::Enter("a:b c".into())));
        assert_eq!(p("suggest-enter", Some(&"a".repeat(MAX_NAV_INPUT + 1))), None);
        assert_eq!(p("suggest-enter-tab", Some("a:b c")), Some(OverlayCmd::EnterTab("a:b c".into())));
        assert_eq!(p("suggest-enter-tab", Some("")), Some(OverlayCmd::EnterTab(String::new())));
        assert_eq!(p("suggest-enter-tab", Some(&"a".repeat(MAX_NAV_INPUT + 1))), None);
        assert_eq!(p("suggest-enter-tab", None), None);
        assert!(OverlayCmd::NAMES.contains(&"suggest-enter-tab"));
        assert_eq!(p("ov-open", Some("3:7:s")), Some(OverlayCmd::Open { serial: 3, i: 7, tab: false }));
        assert_eq!(p("ov-open", Some("3:7:t")), Some(OverlayCmd::Open { serial: 3, i: 7, tab: true }));
        for a in ["", "t", "3:t", "3:7", "3:7:", "3:7:T", "3:7:x", "3:7:t:t", "3:7:9:t", ":7:t", "3::t", "3:-1:t"] {
            assert_eq!(p("ov-open", Some(a)), None, "{a}");
        }
        assert_eq!(p("ov-open", Some(&format!("3:{}:t", "9".repeat(4096)))), None);
        assert_eq!(p("ov-open", None), None);
        assert_eq!(p("ov-delete", Some("3:0")), Some(OverlayCmd::Delete { serial: 3, i: 0 }));
        assert_eq!(p("ov-reopen", Some("3:7")), Some(OverlayCmd::Reopen { serial: 3, i: 7 }));
        assert!(OverlayCmd::NAMES.contains(&"ov-reopen"));
        for a in ["", "1", "1:", ":1", "-1:0", "1:-1", "4294967296:0", "1:99999999999999999999999", "1:2:3", "1:1.0"] {
            assert_eq!(p("ov-reopen", Some(a)), None, "{a}");
        }
        assert_eq!(p("ov-reopen", None), None);
        assert_eq!(p("ov-forget", Some("3:7")), Some(OverlayCmd::Forget { serial: 3, i: 7 }));
        assert!(OverlayCmd::NAMES.contains(&"ov-forget"));
        for a in ["", "1", "1:", ":1", "-1:0", "1:-1", "4294967296:0", "1:99999999999999999999999", "1:2:3", "1:1.0"] {
            assert_eq!(p("ov-forget", Some(a)), None, "{a}");
        }
        assert_eq!(p("ov-forget", None), None);
        assert_eq!(p("ov-filter", None), Some(OverlayCmd::Filter(String::new())));
        assert_eq!(p("ov-filter", Some("a:b")), Some(OverlayCmd::Filter("a:b".into())));
        assert_eq!(p("ov-filter", Some(&"a".repeat(MAX_FILTER + 1))), None);
        assert_eq!(p("suggest", Some(&format!("0:1:{}", "a".repeat(MAX_NAV_INPUT + 1)))), None);
        for (n, a) in [
            ("suggest", Some("-1:5:a")),
            ("suggest", Some("1:70000:a")),
            ("ov-open", Some("1:-1")),
            ("ov-open", Some("x:1")),
            ("ov-delete", None),
            ("ov-delete-all", Some("")),
            ("ov-clear-data", Some("1")),
            ("suggest-close", Some("")),
            ("suggest-enter", None),
            // Enter carries the input's text now; the plain key is gone.
            ("suggest-key", Some("enter")),
            ("ov-ready", Some("x")),
        ] {
            assert_eq!(p(n, a), None, "{n} {a:?}");
        }
    }

    #[test]
    fn the_closed_block_is_the_newest_few_in_a_normal_window_with_an_empty_search() {
        let mut c = ClosedTabs::default();
        for i in 0..CLOSED_ROWS + 3 {
            c.push(&format!("https://e.test/{i}"), i);
        }
        let urls =
            |private, filter| -> Vec<&str> { closed_block(&c, private, filter).map(|(_, e)| e.face().url).collect() };
        assert_eq!(urls(false, "").len(), CLOSED_ROWS);
        assert_eq!(urls(false, "").first(), Some(&"https://e.test/10"), "newest first");
        assert_eq!(urls(false, "").last(), Some(&"https://e.test/3"));
        assert!(urls(true, "").is_empty(), "a private window");
        assert!(urls(false, "e").is_empty(), "a search");
        assert!(urls(false, " ").is_empty(), "any text");
    }

    /// For both `ov-reopen` and `ov-forget`.
    #[test]
    fn a_pick_of_a_closed_row_names_a_row_of_the_list_on_screen_in_a_normal_window() {
        let mut c = ClosedTabs::default();
        c.push("https://a.test/", 0);
        let key = c.newest_first().next().expect("just pushed").0;
        let o = Overlay { mode: Mode::History, serial: 4, closed: vec![key], ..Overlay::default() };
        assert_eq!(o.closed_row(false, 4, 0), Some(key));
        assert_eq!(o.closed_row(true, 4, 0), None, "a private window");
        assert_eq!(o.closed_row(false, 3, 0), None, "an older list");
        assert_eq!(o.closed_row(false, 4, 1), None, "no such row");
        let o = Overlay { mode: Mode::Suggest, ..o };
        assert_eq!(o.closed_row(false, 4, 0), None, "not the history list");
    }

    #[test]
    fn a_row_carries_its_icon_and_the_search_row_its_engine() {
        let marked = row("https://a.example/", false);
        let rows =
            vec![Row { row: &marked, i: Some("data:image/png;base64,AAAA".into()) }, Row { row: &marked, i: None }];
        let view =
            SuggestView { serial: 3, items: rows, search: Some(SearchRow { t: "a \"b\"", e: "google", n: None }) };
        assert_eq!(
            serde_json::to_string(&view).unwrap(),
            r#"{"serial":3,"items":[{"u":"https://a.example/","t":"","b":false,"i":"data:image/png;base64,AAAA"},{"u":"https://a.example/","t":"","b":false}],"search":{"t":"a \"b\"","e":"google"}}"#
        );
        let added = SearchRow { t: "a", e: "custom", n: Some("<b>") };
        assert_eq!(serde_json::to_string(&added).unwrap(), r#"{"t":"a","e":"custom","n":"<b>"}"#);
        let none = SuggestView { serial: 0, items: Vec::new(), search: None };
        assert_eq!(serde_json::to_string(&none).unwrap(), r#"{"serial":0,"items":[]}"#);
    }

    #[test]
    fn enter_trusts_a_row_while_the_box_holds_a_text_rust_put_there() {
        // "ex" typed, completed to "example.com"; then ↓ ↓ in a blink: row 0's
        // address has reached the box, row 1's has not yet.
        let mut put = PutTexts::start("ex", Some("example.com"));
        put.add("https://example.com/");
        put.add("https://tab.example/");
        for text in ["ex", "example.com", "https://example.com/", "https://tab.example/"] {
            assert!(put.holds(text), "{text}");
        }
        // Text typed since, or edited, is none of them.
        for text in ["exa", "example.com/x", "https://example.com", ""] {
            assert!(!put.holds(text), "{text:?}");
        }
        // No completion: only the typed text to begin with; each text once.
        let mut put = PutTexts::start("ex", None);
        put.add("ex");
        put.add("ex");
        assert_eq!(put, PutTexts(vec!["ex".to_string()]));
        // Never more than MAX, however many keys are pressed.
        for i in 0..2 * PutTexts::MAX {
            put.add(&format!("row {i}"));
        }
        assert_eq!(put.0.len(), PutTexts::MAX);
    }

    #[test]
    fn the_strip_is_told_the_completion_with_the_text_it_is_for() {
        let json = |e: &Extra| serde_json::to_string(e).unwrap();
        assert_eq!(json(&Extra::default()), "{}");
        assert_eq!(
            json(&Extra { complete: Some(Completion { t: "yo", c: "utube.com" }), search: false }),
            r#"{"complete":{"t":"yo","c":"utube.com"}}"#
        );
        assert_eq!(json(&Extra { complete: None, search: true }), r#"{"search":true}"#);
        // Text with quotes and script stays inside its string.
        let text = "y\"</script>";
        let out = json(&Extra { complete: Some(Completion { t: text, c: "\u{2028}" }), search: false });
        assert!(serde_json::from_str::<serde_json::Value>(&out).is_ok(), "{out}");
    }

    #[test]
    fn the_search_row_is_for_text_the_address_bar_would_search_or_open() {
        let search = Search { engine: Engine::Google, custom: None };
        let row = |text: &str| search_row(&search, text);
        let found = |engine: Engine, words: &str| {
            Some(TypedSearch { engine, words: words.to_string(), url: search.url_on(engine, words) })
        };
        assert_eq!(row("exa mple"), found(Engine::Google, "exa mple"));
        assert_eq!(row("  exa mple  "), row("exa mple"));
        assert_eq!(row("example.com"), found(Engine::Google, "example.com"));
        assert_eq!(row("? exa mple"), row("exa mple"));
        for refused in ["", "   ", "?", "javascript:alert(1)", "file:///c:/x", "C:\\Users"] {
            assert_eq!(row(refused), None, "{refused:?}");
        }
        assert!(row(&"a".repeat(MAX_SEARCH_TEXT)).is_some());
        assert_eq!(row(&"a".repeat(MAX_SEARCH_TEXT + 1)), None);
    }

    #[test]
    fn the_search_row_and_enter_agree_about_keywords() {
        let custom = CustomEngine::new("Wiki", "https://a.test/w?s=%s").ok();
        let search = Search { engine: Engine::DuckDuckGo, custom };
        for (text, engine, words) in [
            ("@g rust", Engine::Google, "rust"),
            (" @b  two words ", Engine::Bing, "two words"),
            ("@c rust", Engine::Custom, "rust"),
            ("? @g rust", Engine::Google, "rust"),
            ("? example.com", Engine::DuckDuckGo, "example.com"),
            // Not keyword searches: all of it goes to the chosen engine.
            ("b vitamini", Engine::DuckDuckGo, "b vitamini"),
            ("@g", Engine::DuckDuckGo, "@g"),
            ("@gmail nedir", Engine::DuckDuckGo, "@gmail nedir"),
            ("@g\trust", Engine::DuckDuckGo, "@grust"),
        ] {
            let row = search_row(&search, text).unwrap();
            assert_eq!((row.engine, row.words.as_str()), (engine, words), "{text:?}");
            assert_eq!(crate::url::resolve_address_bar(text, &search), crate::url::Resolved::Url(row.url), "{text:?}");
        }
    }

    #[test]
    fn suggestion_list_sits_under_the_address_box_inside_the_window() {
        let size = LogicalSize::new(1200.0, 800.0);
        assert_eq!(parts(suggest_rect(size, 120.0, 600.0, 8, TopRows::NORMAL)), (120.0, 72.0, 600.0, 250.0));
        // Never narrower than the minimum, never past the right edge.
        assert_eq!(parts(suggest_rect(size, 1000.0, 100.0, 1, TopRows::NORMAL)), (840.0, 72.0, 360.0, 40.0));
        let small = LogicalSize::new(480.0, 240.0);
        assert_eq!(parts(suggest_rect(small, 300.0, 600.0, 8, TopRows::NORMAL)), (0.0, 72.0, 480.0, 168.0));
    }

    #[test]
    fn history_panel_fits_the_window() {
        assert_eq!(parts(panel_rect(LogicalSize::new(1200.0, 800.0), TopRows::NORMAL)), (672.0, 80.0, 520.0, 560.0));
        assert_eq!(parts(panel_rect(LogicalSize::new(480.0, 240.0), TopRows::NORMAL)), (8.0, 80.0, 464.0, 152.0));
    }

    #[test]
    fn launch_question_moves_but_stays_in_the_window() {
        let size = LogicalSize::new(1200.0, 800.0);
        assert_eq!(
            parts(launch_rect(size, (0.5, 0.0), TopRows::NORMAL)),
            (380.0, 80.0, 440.0, 230.0),
            "the middle, under the strip"
        );
        assert_eq!(parts(launch_rect(size, (0.0, 0.0), TopRows::NORMAL)), (260.0, 80.0, 440.0, 230.0));
        assert_eq!(parts(launch_rect(size, (1.0, 1.0), TopRows::NORMAL)), (500.0, 140.0, 440.0, 230.0));
        assert_eq!(
            parts(launch_rect(size, (7.0, -3.0), TopRows::NORMAL)),
            (500.0, 80.0, 440.0, 230.0),
            "out of range is clamped"
        );
        // A small window leaves less room, never a place outside it.
        let small = LogicalSize::new(480.0, 240.0);
        assert_eq!(parts(launch_rect(small, (0.0, 1.0), TopRows::NORMAL)), (0.0, 80.0, 440.0, 152.0));
        assert_eq!(parts(launch_rect(small, (1.0, 1.0), TopRows::NORMAL)), (40.0, 80.0, 440.0, 152.0));
        // A new place from one question to the next.
        let spots: Vec<_> = (0..8).map(|_| launch_spot()).collect();
        assert!(spots.iter().all(|&(x, y)| (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)));
        assert!(spots.windows(2).any(|w| w[0] != w[1]));
    }

    #[test]
    fn a_question_covers_the_bookmarks_bar_only_for_want_of_room() {
        let y_and_height = |width, height, density| {
            let size = LogicalSize::new(width, height);
            let (_, y, _, h) = parts(launch_rect(size, (0.5, 0.0), TopRows::of(density, true)));
            (y, h)
        };
        // The lowest window there can be (main.rs): from the toolbar down.
        assert_eq!(y_and_height(570.0, 240.0, Density::Normal), (80.0, 152.0));
        assert_eq!(y_and_height(570.0, 240.0, Density::Compact), (68.0, 164.0));
        // All of it fits under the bar, to the pixel: it starts there.
        assert_eq!(y_and_height(1200.0, 350.0, Density::Normal), (112.0, 230.0));
        assert_eq!(y_and_height(1200.0, 349.0, Density::Normal), (80.0, 230.0));
    }

    /// A page says it is ready only once all its deferred scripts have run:
    /// what was waiting for it (a page opened on a new overlay, as
    /// after a failed load) is drawn with functions the later scripts
    /// define, and a call before they exist draws nothing (issue #106).
    #[test]
    fn the_pages_say_ready_after_all_their_scripts() {
        for (page, script, ready) in [
            ("overlay.html", include_str!("../ui/js/overlay.js"), r#"send("ov-ready")"#),
            ("index.html", include_str!("../ui/js/core.js"), r#"send("ready")"#),
        ] {
            let sends: Vec<&str> = script.lines().filter(|l| l.contains(ready)).collect();
            assert_eq!(sends.len(), 1, "{page}: one {ready}");
            assert!(
                sends[0].contains(r#"addEventListener("DOMContentLoaded""#),
                "{page}: {ready} waits for DOMContentLoaded: {}",
                sends[0].trim()
            );
        }
    }
}
