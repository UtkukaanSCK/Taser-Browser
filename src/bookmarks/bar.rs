//! The bookmarks bar: the row under the toolbar with the bookmarks and the
//! folders of the top level, in the list's order (`folders::lines`). Rust
//! decides what is on it and `ui/js/bar.js` draws it. A folder and the
//! overflow button open the bookmarks list on a part of the tree (`Scope`), a
//! right click the item's menu (`View::BarMenu`). Dragging on it, dropping a
//! page or a link on it and the menu's "Move left" and "Move right" change
//! what is on it (`arrange`).

use super::arrange::{Dest, DropError, Dropped};
use super::folders::{self, Focus, FolderError, Form, Line, Pick};
use super::{
    Bookmarks, CLICK_WINDOW, Folder, MAX_TITLE_ARG, PRESS_WINDOW, Row, View, finish, open_link, page_key, page_title,
    show_list, showing,
};
use crate::app::App;
use crate::overlay::{self, Mode, Opener, win_size};
use crate::settings::BookmarksBar;
use crate::top_rows::TopRows;
use crate::url::MAX_URL_LEN;
use crate::{i18n, page_tools};
use serde::Serialize;
use std::collections::HashSet;
use std::time::Instant;
use tao::dpi::LogicalSize;
use wry::Rect;

/// Most items the bar gets; the rest are in the overflow list.
const MAX_BAR: usize = 100;
/// A list from the bar (logical px); its height follows its rows, up to
/// `LIST_MAX_H`. The rows must fit what `ui/js/bookmarks.js` draws.
const LIST_W: f64 = 360.0;
const LIST_MAX_H: f64 = 480.0;
const HEAD_H: f64 = 49.0;
const FOLDER_ROW_H: f64 = 32.0;
const LINK_ROW_H: f64 = 46.0;
/// A bookmark without a title has one line.
const BARE_ROW_H: f64 = 31.0;
const ROWS_PAD: f64 = 8.0;
const EMPTY_H: f64 = 72.0;
const ASK_H: f64 = 110.0;
/// The item menu; must fit overlay.html's `#bm-menu`.
const MENU_W: f64 = 220.0;
const MENU_ROW_H: f64 = 32.0;
const MENU_PAD: f64 = 10.0;

/// The bar of one window, as it was last sent to its strip.
#[derive(Default)]
pub struct BarState {
    /// Bumped with every new set of items; commands name the set they saw.
    serial: u32,
    /// The items sent as `serial`.
    shown: Vec<Pick>,
    /// The bookmark and icon revisions last looked at.
    seen: Option<(u64, u64)>,
    /// The items last sent, without their icons: new buttons are drawn only
    /// when these differ.
    sent: String,
    /// Their icons as last sent.
    icons: Vec<Option<String>>,
    /// The button the strip was last told has its list open.
    expanded: Option<Target>,
}

impl BarState {
    /// The page knows no items (it was just loaded): they are sent again.
    pub fn redraw(&mut self) {
        self.seen = None;
        self.sent.clear();
        self.expanded = None;
    }
}

/// A button of the bar that opens a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The folder at this place.
    Item(usize),
    /// The overflow button.
    More,
}

/// The part of the tree the list shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum Scope {
    /// All of it (Ctrl+Shift+O; the menu).
    #[default]
    All,
    /// A folder of the bar, under its button at `x`.
    Folder { from: Target, path: Folder, x: u16 },
    /// What did not fit on the bar (`on_bar`: what did), under the overflow
    /// button at `x`.
    Rest { on_bar: Vec<Pick>, x: u16 },
}

/// A scope as the page gets it.
#[derive(Serialize)]
pub(super) struct ScopeView {
    /// The folder's name; none: the overflow list.
    #[serde(skip_serializing_if = "Option::is_none")]
    f: Option<String>,
    /// The folders above the list: the rows' indent starts after them.
    base: usize,
}

impl Scope {
    /// The folder the list starts in; empty: the top level.
    pub(super) fn root(&self) -> &[String] {
        match self {
            Self::Folder { path, .. } => path,
            Self::All | Self::Rest { .. } => &[],
        }
    }

    /// The bar's button the list is open from.
    fn target(&self) -> Option<Target> {
        match self {
            Self::All => None,
            Self::Folder { from, .. } => Some(*from),
            Self::Rest { .. } => Some(Target::More),
        }
    }

    pub(super) fn view(&self) -> Option<ScopeView> {
        match self {
            Self::All => None,
            Self::Folder { path, .. } => {
                Some(ScopeView { f: Some(path.last().cloned().unwrap_or_default()), base: path.len() })
            }
            Self::Rest { .. } => Some(ScopeView { f: None, base: 0 }),
        }
    }

    /// Takes out of the tree's `lines` what the bar shows itself: its items
    /// and what is in them.
    pub(super) fn drop_on_bar(&self, lines: &mut Vec<Line>, total: &mut usize) {
        let Self::Rest { on_bar, .. } = self else { return };
        let before = lines.len();
        let mut out = false;
        lines.retain(|line| {
            let top = match *line {
                Line::Folder { path, .. } => path.len() == 1,
                Line::Link(b) => b.folder.is_empty(),
            };
            // What is under a top-level folder goes as the folder does.
            if top {
                out = on_bar.contains(&Pick::of(line));
            }
            !out
        });
        *total = total.saturating_sub(before - lines.len());
    }
}

/// What the bar's popups show and remember (one set: a popup is open in one
/// window at a time).
#[derive(Default)]
pub(super) struct Popups {
    pub(super) scope: Scope,
    menu: Option<Menu>,
    /// When a list from the bar was last closed by losing the focus, and
    /// which button's it was.
    blurred: Option<(Target, Instant)>,
    /// A button was pressed while its list was open (or just closed by that
    /// press): its click closes the list instead of opening it.
    press_closes: Option<(Target, Instant)>,
}

impl Popups {
    /// The list is closing because it lost the focus.
    pub(super) fn blurred(&mut self) {
        if let Some(target) = self.scope.target() {
            self.blurred = Some((target, Instant::now()));
        }
    }
}

/// The item the open menu is of: its place on the bar and its button's `x`.
struct Menu {
    pick: Pick,
    i: usize,
    x: u16,
}

// -------------------------------------------------------------- commands

/// What the menu of an item does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    NewTab,
    Delete,
    /// A new folder in this one.
    NewIn,
    Rename,
    MoveLeft,
    MoveRight,
}

impl Action {
    fn parse(code: &str) -> Option<Self> {
        match code {
            "o" => Some(Self::Open),
            "t" => Some(Self::NewTab),
            "d" => Some(Self::Delete),
            "n" => Some(Self::NewIn),
            "r" => Some(Self::Rename),
            "l" => Some(Self::MoveLeft),
            "g" => Some(Self::MoveRight),
            _ => None,
        }
    }
}

/// Where on the bar something is dropped, by the places of the items the strip
/// was drawn with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    /// `b<n>`: in front of the item at `n`; the place past the last one is
    /// after it.
    Before(usize),
    /// `i<n>`: into the folder at `n`.
    Into(usize),
}

impl Spot {
    fn parse(code: &str) -> Option<Self> {
        let at = |n: &str| n.parse::<usize>().ok();
        match code.strip_prefix('b') {
            Some(n) => at(n).filter(|&n| n <= MAX_BAR).map(Self::Before),
            None => at(code.strip_prefix('i')?).filter(|&n| n < MAX_BAR).map(Self::Into),
        }
    }
}

/// What the pages may ask about the bar (`bm-bar-…`). `serial` names the
/// items the strip was drawn with (`Do`: the menu); `x`: the left edge of the
/// button, in the strip's CSS px.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BarCmd {
    /// A bookmark; `tab`: in a new tab.
    Open { serial: u32, i: usize, tab: bool },
    /// A folder.
    Folder { serial: u32, i: usize, x: u16 },
    /// The overflow button; `first`: the items before it on the bar.
    More { serial: u32, first: usize, x: u16 },
    /// A right click (or the Menu key) on an item.
    Menu { serial: u32, i: usize, x: u16 },
    /// A folder or the overflow button was pressed (before its click).
    Press(Target),
    /// A choice of the menu.
    Do { serial: u32, action: Action },
    /// The item at `from` dragged elsewhere on the bar.
    Move { serial: u32, from: usize, to: Spot },
    /// The address bar's page icon dropped on the bar.
    Page { serial: u32, to: Spot },
    /// A link dropped on the bar. Its address and title are whatever a page
    /// put in the drag: untrusted.
    Link { serial: u32, to: Spot, url: String, title: String },
    /// A link with an address over `MAX_URL_LEN`: only said to be refused.
    LongLink,
}

impl BarCmd {
    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        let index = |a: &str| a.parse::<usize>().ok().filter(|&i| i <= MAX_BAR);
        if name == "bm-bar-press" {
            let target = match arg {
                None => Target::More,
                Some(a) => Target::Item(index(a)?),
            };
            return Some(Self::Press(target));
        }
        let (serial, rest) = arg?.split_once(':')?;
        let serial = serial.parse::<u32>().ok()?;
        match name {
            "bm-bar-do" => return Some(Self::Do { serial, action: Action::parse(rest)? }),
            "bm-bar-page" => return Some(Self::Page { serial, to: Spot::parse(rest)? }),
            "bm-bar-link" => {
                let (to, dropped) = rest.split_once(':')?;
                let (url, title) = dropped.split_once('\n')?;
                let to = Spot::parse(to)?;
                if url.len() > MAX_URL_LEN {
                    return Some(Self::LongLink);
                }
                if title.len() > MAX_TITLE_ARG {
                    return None;
                }
                return Some(Self::Link { serial, to, url: url.into(), title: title.into() });
            }
            _ => {}
        }
        let (i, last) = rest.split_once(':')?;
        let i = index(i)?;
        let x = || last.parse::<u16>().ok();
        Some(match name {
            "bm-bar-open" => {
                let tab = match last {
                    "t" => true,
                    "s" => false,
                    _ => return None,
                };
                Self::Open { serial, i, tab }
            }
            "bm-bar-folder" => Self::Folder { serial, i, x: x()? },
            "bm-bar-more" => Self::More { serial, first: i, x: x()? },
            "bm-bar-menu" => Self::Menu { serial, i, x: x()? },
            "bm-bar-move" => Self::Move { serial, from: i, to: Spot::parse(last)? },
            _ => return None,
        })
    }
}

pub(super) fn on_command(app: &mut App, cmd: BarCmd) {
    match cmd {
        BarCmd::Open { serial, i, tab } => {
            if let Some(Pick::Link(url)) = item(app, serial, i) {
                open_link(app, &url, tab);
            }
        }
        BarCmd::Folder { serial, i, x } => {
            if let Some(Pick::Folder(path)) = item(app, serial, i) {
                list_button(app, Scope::Folder { from: Target::Item(i), path, x });
            }
        }
        BarCmd::More { serial, first, x } => {
            if let Some(on_bar) = drawn(app, serial).and_then(|shown| shown.get(..first)) {
                let on_bar = on_bar.to_vec();
                list_button(app, Scope::Rest { on_bar, x });
            }
        }
        BarCmd::Menu { serial, i, x } => open_menu(app, serial, i, x),
        BarCmd::Press(target) => press(app, target),
        BarCmd::Do { serial, action } => act(app, serial, action),
        BarCmd::Move { serial, from, to } => drag(app, serial, from, to),
        BarCmd::Page { serial, to } => match page_key(app) {
            Some(url) => {
                let title = page_title(app);
                drop_on(app, serial, to, &url, &title);
            }
            None => refuse(app, Refused::NotAdded),
        },
        BarCmd::Link { serial, to, url, title } => drop_on(app, serial, to, &url, &title),
        BarCmd::LongLink => refuse(app, Refused::NotAdded),
    }
}

/// The items the strip was drawn with, if `serial` still names them and the
/// bar is up.
fn drawn(app: &App, serial: u32) -> Option<&[Pick]> {
    let bar = &app.win().bar;
    (bar.serial == serial && app.bar_shown()).then_some(&bar.shown[..])
}

fn item(app: &App, serial: u32, i: usize) -> Option<Pick> {
    drawn(app, serial)?.get(i).cloned()
}

// ----------------------------------------------------------------- moves

/// What `spot` names among the items the strip was drawn with.
fn dest(shown: &[Pick], spot: Spot) -> Option<Dest> {
    match spot {
        Spot::Into(i) => match shown.get(i)? {
            Pick::Folder(path) => Some(Dest::Into(path.clone())),
            Pick::Link(_) => None,
        },
        Spot::Before(i) => match shown.get(i) {
            Some(pick) => Some(Dest::Before(pick.clone())),
            None => (i == shown.len()).then(|| shown.last().map_or(Dest::End, |p| Dest::After(p.clone()))),
        },
    }
}

/// What became of a move or a drop, for the strip to read out.
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(tag = "k", rename_all = "kebab-case")]
enum Said {
    Moved { name: String, n: usize, total: usize },
    MovedInto { name: String, folder: String },
    Added { name: String },
    AddedInto { name: String, folder: String },
}

/// Why a move or a drop did nothing. It is shown in the strip's message line,
/// so it has no name in it that a page or an imported file chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    /// The folder has a folder of that name already.
    Taken,
    /// The folder is too deep.
    NotMoved,
    /// Not a web address that can be kept.
    NotAdded,
    Full,
}

impl Refused {
    fn text(self) -> &'static str {
        match self {
            Self::Taken => i18n::t("bookmarks.bar.taken"),
            Self::NotMoved => i18n::t("bookmarks.bar.not-moved"),
            Self::NotAdded => i18n::t("bookmarks.bar.not-added"),
            Self::Full => i18n::t("bookmarks.bar.full"),
        }
    }
}

fn refuse(app: &mut App, why: Refused) {
    page_tools::say(app, why.text());
}

/// Draws the change, then has the strip read out what happened; `at`: the item
/// the keyboard goes to.
fn say(app: &mut App, said: &Said, at: Option<usize>) {
    sync(app);
    let Ok(json) = serde_json::to_string(said) else { return };
    let at = at.map_or_else(|| "null".to_owned(), |i| i.to_string());
    let _ = app.win().ui.evaluate_script(&format!("xbBar.said({json},{at})"));
}

/// An item dragged along the bar, or into one of its folders.
fn drag(app: &mut App, serial: u32, from: usize, to: Spot) {
    let named = drawn(app, serial).and_then(|shown| Some((shown.get(from)?.clone(), dest(shown, to)?)));
    let Some((what, to)) = named else { return };
    let name = app.bookmarks.entry_name(&what);
    let said = match (app.bookmarks.move_entry(&what, &to), to) {
        (Ok(false), _) => return,
        (Ok(true), Dest::Into(folder)) => {
            Said::MovedInto { name, folder: app.bookmarks.entry_name(&Pick::Folder(folder)) }
        }
        (Ok(true), Dest::Before(_) | Dest::After(_) | Dest::End) => {
            let Some((at, total)) = app.bookmarks.place_of(&what) else { return };
            Said::Moved { name, n: at + 1, total }
        }
        (Err(FolderError::Taken), _) => return refuse(app, Refused::Taken),
        (Err(FolderError::Full), _) => return refuse(app, Refused::Full),
        (Err(FolderError::Empty | FolderError::Deep), _) => return refuse(app, Refused::NotMoved),
    };
    say(app, &said, None);
}

/// A page or a link dropped on the bar.
fn drop_on(app: &mut App, serial: u32, to: Spot, url: &str, title: &str) {
    let Some(to) = drawn(app, serial).and_then(|shown| dest(shown, to)) else { return };
    let said = match app.bookmarks.drop_link(url, title, &to) {
        Err(DropError::NotKept) => return refuse(app, Refused::NotAdded),
        Err(DropError::Full) => return refuse(app, Refused::Full),
        Ok(Dropped { url, new }) => {
            let what = Pick::Link(url);
            let name = app.bookmarks.entry_name(&what);
            match to {
                Dest::Into(folder) => {
                    let folder = app.bookmarks.entry_name(&Pick::Folder(folder));
                    if new { Said::AddedInto { name, folder } } else { Said::MovedInto { name, folder } }
                }
                Dest::Before(_) | Dest::After(_) | Dest::End => match app.bookmarks.place_of(&what) {
                    Some((at, total)) if !new => Said::Moved { name, n: at + 1, total },
                    Some(_) | None => Said::Added { name },
                },
            }
        }
    };
    say(app, &said, None);
}

/// The menu's "Move left" and "Move right": the keyboard goes with the item.
fn step(app: &mut App, what: &Pick, right: bool) {
    let name = app.bookmarks.entry_name(what);
    let moved = app.bookmarks.step(what, right);
    overlay::close(app);
    let _ = app.win().ui.focus();
    if let Some((at, total)) = moved {
        say(app, &Said::Moved { name, n: at + 1, total }, Some(at));
    }
}

/// Ctrl+Shift+B: hides the bar where it shows, else shows it everywhere.
pub(super) fn toggle(app: &mut App) {
    let bar = if app.bar_shown() { BookmarksBar::Never } else { BookmarksBar::Always };
    crate::settings::set_bookmarks_bar(app, bar);
}

// ------------------------------------------------------------------- bar

/// One item as the page gets it: its row, and a bookmark's site icon.
#[derive(Serialize)]
struct BarItem<'a> {
    #[serde(flatten)]
    row: Row<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    i: Option<&'a str>,
}

#[derive(Serialize)]
struct BarView<'a> {
    items: &'a [BarItem<'a>],
    /// There are more than these.
    more: bool,
}

/// Brings the window's bar up to date. Called at the end of every event-loop
/// pass, after `sync_star`, which takes the loaded file.
pub fn sync(app: &mut App) {
    if !app.win().ui_ready || app.bookmarks.loading.is_some() || !app.bar_shown() {
        return;
    }
    sync_items(app);
    // After the items: new buttons do not know which list is open.
    sync_expanded(app);
}

/// Sends the items when they changed: all of them for new buttons, else only
/// the icons that differ, so that a site which keeps changing its icon does
/// not replace a button between a press and its release.
fn sync_items(app: &mut App) {
    let seen = (app.bookmarks.revision(), app.icons.revision());
    if app.win().bar.seen == Some(seen) {
        return;
    }
    let b = &app.bookmarks;
    let (mut lines, total) =
        folders::lines(b.folders.paths(), &b.file.items, b.folders.order(), &HashSet::new(), None, &[]);
    lines.truncate(MAX_BAR);
    let icons: Vec<Option<String>> = lines
        .iter()
        .map(|line| match *line {
            Line::Link(x) => overlay::site_icon(app, &x.url),
            Line::Folder { .. } => None,
        })
        .collect();
    let mut items: Vec<BarItem> = lines.iter().map(|line| BarItem { row: Row::new(line), i: None }).collect();
    let more = total > items.len();
    let Ok(bare) = serde_json::to_string(&BarView { items: &items, more }) else { return };
    if bare == app.win().bar.sent {
        if !send_icons(app, icons) {
            return;
        }
    } else {
        for (item, icon) in items.iter_mut().zip(&icons) {
            item.i = icon.as_deref();
        }
        let Ok(json) = serde_json::to_string(&BarView { items: &items, more }) else { return };
        let shown = lines.iter().map(Pick::of).collect();
        let serial = app.win().bar.serial.wrapping_add(1);
        if app.win().ui.evaluate_script(&format!("xbBar.show({serial},{json})")).is_err() {
            return;
        }
        let bar = &mut app.win_mut().bar;
        bar.serial = serial;
        bar.shown = shown;
        bar.sent = bare;
        bar.icons = icons;
        bar.expanded = None;
    }
    app.win_mut().bar.seen = Some(seen);
}

/// Changes the icons on the buttons that stay, if any differ. False when the
/// strip did not take them.
fn send_icons(app: &mut App, icons: Vec<Option<String>>) -> bool {
    let bar = &app.win().bar;
    let changes = changed(&bar.icons, &icons);
    if changes.is_empty() {
        return true;
    }
    let Ok(json) = serde_json::to_string(&changes) else { return false };
    if app.win().ui.evaluate_script(&format!("xbBar.icons({},{json})", bar.serial)).is_err() {
        return false;
    }
    app.win_mut().bar.icons = icons;
    true
}

/// The places whose icon is not the one last sent, each with its icon now.
fn changed<'a>(sent: &[Option<String>], now: &'a [Option<String>]) -> Vec<(usize, Option<&'a str>)> {
    let pairs = sent.iter().zip(now).enumerate();
    pairs.filter(|(_, (was, is))| was != is).map(|(i, (_, is))| (i, is.as_deref())).collect()
}

/// Tells the strip which button's list is open (`aria-expanded`), when that
/// changed or the buttons are new.
fn sync_expanded(app: &mut App) {
    let open = if showing(app, View::List) { app.bookmarks.popups.scope.target() } else { None };
    if open == app.win().bar.expanded {
        return;
    }
    let at = match open {
        None => "null".to_owned(),
        Some(Target::More) => "\"more\"".to_owned(),
        Some(Target::Item(i)) => i.to_string(),
    };
    if app.win().ui.evaluate_script(&format!("xbBar.expanded({at})")).is_ok() {
        app.win_mut().bar.expanded = open;
    }
}

// ---------------------------------------------------------------- popups

fn showing_from(app: &App, target: Target) -> bool {
    showing(app, View::List) && app.bookmarks.popups.scope.target() == Some(target)
}

fn press(app: &mut App, target: Target) {
    let open = showing_from(app, target);
    let popups = &mut app.bookmarks.popups;
    let blurred = popups.blurred.take().is_some_and(|(t, at)| t == target && at.elapsed() < PRESS_WINDOW);
    popups.press_closes = (blurred || open).then(|| (target, Instant::now()));
}

/// A folder's or the overflow button: opens its list; a press on the button
/// of the open list closes it.
fn list_button(app: &mut App, scope: Scope) {
    let Some(target) = scope.target() else { return };
    let closes = app.bookmarks.popups.press_closes.take();
    if closes.is_some_and(|(t, at)| t == target && at.elapsed() < CLICK_WINDOW) {
        if showing_from(app, target) {
            finish(app);
        }
        return;
    }
    show_list(app, |b| b.popups.scope = scope);
    from_bar(app);
}

/// Esc in the popup just shown puts the keyboard back on the bar.
fn from_bar(app: &mut App) {
    app.win_mut().overlay.opener = Some(Opener::Bar);
}

#[derive(Serialize)]
struct MenuView<'a> {
    serial: u32,
    name: &'a str,
    folder: bool,
    /// A folder with nothing in it: it is deleted without the list's question.
    empty: bool,
    /// There is a neighbour to move past on that side.
    left: bool,
    right: bool,
}

fn open_menu(app: &mut App, serial: u32, i: usize, x: u16) {
    let Some(pick) = item(app, serial, i) else { return };
    let b = &mut app.bookmarks;
    b.ensure_loaded();
    let serial = b.serial.wrapping_add(1);
    let (folder, empty) = match &pick {
        Pick::Link(_) => (false, false),
        Pick::Folder(path) => (true, b.is_empty_folder(path)),
    };
    let (left, right) = b.neighbours(&pick);
    let name = &b.entry_name(&pick);
    let Ok(json) = serde_json::to_string(&MenuView { serial, name, folder, empty, left, right }) else { return };
    b.serial = serial;
    b.view = View::BarMenu;
    b.editing = None;
    b.popups.menu = Some(Menu { pick, i, x });
    // A bookmark: Open, in a new tab, Delete; a folder: Open, New folder,
    // Rename, Delete; and the moves it has.
    let rows: u8 = if folder { 4 } else { 3 } + u8::from(left) + u8::from(right);
    let bounds = hang(win_size(app), x, MENU_W, f64::from(rows) * MENU_ROW_H + MENU_PAD, app.top_rows());
    if app.win().overlay.mode != Mode::Bookmarks {
        overlay::close(app);
    }
    overlay::show(app, Mode::Bookmarks, format!("xbBm.menu({json})"), bounds);
    from_bar(app);
}

fn act(app: &mut App, serial: u32, action: Action) {
    if !showing(app, View::BarMenu) || serial != app.bookmarks.serial {
        return;
    }
    let Some(Menu { pick, i, x }) = app.bookmarks.popups.menu.take() else { return };
    match (pick, action) {
        (Pick::Link(url), Action::Open) => open_link(app, &url, false),
        (Pick::Link(url), Action::NewTab) => open_link(app, &url, true),
        (Pick::Link(url), Action::Delete) => {
            app.bookmarks.remove(&url);
            finish(app);
        }
        (Pick::Folder(path), Action::Open) => {
            // The list takes the menu's place: hiding between them would
            // blur the page and close it again.
            overlay::hand_over(app);
            show_list(app, |b| b.popups.scope = Scope::Folder { from: Target::Item(i), path, x });
            from_bar(app);
        }
        (Pick::Folder(path), Action::Delete) => {
            if app.bookmarks.is_empty_folder(&path) {
                app.bookmarks.delete_folder(&path);
                finish(app);
            } else {
                let held = app.bookmarks.held_in(&path);
                ask_in_list(app, Form::Delete(path, held));
            }
        }
        (Pick::Folder(path), Action::NewIn) => ask_in_list(app, Form::New(path)),
        (Pick::Folder(path), Action::Rename) => ask_in_list(app, Form::Rename(path)),
        (pick, Action::MoveLeft) => step(app, &pick, false),
        (pick, Action::MoveRight) => step(app, &pick, true),
        // The page offers none of these.
        (Pick::Link(_), Action::NewIn | Action::Rename) | (Pick::Folder(_), Action::NewTab) => {}
    }
}

/// The menu gives way to the whole list with `form` above it.
fn ask_in_list(app: &mut App, form: Form) {
    overlay::hand_over(app);
    show_list(app, |b| b.ask_in_tree(form));
    from_bar(app);
}

impl Bookmarks {
    /// What the bar's menu and its announcements call an entry.
    fn entry_name(&self, what: &Pick) -> String {
        match what {
            Pick::Link(url) => {
                let title = self.title_of(url);
                if title.is_empty() { url.clone() } else { title.to_owned() }
            }
            Pick::Folder(path) => path.last().cloned().unwrap_or_default(),
        }
    }

    /// Asks `form` over the tree, with its folder's row in view (a new
    /// folder's parent open).
    fn ask_in_tree(&mut self, form: Form) {
        let path = form.folder().clone();
        let opened = if matches!(form, Form::New(_)) { path.len() } else { path.len().saturating_sub(1) };
        for len in 1..=opened {
            self.open.insert(path[..len].into());
        }
        self.focus = Some(Focus::Folder(path));
        self.ask(form);
    }
}

/// A popup under the bar at `x`, kept inside the window.
fn hang(size: LogicalSize<f64>, x: u16, width: f64, height: f64, top: TopRows) -> Rect {
    let width = width.min(size.width - 16.0).max(1.0);
    let left = f64::from(x).min(size.width - width - 8.0).max(0.0);
    let y = top.height() - 2.0;
    overlay::rect(left, y, width, height.min((size.height - y - 8.0).max(1.0)))
}

/// How high a list from the bar wants to be.
pub(super) fn list_height(rows: &[Row], asking: bool) -> f64 {
    let body = if rows.is_empty() {
        EMPTY_H
    } else {
        let rows: f64 = rows
            .iter()
            .map(|row| match row {
                Row::Link { t: "", .. } => BARE_ROW_H,
                Row::Link { .. } => LINK_ROW_H,
                Row::Folder { .. } => FOLDER_ROW_H,
            })
            .sum();
        rows + ROWS_PAD
    };
    let ask = if asking { ASK_H } else { 0.0 };
    (HEAD_H + body + ask).min(LIST_MAX_H)
}

/// Where the list goes: the whole tree in the panel's place, a part of it
/// under the bar's button.
pub(super) fn list_rect(scope: &Scope, size: LogicalSize<f64>, height: f64, top: TopRows) -> Rect {
    match scope {
        Scope::All => overlay::panel_rect(size, top),
        Scope::Folder { x, .. } | Scope::Rest { x, .. } => hang(size, *x, LIST_W, height, top),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookmarks::{Bookmark, BookmarkCmd, BookmarkKey};
    use crate::commands::Mods;
    use crate::store::tests::temp_dir;

    fn parse(name: &str, arg: Option<&str>) -> Option<BarCmd> {
        match BookmarkCmd::parse(name, arg)? {
            BookmarkCmd::Bar(cmd) => Some(cmd),
            other => panic!("{name}: {other:?}"),
        }
    }

    #[test]
    fn the_bar_commands_are_closed_and_bounded() {
        use BarCmd::{Do, Folder, Link, Menu, More, Move, Open, Page, Press};
        for (name, arg, cmd) in [
            ("bm-bar-open", Some("7:0:s"), Open { serial: 7, i: 0, tab: false }),
            ("bm-bar-open", Some("7:99:t"), Open { serial: 7, i: 99, tab: true }),
            ("bm-bar-folder", Some("1:2:300"), Folder { serial: 1, i: 2, x: 300 }),
            ("bm-bar-more", Some("1:100:65535"), More { serial: 1, first: 100, x: 65535 }),
            ("bm-bar-menu", Some("1:0:0"), Menu { serial: 1, i: 0, x: 0 }),
            ("bm-bar-press", None, Press(Target::More)),
            ("bm-bar-press", Some("4"), Press(Target::Item(4))),
            ("bm-bar-do", Some("9:o"), Do { serial: 9, action: Action::Open }),
            ("bm-bar-do", Some("9:t"), Do { serial: 9, action: Action::NewTab }),
            ("bm-bar-do", Some("9:d"), Do { serial: 9, action: Action::Delete }),
            ("bm-bar-do", Some("9:n"), Do { serial: 9, action: Action::NewIn }),
            ("bm-bar-do", Some("9:r"), Do { serial: 9, action: Action::Rename }),
            ("bm-bar-do", Some("9:l"), Do { serial: 9, action: Action::MoveLeft }),
            ("bm-bar-do", Some("9:g"), Do { serial: 9, action: Action::MoveRight }),
            ("bm-bar-move", Some("2:0:b100"), Move { serial: 2, from: 0, to: Spot::Before(100) }),
            ("bm-bar-move", Some("2:5:i99"), Move { serial: 2, from: 5, to: Spot::Into(99) }),
            ("bm-bar-page", Some("2:b0"), Page { serial: 2, to: Spot::Before(0) }),
            (
                "bm-bar-link",
                Some("2:i3:https://a.example/x:y\nTitle: one\ntwo"),
                Link {
                    serial: 2,
                    to: Spot::Into(3),
                    url: "https://a.example/x:y".into(),
                    title: "Title: one\ntwo".into(),
                },
            ),
        ] {
            assert_eq!(parse(name, arg), Some(cmd), "{name} {arg:?}");
        }
        for (name, arg) in [
            ("bm-bar-open", None),
            ("bm-bar-open", Some("")),
            ("bm-bar-open", Some("1:0")),
            ("bm-bar-open", Some("1:0:x")),
            ("bm-bar-open", Some("1:101:s")),
            ("bm-bar-open", Some("-1:0:s")),
            ("bm-bar-open", Some("4294967296:0:s")),
            ("bm-bar-open", Some("1:0:s:s")),
            ("bm-bar-folder", Some("1:0:65536")),
            ("bm-bar-more", Some("1:101:0")),
            ("bm-bar-menu", Some("1:0:-1")),
            ("bm-bar-press", Some("")),
            ("bm-bar-press", Some("101")),
            ("bm-bar-do", Some("1")),
            ("bm-bar-do", Some("1:x")),
            ("bm-bar-do", Some("1:o:1")),
            ("bm-bar-show", Some("1:0:0")),
            ("bm-bar-move", Some("1:0")),
            ("bm-bar-move", Some("1:101:b0")),
            ("bm-bar-move", Some("1:0:b101")),
            ("bm-bar-move", Some("1:0:i100")),
            ("bm-bar-move", Some("1:0:b-1")),
            ("bm-bar-move", Some("1:0:x0")),
            ("bm-bar-move", Some("1:0:")),
            ("bm-bar-move", Some("1:0:b0:b1")),
            ("bm-bar-page", Some("1")),
            ("bm-bar-page", Some("1:0")),
            ("bm-bar-page", Some("1:b0:https://a.example/")),
            ("bm-bar-link", Some("1:b0")),
            ("bm-bar-link", Some("1:b0:https://a.example/")),
            ("bm-bar-link", Some("1:z:https://a.example/\n")),
        ] {
            assert_eq!(BookmarkCmd::parse(name, arg), None, "{name} {arg:?}");
        }
        let long = |url: usize, title: usize| format!("1:b0:{}\n{}", "u".repeat(url), "t".repeat(title));
        assert!(BookmarkCmd::parse("bm-bar-link", Some(&long(MAX_URL_LEN, MAX_TITLE_ARG))).is_some());
        // An address too long is not passed on, only said to be refused.
        let over = BookmarkCmd::parse("bm-bar-link", Some(&long(MAX_URL_LEN + 1, 0)));
        assert_eq!(over, Some(BookmarkCmd::Bar(BarCmd::LongLink)));
        assert_eq!(BookmarkCmd::parse("bm-bar-link", Some(&long(1, MAX_TITLE_ARG + 1))), None);
        let names = ["open", "folder", "more", "menu", "press", "do", "move", "page", "link"];
        for name in names.map(|n| format!("bm-bar-{n}")) {
            assert!(BookmarkCmd::NAMES.contains(&name.as_str()), "{name}");
        }
    }

    #[test]
    fn a_spot_names_what_the_strip_was_drawn_with() {
        let folder: Folder = vec!["A".to_string()].into();
        let link = Pick::Link("https://a.example/".into());
        let shown = [Pick::Folder(folder.clone()), link.clone()];
        assert_eq!(dest(&shown, Spot::Before(0)), Some(Dest::Before(shown[0].clone())));
        assert_eq!(dest(&shown, Spot::Before(2)), Some(Dest::After(link)));
        assert_eq!(dest(&shown, Spot::Before(3)), None);
        assert_eq!(dest(&shown, Spot::Into(0)), Some(Dest::Into(folder)));
        assert_eq!(dest(&shown, Spot::Into(1)), None, "a bookmark holds nothing");
        assert_eq!(dest(&shown, Spot::Into(2)), None);
        assert_eq!(dest(&[], Spot::Before(0)), Some(Dest::End));
    }

    #[test]
    fn only_the_icons_that_differ_are_sent_again() {
        let icons = |list: &[&str]| list.iter().map(|i| (!i.is_empty()).then(|| (*i).to_owned())).collect::<Vec<_>>();
        let sent = icons(&["a", "", "c", "d"]);
        assert_eq!(changed(&sent, &sent), []);
        assert_eq!(changed(&sent, &icons(&["a", "b", "c", ""])), [(1, Some("b")), (3, None)]);
    }

    #[test]
    fn ctrl_shift_b_is_the_bar_and_altgr_is_not() {
        let m = Mods { ctrl: true, shift: true, alt: false };
        assert_eq!(BookmarkKey::from_key(0x42, m), Some(BookmarkKey::Bar));
        assert_eq!(BookmarkKey::from_key(0x42, Mods { alt: true, ..m }), None);
        assert_eq!(BookmarkKey::from_key(0x42, Mods { shift: false, ..m }), None);
    }

    /// Folders "A" (with a bookmark and a folder "B") and "C", two bookmarks
    /// at the top.
    /// `dir` is the test's own folder: tests run side by side.
    fn tree(dir: &str) -> Bookmarks {
        let mut b = Bookmarks::new(Some(&temp_dir(dir)));
        let a = b.create_folder(&Folder::default(), "A").expect("a new name");
        b.create_folder(&a, "B").expect("a new name");
        b.create_folder(&Folder::default(), "C").expect("a new name");
        for (url, added) in [("https://old.example/", 1), ("https://new.example/", 2), ("https://in.example/", 3)] {
            let (kept, _) =
                b.import(vec![Bookmark { url: url.into(), title: String::new(), added, folder: Folder::default() }]);
            assert_eq!(kept, 1);
        }
        b.move_to("https://in.example/", &a).expect("room in A");
        b
    }

    fn names(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| match *l {
                Line::Folder { path, .. } => path.join("/"),
                Line::Link(x) => x.url.clone(),
            })
            .collect()
    }

    #[test]
    fn a_folder_of_the_bar_lists_what_is_in_it() {
        let b = tree("bm-bar-entries");
        let a: Folder = vec!["A".to_string()].into();
        let (lines, total) = folders::lines(b.folders.paths(), b.items(), &[], &HashSet::new(), None, &a);
        assert_eq!(names(&lines), ["A/B", "https://in.example/"]);
        assert_eq!(total, 2);
    }

    #[test]
    fn the_overflow_list_leaves_out_what_the_bar_shows() {
        let b = tree("bm-bar-overflow");
        let open = HashSet::from([Folder::from(vec!["A".to_string()])]);
        let (mut lines, mut total) = folders::lines(b.folders.paths(), b.items(), &[], &open, None, &[]);
        assert_eq!(
            names(&lines),
            ["A", "A/B", "https://in.example/", "C", "https://new.example/", "https://old.example/"]
        );
        // The bar shows the folder A and, further on, nothing but C.
        let on_bar = vec![Pick::Folder(vec!["A".to_string()].into()), Pick::Folder(vec!["C".to_string()].into())];
        Scope::Rest { on_bar, x: 0 }.drop_on_bar(&mut lines, &mut total);
        assert_eq!(names(&lines), ["https://new.example/", "https://old.example/"]);
        assert_eq!(total, 2);
    }

    #[test]
    fn a_change_moves_the_revision() {
        let mut b = tree("bm-bar-revision");
        let before = b.revision();
        assert!(b.rename("https://new.example/", "New"));
        let renamed = b.revision();
        assert_ne!(renamed, before);
        b.create_folder(&Folder::default(), "D").expect("a new name");
        assert_ne!(b.revision(), renamed);
    }

    #[test]
    fn popups_hang_under_the_bar_inside_the_window() {
        let top = TopRows::of(crate::settings::Density::Normal, true);
        let size = LogicalSize::new(800.0, 600.0);
        let at = |x| {
            let r = hang(size, x, LIST_W, 200.0, top);
            (r.position.to_logical::<f64>(1.0), r.size.to_logical::<f64>(1.0))
        };
        let (pos, sz) = at(10);
        assert_eq!((pos.x, pos.y, sz.width, sz.height), (10.0, top.height() - 2.0, LIST_W, 200.0));
        assert_eq!(at(u16::MAX).0.x, 800.0 - LIST_W - 8.0, "kept inside at the right");
        let narrow = hang(LogicalSize::new(100.0, 90.0), 50, LIST_W, 200.0, top);
        let size = narrow.size.to_logical::<f64>(1.0);
        assert!(size.width <= 100.0 && size.height >= 1.0, "{size:?}");
    }

    #[test]
    fn a_list_is_as_high_as_its_rows() {
        let none: [Row; 0] = [];
        assert_eq!(list_height(&none, false), HEAD_H + EMPTY_H);
        let rows = [Row::Link { u: "https://a.example/", t: "", p: &[] }, Row::Link { u: "u", t: "A", p: &[] }];
        assert_eq!(list_height(&rows, false), HEAD_H + BARE_ROW_H + LINK_ROW_H + ROWS_PAD);
        assert_eq!(list_height(&rows, true), HEAD_H + BARE_ROW_H + LINK_ROW_H + ROWS_PAD + ASK_H);
        let many: Vec<Row> = (0..40).map(|_| Row::Link { u: "u", t: "t", p: &[] }).collect();
        assert_eq!(list_height(&many, false), LIST_MAX_H);
    }
}
