//! Tab strip features beyond open/close/switch: reorder (drag and keys),
//! reopen closed tabs, jump to a tab by position, mute, pin, and the tab's
//! context menu.
//!
//! Both vocabularies here are closed sets nested into the ones in
//! `commands`: `StripCmd` comes from the trusted UI (bounds-checked numbers
//! only), `TabKey` from a native key event (no data at all).

use crate::app::{App, NewWindow};
use crate::close_ask::{self, Closing};
use crate::commands::{Mods, vk};
use crate::containers::ContainerId;
use crate::native;
use crate::overlay::{self, Mode};
use crate::session::{SavedTab, SavedWindow, Session, WindowState};
use crate::tab_groups::MenuGroups;
use crate::tabs::{Beside, GroupId, Placement, Tab, TabId, Tabs};
use crate::top_rows::TopRows;
use crate::url::is_tab_url;
use crate::workspaces::MenuSpaces;
use std::collections::VecDeque;

/// How many entries (a tab, the tabs closed together, or a window)
/// Ctrl+Shift+T can bring back.
pub const MAX_CLOSED: usize = 25;
/// And how many tabs they hold in all: entries of many tabs push the oldest
/// out sooner. The newest entry is kept whole.
const MAX_CLOSED_TABS: usize = 2000;

/// Where the UI asked for a tab's or a group's menu, in its CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuAt {
    pub x: u16,
    /// Sent only by the tab column, and ignored without one: the row's menus
    /// open just under it.
    pub y: Option<u16>,
}

impl MenuAt {
    /// `<x>` or `<x>:<y>`, and nothing after.
    pub fn parse(arg: &str) -> Option<Self> {
        let (x, y) = match arg.split_once(':') {
            Some((x, y)) => (x, Some(y.parse().ok()?)),
            None => (arg, None),
        };
        Some(Self { x: x.parse().ok()?, y })
    }
}

/// UI commands of the strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StripCmd {
    /// `move:<id>:<index>[:<group>]`: the user dropped tab `id` at strip
    /// position `to`, inside `group` as the strip drew it.
    Move { id: TabId, to: usize, group: Option<GroupId> },
    /// `mute:<id>`: the speaker button of a tab.
    ToggleMute(TabId),
    /// `pin:<id>`: pins tab `id`, or unpins it (its context menu).
    TogglePin(TabId),
    /// `tab-menu:<id>:<x>[:<y>]`: right click, Shift+F10 or the Menu key on
    /// tab `id`; the menu opens at `at`.
    Menu { id: TabId, at: MenuAt },
    /// `tab-close:<id>`: "Sekmeyi kapat" in the tab's context menu.
    Close(TabId),
    /// `tab-close-others:<id>` and `tab-close-right:<id>`: "Close other tabs"
    /// and "Close tabs to the right" in the tab's context menu.
    CloseBeside { id: TabId, side: Beside },
    /// `tab-duplicate:<id>`: "Duplicate" in the tab's context menu.
    Duplicate(TabId),
    /// `tab-reload:<id>`: "Reload" in the tab's context menu.
    Reload(TabId),
    /// `tab-window:<id>`: "Move to new window" in the tab's context menu.
    MoveToWindow(TabId),
    /// `tab-to-window:<id>:<window>`: "Move to window: …" in the tab's context
    /// menu. The window's number is the page's word: it is looked up.
    MoveToOpenWindow { id: TabId, to: u32 },
    /// `split-open:<id>`: "Open in split view" in the tab's context menu,
    /// which puts tab `id` beside the active one.
    SplitOpen(TabId),
    /// `split-separate:<id>`: "Separate tabs" in the tab's context menu.
    SplitSeparate(TabId),
    /// `split-swap:<id>`: "Swap sides" in the tab's context menu.
    SplitSwap(TabId),
    /// `split-ratio:<permille>`: the divider between the panes was moved. At
    /// most 1000 here; `Ratio::new` brings it into what a pane may have.
    SplitRatio(u16),
}

impl StripCmd {
    /// `name` and `arg` of a `name:arg` message. Numbers only: the index is
    /// at most a `u16` here and `Tabs::move_to` refuses one past the end.
    pub fn parse(name: &str, arg: &str) -> Option<Self> {
        match name {
            "move" => {
                let mut parts = arg.split(':');
                let id = parts.next()?.parse().ok()?;
                let to = parts.next()?.parse::<u16>().ok()?.into();
                let group = match parts.next() {
                    Some(group) => Some(GroupId(group.parse().ok()?)),
                    None => None,
                };
                parts.next().is_none().then_some(Self::Move { id, to, group })
            }
            "mute" => Some(Self::ToggleMute(arg.parse().ok()?)),
            "pin" => Some(Self::TogglePin(arg.parse().ok()?)),
            "tab-menu" => {
                let (id, at) = arg.split_once(':')?;
                Some(Self::Menu { id: id.parse().ok()?, at: MenuAt::parse(at)? })
            }
            "tab-close" => Some(Self::Close(arg.parse().ok()?)),
            "tab-close-others" => Some(Self::CloseBeside { id: arg.parse().ok()?, side: Beside::Others }),
            "tab-close-right" => Some(Self::CloseBeside { id: arg.parse().ok()?, side: Beside::After }),
            "tab-duplicate" => Some(Self::Duplicate(arg.parse().ok()?)),
            "tab-reload" => Some(Self::Reload(arg.parse().ok()?)),
            "tab-window" => Some(Self::MoveToWindow(arg.parse().ok()?)),
            "tab-to-window" => {
                let (id, to) = arg.split_once(':')?;
                Some(Self::MoveToOpenWindow { id: id.parse().ok()?, to: to.parse().ok()? })
            }
            "split-open" => Some(Self::SplitOpen(arg.parse().ok()?)),
            "split-separate" => Some(Self::SplitSeparate(arg.parse().ok()?)),
            "split-swap" => Some(Self::SplitSwap(arg.parse().ok()?)),
            "split-ratio" => Some(Self::SplitRatio(arg.parse().ok().filter(|&n| n <= 1000)?)),
            _ => None,
        }
    }
}

/// Keyboard shortcuts of the strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabKey {
    /// Ctrl+Shift+T.
    Reopen,
    /// Ctrl+1..8: the tab at that position (1-based), if there is one.
    Select(u8),
    /// Ctrl+9: the last tab, however many there are.
    Last,
    /// Ctrl+Shift+PgUp / PgDn: move the active tab one place.
    MoveLeft,
    MoveRight,
}

/// What a `TabKey` does to the current strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    Activate(TabId),
    Step { id: TabId, forward: bool },
    Reopen,
}

impl TabKey {
    /// Ctrl without Alt only, so AltGr (Ctrl+Alt) never matches: typing `{`
    /// or `~` with AltGr+digit on many layouts stays typing.
    pub fn from_key(key: u32, m: Mods) -> Option<Self> {
        if !m.ctrl || m.alt {
            return None;
        }
        Some(match key {
            vk::T if m.shift => Self::Reopen,
            vk::PRIOR if m.shift => Self::MoveLeft,
            vk::NEXT if m.shift => Self::MoveRight,
            _ if m.shift => return None,
            // Top-row digits and the numpad (NumLock on), as in Chrome.
            0x31..=0x38 => Self::Select((key - 0x30) as u8),
            0x61..=0x68 => Self::Select((key - 0x60) as u8),
            0x39 | 0x69 => Self::Last,
            _ => return None,
        })
    }

    /// Moving with a held key repeats; jumping and reopening do not (a held
    /// Ctrl+Shift+T would reopen the whole stack).
    pub fn repeats(self) -> bool {
        matches!(self, Self::MoveLeft | Self::MoveRight)
    }

    /// The action on this strip, or None when there is nothing to do
    /// (Ctrl+5 with three tabs, moving the first tab left, no tabs). Moves
    /// keep pinned tabs among themselves and the others after them; at a tab
    /// group's edge the step is leaving or joining it (`Tabs::step`).
    pub fn action(self, tabs: &Tabs) -> Option<KeyAction> {
        let active = tabs.active()?;
        let at = tabs.index_of(active)?;
        let range = tabs.group(at);
        // With no tab to step over, a tab can still step out of its group.
        let grouped = tabs.get(active).is_some_and(|t| t.group().is_some());
        let step = |forward: bool| {
            let next = if forward { at.checked_add(1) } else { at.checked_sub(1) };
            let room = next.is_some_and(|n| range.contains(&n));
            (room || grouped).then_some(KeyAction::Step { id: active, forward })
        };
        Some(match self {
            Self::Reopen => KeyAction::Reopen,
            Self::Select(n) => KeyAction::Activate(tabs.nth(usize::from(n).checked_sub(1)?)?),
            Self::Last => KeyAction::Activate(tabs.nth(tabs.len().checked_sub(1)?)?),
            Self::MoveLeft => step(false)?,
            Self::MoveRight => step(true)?,
        })
    }
}

/// A closed tab: what Ctrl+Shift+T and the history list need to bring it back.
#[derive(Debug, PartialEq, Eq)]
pub struct ClosedTab {
    pub url: String,
    /// The page's title, for its row in the history list. In memory only, and
    /// cut as history titles are (`ClosedTabs::keep`).
    pub title: String,
    /// Its strip position.
    pub at: usize,
    /// Its tab group, rejoined if that is still there.
    pub group: Option<GroupId>,
    /// It comes back in the same container.
    pub container: Option<ContainerId>,
}

/// One entry of the recently closed list.
#[derive(Debug)]
pub enum Closed {
    /// A closed tab, or the tabs one command closed together, in strip order
    /// (`more` is empty for a single one).
    Tabs { first: ClosedTab, more: Vec<ClosedTab> },
    /// A closed window, as a session would save it: its tabs, their order,
    /// pins, groups and containers, the shown one, and its place. Never a
    /// private one, and never without a tab. In memory only.
    Window(SavedWindow),
}

/// What a row of the history list is named after: the first tab of tabs, the
/// shown one of a window.
pub struct Face<'a> {
    pub title: &'a str,
    pub url: &'a str,
    pub container: Option<ContainerId>,
}

impl Closed {
    /// None for no tabs.
    fn of(tabs: impl IntoIterator<Item = ClosedTab>) -> Option<Self> {
        let mut tabs = tabs.into_iter();
        let first = tabs.next()?;
        Some(Self::Tabs { first, more: tabs.collect() })
    }

    /// Without the tabs `keep` (asked their address and container) refuses;
    /// None once none is left.
    fn retain(self, keep: impl Fn(&str, Option<ContainerId>) -> bool) -> Option<Self> {
        match self {
            Self::Tabs { first, more } => {
                Self::of(std::iter::once(first).chain(more).filter(|t| keep(&t.url, t.container)))
            }
            Self::Window(mut saved) => {
                let kept = |t: &SavedTab| keep(&t.url, t.container.and_then(ContainerId::new));
                crate::session::retain_window(&mut saved, kept);
                saved.any_tab().is_some().then_some(Self::Window(saved))
            }
        }
    }

    pub fn face(&self) -> Face<'_> {
        match self {
            Self::Tabs { first, .. } => Face { title: &first.title, url: &first.url, container: first.container },
            Self::Window(saved) => {
                let tab = saved.tabs.get(saved.active).or_else(|| saved.any_tab());
                Face {
                    title: tab.map_or("", |t| &t.title),
                    url: tab.map_or("", |t| &t.url),
                    container: tab.and_then(|t| t.container).and_then(ContainerId::new),
                }
            }
        }
    }

    /// How many tabs it brings back.
    pub fn count(&self) -> usize {
        match self {
            Self::Tabs { more, .. } => 1 + more.len(),
            Self::Window(saved) => saved.all_tabs().count(),
        }
    }
}

/// Names one entry of the closed-tabs stack for as long as it is there, so a
/// list drawn from the stack picks the tab it showed, whatever was closed or
/// reopened since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClosedKey(u64);

/// An entry taken off the stack (`ClosedTabs::take`), with what `put_back`
/// needs to return it to its place.
#[derive(Debug)]
pub struct Taken {
    key: ClosedKey,
    index: usize,
    entry: Closed,
}

impl Taken {
    /// The window to make, when the entry is one.
    pub fn window(&self) -> Option<&SavedWindow> {
        match &self.entry {
            Closed::Window(saved) => Some(saved),
            Closed::Tabs { .. } => None,
        }
    }
}

/// Recently closed tabs and windows.
#[derive(Debug, Default)]
pub struct ClosedTabs {
    /// Newest last.
    entries: VecDeque<(ClosedKey, Closed)>,
    /// The last key given out.
    last_key: u64,
    /// The next reopen is refused, as when WebView2 cannot make the webview.
    #[cfg(feature = "selftest")]
    pub refuse_next: bool,
}

impl ClosedTabs {
    /// `keep_together` for one tab.
    #[cfg(any(test, feature = "selftest"))]
    pub fn keep(&mut self, tab: ClosedTab) {
        self.keep_together([tab]);
    }

    /// Remembers tabs closed together as one entry. Only http(s) pages and the
    /// settings page: a blank tab has nothing to bring back, and nothing else
    /// is ever loaded in a content tab. Never the UI's own origin, and never a
    /// URL over `MAX_URL_LEN` (refused, not cut: a cut URL would reopen some
    /// other address). At most as many as a window's session holds.
    fn keep_together(&mut self, tabs: impl IntoIterator<Item = ClosedTab>) {
        let web = |url: &str| is_tab_url(url) && !crate::ui::is_ui_url(url);
        let kept = tabs
            .into_iter()
            .filter(|t| t.url == crate::url::SETTINGS_URL || web(&t.url))
            .take(crate::session::MAX_TABS)
            .map(|t| ClosedTab { title: crate::history::clean_title(&t.title), ..t });
        if let Some(entry) = Closed::of(kept) {
            self.push_entry(entry);
        }
    }

    fn push_entry(&mut self, entry: Closed) {
        self.last_key += 1;
        self.entries.push_back((ClosedKey(self.last_key), entry));
        self.trim();
    }

    /// Drops the oldest entries over either cap.
    fn trim(&mut self) {
        let mut tabs: usize = self.entries.iter().map(|(_, e)| e.count()).sum();
        while self.entries.len() > MAX_CLOSED || (tabs > MAX_CLOSED_TABS && self.entries.len() > 1) {
            let Some((_, oldest)) = self.entries.pop_front() else { break };
            tabs -= oldest.count();
        }
    }

    /// `keep` for a tab of no group and no container.
    #[cfg(any(test, feature = "selftest"))]
    pub fn push(&mut self, url: &str, at: usize) {
        self.keep(ClosedTab { url: url.to_string(), title: String::new(), at, group: None, container: None });
    }

    /// Remembers a window about to close, with `tabs` at `placement`, as one
    /// entry: what a session would save of it (web pages and the settings
    /// page, at most as many as a session holds). One with nothing of that is
    /// not remembered. Never to be called for a private window.
    pub fn remember_window(&mut self, tabs: &Tabs, placement: WindowState) {
        let Session { tabs, active, groups, spaces, .. } = Session::capture(tabs);
        let mut saved = SavedWindow { tabs, active, window: placement, groups, spaces };
        if saved.any_tab().is_none() {
            return;
        }
        for tab in saved.all_tabs_mut() {
            tab.title = crate::history::clean_title(&tab.title);
        }
        self.push_entry(Closed::Window(saved));
    }

    /// Remembers tab `id` of `tabs`, which is about to close.
    pub fn remember(&mut self, tabs: &Tabs, id: TabId) {
        self.remember_together(tabs, &[id]);
    }

    /// Remembers tabs `ids` of `tabs`, about to close together.
    pub fn remember_together(&mut self, tabs: &Tabs, ids: &[TabId]) {
        let closing = tabs.iter().enumerate().filter(|(_, t)| ids.contains(&t.id));
        self.keep_together(closing.map(|(at, t)| ClosedTab {
            url: t.address().to_owned(),
            title: t.own_title().to_owned(),
            at,
            group: t.group(),
            container: t.container,
        }));
    }

    /// The entries, newest first.
    pub fn newest_first(&self) -> impl Iterator<Item = (ClosedKey, &Closed)> {
        self.entries.iter().rev().map(|(key, entry)| (*key, entry))
    }

    /// Takes the entry `key` names off the stack; None once it has left it.
    pub fn take(&mut self, key: ClosedKey) -> Option<Taken> {
        let index = self.entries.iter().position(|(k, _)| *k == key)?;
        let (key, entry) = self.entries.remove(index)?;
        Some(Taken { key, index, entry })
    }

    /// Returns an entry that did not open to the place it was taken from.
    pub fn put_back(&mut self, taken: Taken) {
        let Taken { key, index, entry } = taken;
        self.entries.insert(index.min(self.entries.len()), (key, entry));
        self.trim();
    }

    /// The first tab of the newest entry, which leaves the stack; None for a
    /// window, which leaves it too.
    #[cfg(any(test, feature = "selftest"))]
    pub fn pop(&mut self) -> Option<ClosedTab> {
        self.entries.pop_back().and_then(|(_, entry)| match entry {
            Closed::Tabs { first, .. } => Some(first),
            Closed::Window(_) => None,
        })
    }

    /// Drops the tabs `keep` refuses, and the entries left without any.
    fn retain(&mut self, keep: impl Fn(&str, Option<ContainerId>) -> bool) {
        let entries = std::mem::take(&mut self.entries);
        self.entries = entries.into_iter().filter_map(|(key, e)| Some((key, e.retain(&keep)?))).collect();
    }

    /// Forgets the closed tabs of a deleted container: they cannot come back
    /// in it, and must not come back outside it.
    pub fn forget_container(&mut self, container: ContainerId) {
        self.retain(|_, of| of != Some(container));
    }

    /// Forgets every closed tab (history deleted or browsing data cleared).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Forgets the closed tabs at `url` (compared as history stores it:
    /// without `#fragment` or credentials), as that address left history.
    pub fn forget(&mut self, url: &str) {
        let url = crate::history::normalize(url);
        self.retain(|of, _| crate::history::normalize(of) != url);
    }

    #[cfg(any(test, feature = "selftest"))]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// The address that names what Ctrl+Shift+T would reopen next.
    #[cfg(feature = "selftest")]
    pub fn newest(&self) -> Option<&str> {
        self.entries.back().map(|(_, e)| e.face().url)
    }
}

/// The tab context menu: its width, row height and padding (overlay.html).
/// The padding is the 4 px above and below the rows and the overlay's 1 px
/// border at the top and the bottom.
const MENU_W: f64 = 232.0;
const MENU_ROW_H: f64 = 32.0;
const MENU_PAD: f64 = 10.0;
const MENU_EDGE: f64 = 8.0;

/// A menu of `rows` rows at `x`, kept inside the window. With `y` (the tab
/// column) it opens there, moved up as far as it takes to fit; without, it
/// opens under the tab row, over the toolbar.
fn menu_rect(size: tao::dpi::LogicalSize<f64>, x: f64, y: Option<f64>, rows: usize, top: TopRows) -> wry::Rect {
    let w = MENU_W.min((size.width - 2.0 * MENU_EDGE).max(1.0));
    let x = x.min(size.width - w - MENU_EDGE).max(0.0);
    let full = rows as f64 * MENU_ROW_H + MENU_PAD;
    let (y, h) = match y {
        Some(y) => {
            let h = full.min((size.height - 2.0 * MENU_EDGE).max(1.0));
            (y.min(size.height - h - MENU_EDGE).max(0.0), h)
        }
        None => {
            let y = top.tabs;
            (y, full.min((size.height - y - MENU_EDGE).max(1.0)))
        }
    };
    overlay::rect(x, y, w, h)
}

/// The current window's rectangle for a tab's or a group's menu of `rows`
/// rows asked for at `at`. Without a tab column the UI's `y` is not used.
pub(crate) fn menu_bounds(app: &App, at: MenuAt, rows: usize) -> wry::Rect {
    let y = at.y.filter(|_| app.side() > 0.0).map(f64::from);
    menu_rect(overlay::win_size(app), f64::from(at.x), y, rows, app.top_rows())
}

/// What the tab context menu draws (`xbm.tab`): whether the tab is pinned or
/// muted (the wording of an item), and which items are offered, none of which
/// would do nothing.
#[derive(serde::Serialize)]
struct MenuView {
    id: TabId,
    pinned: bool,
    muted: bool,
    /// "Mute tab": not for a tab that has no page yet (a restored one nobody
    /// has shown).
    mutable: bool,
    /// "Reload" (`reloadable`).
    reloadable: bool,
    /// "Duplicate": web tabs (a window has one settings tab).
    duplicable: bool,
    /// "Add to reading list" (`reading_list::can_add`).
    readable: bool,
    /// "Move to new window": not for a window's only tab, nor at
    /// `MAX_WINDOWS` windows.
    movable: bool,
    /// The "Move to window: …" items.
    windows: Vec<MenuWindow>,
    /// "Close other tabs" and "Close tabs to the right": each only with a tab
    /// that is not pinned there.
    others: bool,
    right: bool,
    /// "Open in split view": a tab that can go beside the active one.
    join: bool,
    /// "Separate tabs" and "Swap sides": a tab that is half of a pair.
    split: bool,
    /// The tab group items.
    groups: MenuGroups,
    /// The workspace items.
    spaces: MenuSpaces,
}

impl MenuView {
    /// The rows it draws (overlay.html): "Pin", the items offered ("Close tab"
    /// is for a tab that is not pinned) and the group ones.
    fn rows(&self) -> usize {
        let offered = [
            self.mutable,
            self.reloadable,
            self.duplicable,
            self.readable,
            self.join,
            self.movable,
            !self.pinned,
            self.others,
            self.right,
        ];
        let pair_items = if self.split { 2 } else { 0 };
        1 + pair_items
            + offered.into_iter().filter(|&on| on).count()
            + self.windows.len()
            + self.groups.rows()
            + self.spaces.rows()
    }
}

/// Another window a tab can move to.
#[derive(Debug, serde::Serialize)]
struct MenuWindow {
    id: u32,
    name: String,
}

/// The other windows tab `tab` may move to: those of the current one's kind (a
/// tab never moves between a private and a normal window) that take it
/// (`Tabs::takes`), at most `MAX_WINDOWS - 1`.
fn other_windows(app: &App, tab: &Tab) -> Vec<MenuWindow> {
    let (here, private) = (app.win_id(), app.win().private);
    app.wins
        .iter()
        .filter(|(id, w)| *id != here && w.private == private && w.tabs.takes(tab))
        .map(|(id, w)| MenuWindow { id: id.number(), name: window_name(&w.tabs) })
        .collect()
}

/// What a window is called in the menu: the tab it shows, named as the strip
/// names it (title, else address, else "New tab"), no longer than a kept
/// title.
fn window_name(tabs: &Tabs) -> String {
    let name = tabs.active().and_then(|id| tabs.get(id)).map(|t| {
        if !t.title.trim().is_empty() {
            crate::history::clean_title(&t.title)
        } else if t.url != crate::url::BLANK {
            crate::history::clean_title(&crate::tabs::shown_address(&t.url))
        } else {
            String::new()
        }
    });
    name.filter(|n| !n.is_empty()).unwrap_or_else(|| crate::i18n::t("strip.new-tab").to_string())
}

/// A web page that is there to be loaded again: tab `id` has one, or is the
/// shown tab, whose missing one is made.
fn reloadable(app: &App, id: TabId) -> bool {
    app.win().tabs.get(id).is_some_and(|t| t.is_web() && !t.is_blank())
        && (app.view(id).is_some() || app.win().tabs.active() == Some(id))
}

/// Whether tab `id` can be put beside the active one: `Tabs::join` would not
/// refuse.
fn can_join(tabs: &Tabs, id: TabId) -> bool {
    tabs.active().is_some_and(|active| {
        active != id && tabs.can_split(active) && tabs.can_split(id) && tabs.partner(active) != Some(id)
    })
}

/// Opens tab `id`'s context menu: pin or unpin, mute or unmute, reload,
/// duplicate, add to the reading list, the tab group items (none for a pinned tab), move to a new
/// window, close (not for a pinned tab, which is unpinned first), and close the
/// other tabs or those to the right. Asked again while up, it is drawn again,
/// so a right click and the key that follows it cannot toggle it shut.
fn open_menu(app: &mut App, id: TabId, at: MenuAt) {
    let Some(tab) = app.win().tabs.get(id) else { return };
    let (pinned, muted, duplicable) = (tab.pinned(), tab.muted, tab.is_web() && tab.address_is_whole());
    let tabs = &app.win().tabs;
    let view = MenuView {
        id,
        pinned,
        muted,
        mutable: app.page_view(id).is_some(),
        reloadable: reloadable(app, id),
        duplicable,
        readable: crate::reading_list::can_add(tab),
        // (A private tab is not moved out: the new window would be a normal
        // one, and a page does not change profile, #29.)
        movable: tabs.total() > 1 && app.can_open_window() && !app.win().private,
        windows: other_windows(app, tab),
        others: !tabs.beside(id, Beside::Others).is_empty(),
        right: !tabs.beside(id, Beside::After).is_empty(),
        join: can_join(tabs, id),
        split: tabs.split_of(id).is_some(),
        groups: MenuGroups::of(tabs, id),
        spaces: MenuSpaces::of(tabs),
    };
    crate::popup::close(app, false);
    overlay::hand_over_from_strip(app, None);
    if app.win().fullscreen.on() {
        crate::page_tools::leave_fullscreen(app);
    }
    let bounds = menu_bounds(app, at, view.rows());
    let json = serde_json::to_string(&view).unwrap_or_else(|_| "null".into());
    app.win_mut().overlay.menu_tab = Some(id);
    let js = format!("{};xbm.tab({json})", crate::keymap::keys_js("xbm"));
    overlay::show(app, Mode::TabMenu, js, bounds);
}

/// Gives the keyboard back to tab `id` in the strip, after its context
/// menu closed. False when there is no such tab or the strip is hidden.
pub fn focus_tab(app: &App, id: TabId) -> bool {
    if app.win().tabs.get(id).is_none() || app.win().fullscreen.on() {
        return false;
    }
    app.focus_strip();
    let _ = app.win().ui.evaluate_script(&format!("xb.focusTab({id})"));
    true
}

/// Closes the tab context menu (if that is what is up) and puts the
/// keyboard back on its tab, or where a tab switch would put it.
pub fn leave_menu(app: &mut App) {
    if app.win().overlay.mode != Mode::TabMenu {
        return;
    }
    let id = app.win_mut().overlay.menu_tab.take();
    overlay::close(app);
    if !id.is_some_and(|id| focus_tab(app, id)) {
        app.focus_after_switch();
    }
}

/// `UiCommand::Strip`.
pub fn on_command(app: &mut App, cmd: StripCmd) {
    match cmd {
        StripCmd::Move { id, to, group } => {
            app.win_mut().tabs.move_to(id, to, group);
            // Always answered with a render, refused moves too: after a drop
            // the UI keeps the dragged order until this state arrives.
            app.mark_dirty();
        }
        StripCmd::ToggleMute(id) => {
            let Some(muted) = app.win().tabs.get(id).map(|t| !t.muted) else { return };
            if app.page_view(id).is_some_and(|v| native::set_muted(v, muted)) {
                // IsMutedChanged confirms it too; showing it now saves a frame.
                if let Some(t) = app.win_mut().tabs.get_mut(id) {
                    t.muted = muted;
                }
                app.mark_dirty();
            }
            // (From the tab's context menu, this closes it; the speaker button has none.)
            leave_menu(app);
        }
        StripCmd::TogglePin(id) => {
            let Some(on) = app.win().tabs.get(id).map(|t| !t.pinned()) else { return };
            if app.win_mut().tabs.set_pinned(id, on) {
                app.mark_dirty();
            }
            leave_menu(app);
        }
        StripCmd::Menu { id, at } => open_menu(app, id, at),
        StripCmd::Close(id) => {
            if app.win().overlay.mode != Mode::TabMenu {
                return;
            }
            app.win_mut().overlay.menu_tab = None;
            overlay::close(app);
            // (Refused for a pinned tab: the menu offers no close for one.)
            app.close_tab(id, true);
            app.focus_after_switch();
        }
        StripCmd::CloseBeside { id, side } => {
            if leave_for_item(app, id) {
                app.focus_after_switch();
                let mut ids = app.win().tabs.beside(id, side);
                // As many as one entry of the recently closed list holds; any
                // more stay open.
                ids.truncate(crate::session::MAX_TABS);
                close_ask::request(app, Closing::Tabs { anchor: id, ids });
            }
        }
        StripCmd::Duplicate(id) => {
            if leave_for_item(app, id) {
                duplicate(app, id);
                app.focus_after_switch();
            }
        }
        StripCmd::Reload(id) => {
            if app.win().overlay.mode == Mode::TabMenu && reloadable(app, id) {
                app.reload_tab(id);
                leave_menu(app);
            }
        }
        StripCmd::MoveToWindow(id) => {
            if !leave_for_item(app, id) {
                return;
            }
            if app.win().private {
                return app.focus_after_switch();
            }
            // Refused: the window's only tab. The window itself is made after this
            // event, and the tab moves into it there.
            // (The menu offers it only below `MAX_WINDOWS` windows; a forged
            // command at the limit is refused here, and logged as Ctrl+N is.)
            if app.win().tabs.total() > 1 && !app.request_window(NewWindow { tab: Some(id), ..NewWindow::default() }) {
                log!("no new window for the tab: {} are open", crate::win::MAX_WINDOWS);
            }
            app.focus_after_switch();
        }
        StripCmd::MoveToOpenWindow { id, to } => {
            if !leave_for_item(app, id) {
                return;
            }
            // Refused: no such window now, this one, or one of the other kind.
            if let Some(to) = app.wins.numbered(to)
                && app.send_tab(id, to)
            {
                app.wins.select(to);
                if app.win().window.is_minimized() {
                    app.win().window.set_minimized(false);
                }
                app.bring_to_front();
            }
            app.focus_after_switch();
        }
        StripCmd::SplitOpen(id) => {
            if leave_for_item(app, id) {
                app.split_with(id);
                app.focus_after_switch();
            }
        }
        StripCmd::SplitSeparate(id) => {
            if leave_for_item(app, id) {
                app.separate_split(id);
                app.focus_after_switch();
            }
        }
        StripCmd::SplitSwap(id) => {
            if leave_for_item(app, id) {
                app.swap_split_sides(id);
                app.focus_after_switch();
            }
        }
        StripCmd::SplitRatio(permille) => app.set_split_ratio(permille),
    }
}

/// Takes the tab menu down for one of its items on tab `id`. False, and
/// nothing changes, when the menu is not up or the window has no such tab (a
/// forged number).
pub(crate) fn leave_for_item(app: &mut App, id: TabId) -> bool {
    if app.win().overlay.mode != Mode::TabMenu || app.win().tabs.get(id).is_none() {
        return false;
    }
    app.win_mut().overlay.menu_tab = None;
    overlay::close(app);
    true
}

/// "Duplicate": the page tab `id` shows, loaded again in a new tab right after
/// it, with its container, group, pin, zoom and mute (a private window's copy
/// is private, as every tab there is). History, scroll position and typed text
/// stay with the original.
fn duplicate(app: &mut App, id: TabId) {
    let Some(tab) = app.win().tabs.get(id).filter(|t| t.is_web() && t.address_is_whole()) else { return };
    let (url, zoom, muted, container) = (tab.address().to_owned(), tab.zoom, tab.muted, tab.container);
    let copy = match app.open_tab_contained(&url, Placement::End, true, container) {
        Ok(copy) => copy,
        Err(e) => return log!("cannot duplicate tab {id}: {e}"),
    };
    app.win_mut().tabs.place_after(copy, id);
    app.zoom_and_mute(copy, zoom, muted);
    app.mark_dirty();
}

/// "Close other tabs" and "Close tabs to the right" of tab `anchor`, after the
/// question if there was one: those of `asked` still there to close. In a
/// normal window what closes becomes one entry of the recently closed list, so
/// all of it can be brought back.
pub fn close_beside(app: &mut App, anchor: TabId, asked: &[TabId]) {
    let ids = app.win().tabs.still_beside(anchor, asked);
    // A pair losing a half is separated first: activating the anchor below
    // would put the other half on screen, loading it only to close it.
    // (Separating moves no tab.)
    if app.win().tabs.partner(anchor).is_some_and(|p| ids.contains(&p)) {
        app.separate_split(anchor);
    }
    // The shown tab is left first, so no other tab is loaded on the way.
    if app.win().tabs.active().is_some_and(|id| ids.contains(&id)) {
        app.activate(anchor);
    }
    if !app.win().private {
        app.closed.remember_together(&app.wins.current().tabs, &ids);
    }
    for id in ids {
        app.close_tab(id, false);
    }
}

/// `Shortcut::Tab`.
pub fn on_key(app: &mut App, key: TabKey) {
    match key.action(&app.win().tabs) {
        Some(KeyAction::Activate(id)) => app.activate(id),
        Some(KeyAction::Step { id, forward }) => {
            if app.win_mut().tabs.step(id, forward) {
                app.mark_dirty();
            }
        }
        // The stack is the normal windows': a private window neither feeds it
        // nor draws from it (it would open a normal page in private, or show a
        // private window what the others closed).
        Some(KeyAction::Reopen) if app.win().private => {}
        Some(KeyAction::Reopen) => {
            let newest = app.closed.newest_first().next().map(|(key, _)| key);
            if let Some(key) = newest {
                reopen(app, key);
            }
        }
        None => {}
    }
}

/// How bringing an entry of the recently closed list back went.
enum Reopened {
    Done,
    /// Nothing of it can come back: its container is gone.
    Gone,
    /// It could not be opened: the entry keeps its place, for the next try.
    Refused,
}

/// Brings entry `key` of the recently closed list back. Ctrl+Shift+T and the
/// history list's "Recently closed" rows both come here; neither calls it in a
/// private window. False when the entry has left the stack, its containers are
/// gone (the entry is dropped then), or the tab could not be opened (the entry
/// then keeps its place, for the next try).
pub fn reopen(app: &mut App, key: ClosedKey) -> bool {
    let Some(taken) = app.closed.take(key) else { return false };
    let done = match &taken.entry {
        Closed::Tabs { first, more } if more.is_empty() => reopen_tab(app, first),
        Closed::Tabs { first, more } => reopen_together(app, std::iter::once(first).chain(more)),
        Closed::Window(_) => return reopen_window(app, taken),
    };
    match done {
        Reopened::Done => true,
        Reopened::Gone => false,
        Reopened::Refused => {
            app.closed.put_back(taken);
            false
        }
    }
}

/// A closed window: `main` makes it right after this event, and returns the
/// entry to the list if it cannot (`NewWindow::closed`). False, the entry
/// keeping its place, when there are as many windows as there can be.
fn reopen_window(app: &mut App, taken: Taken) -> bool {
    if !app.can_open_window() {
        app.closed.put_back(taken);
        return false;
    }
    // As opening a tab does (the history list must not stay up).
    overlay::close(app);
    app.request_window(NewWindow { closed: Some(taken), ..NewWindow::default() })
}

/// A single closed tab: where it was, in its container, shown, and into its
/// group if that is still there.
fn reopen_tab(app: &mut App, tab: &ClosedTab) -> Reopened {
    let (at, group, container) = (tab.at, tab.group, tab.container);
    // Never opened outside its container, which would sign the request with
    // another account (`session` leaves such a tab out too). Deleting a
    // container drops its entries (`forget_container`); this backs that up.
    if container.is_some_and(|c| app.containers.get(c).is_none()) {
        return Reopened::Gone;
    }
    // (The self-test cannot make WebView2 refuse a webview, so it says here
    // that the next one is refused.)
    #[cfg(feature = "selftest")]
    let refused = std::mem::take(&mut app.closed.refuse_next);
    #[cfg(not(feature = "selftest"))]
    let refused = false;
    // The settings tab comes back where it was, unless the window has one by
    // now (a window has only one, and it stays where it is).
    let id = if tab.url == crate::url::SETTINGS_URL {
        let had = app.win().tabs.settings_tab().is_some();
        if !refused {
            crate::settings::open_at(app, None, Placement::At(at));
        }
        let Some(tab) = app.win().tabs.settings_tab() else { return Reopened::Refused };
        (!had).then_some(tab)
    } else {
        let opened = if refused {
            None
        } else {
            app.open_tab_contained(&tab.url, Placement::At(at), true, container)
                .inspect_err(|e| log!("cannot reopen a closed tab: {e}"))
                .ok()
        };
        let Some(id) = opened else { return Reopened::Refused };
        if let Some(v) = app.view(id) {
            app.focus_view(v);
        }
        Some(id)
    };
    if let (Some(id), Some(group)) = (id, group)
        && app.win_mut().tabs.rejoin_group(id, group, at)
    {
        app.mark_dirty();
    }
    Reopened::Done
}

/// Tabs closed together: each back at its place, in strip order. As with a
/// restored session no page is loaded until its tab is shown, and the tab shown
/// stays shown.
fn reopen_together<'a>(app: &mut App, tabs: impl Iterator<Item = &'a ClosedTab>) -> Reopened {
    let mut any = false;
    for tab in tabs {
        if tab.container.is_some_and(|c| app.containers.get(c).is_none()) {
            continue;
        }
        // A window has one settings tab.
        if tab.url == crate::url::SETTINGS_URL && app.win().tabs.settings_tab().is_some() {
            continue;
        }
        let id = app.add_tab(&tab.url, Placement::At(tab.at));
        let strip = &mut app.win_mut().tabs;
        if let Some(t) = strip.get_mut(id).filter(|t| t.is_web()) {
            t.title.clone_from(&tab.title);
            t.container = tab.container;
        }
        if let Some(group) = tab.group {
            strip.rejoin_group(id, group, tab.at);
        }
        any = true;
    }
    if !any {
        return Reopened::Gone;
    }
    // As opening one tab does (the history list must not stay up over it).
    overlay::close(app);
    app.focus_after_switch();
    app.mark_dirty();
    Reopened::Done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::Tab;

    const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false };
    const CTRL_SHIFT: Mods = Mods { ctrl: true, shift: true, alt: false };
    const ALTGR: Mods = Mods { ctrl: true, shift: false, alt: true };
    const SHIFT: Mods = Mods { ctrl: false, shift: true, alt: false };

    fn popped(c: &mut ClosedTabs) -> Option<(String, usize)> {
        c.pop().map(|t| (t.url, t.at))
    }

    #[test]
    fn parses_strip_commands() {
        assert_eq!(StripCmd::parse("move", "3:0"), Some(StripCmd::Move { id: 3, to: 0, group: None }));
        assert_eq!(StripCmd::parse("move", "3:65535"), Some(StripCmd::Move { id: 3, to: 65535, group: None }));
        assert_eq!(StripCmd::parse("move", "3:1:9"), Some(StripCmd::Move { id: 3, to: 1, group: Some(GroupId(9)) }));
        assert_eq!(StripCmd::parse("mute", "12"), Some(StripCmd::ToggleMute(12)));
        assert_eq!(StripCmd::parse("pin", "12"), Some(StripCmd::TogglePin(12)));
        let menu = |x, y| Some(StripCmd::Menu { id: 12, at: MenuAt { x, y } });
        assert_eq!(StripCmd::parse("tab-menu", "12:0"), menu(0, None));
        assert_eq!(StripCmd::parse("tab-menu", "12:65535"), menu(65535, None));
        assert_eq!(StripCmd::parse("tab-menu", "12:7:65535"), menu(7, Some(65535)));
        assert_eq!(StripCmd::parse("tab-close", "12"), Some(StripCmd::Close(12)));
        assert_eq!(StripCmd::parse("tab-window", "12"), Some(StripCmd::MoveToWindow(12)));
        assert_eq!(StripCmd::parse("tab-duplicate", "12"), Some(StripCmd::Duplicate(12)));
        assert_eq!(StripCmd::parse("tab-reload", "12"), Some(StripCmd::Reload(12)));
        assert_eq!(StripCmd::parse("tab-to-window", "12:3"), Some(StripCmd::MoveToOpenWindow { id: 12, to: 3 }));
        for arg in ["", "12", "12:", ":3", "12:3:4", "-1:3", "12:-1", "a:3", "12:a", "12: 3", "12:4294967296"] {
            assert_eq!(StripCmd::parse("tab-to-window", arg), None, "tab-to-window:{arg}");
        }
        let beside = |side| Some(StripCmd::CloseBeside { id: 12, side });
        assert_eq!(StripCmd::parse("tab-close-others", "12"), beside(Beside::Others));
        assert_eq!(StripCmd::parse("tab-close-right", "12"), beside(Beside::After));
        for name in ["tab-duplicate", "tab-reload", "tab-close-others", "tab-close-right"] {
            for arg in ["", "-1", "1:2", "a", " 1", "1 ", "4294967296"] {
                assert_eq!(StripCmd::parse(name, arg), None, "{name}:{arg}");
            }
        }
        for (name, arg) in [
            ("move", ""),
            ("move", "3"),
            ("move", "3:"),
            ("move", ":1"),
            ("move", "3:-1"),
            ("move", "3:65536"),
            ("move", "3:1:"),
            ("move", "3:1:x"),
            ("move", "3:1:2:4"),
            ("move", "x:1"),
            ("move", "3:1.0"),
            ("mute", ""),
            ("mute", "-1"),
            ("mute", "1:2"),
            ("mute", "a"),
            ("other", "1"),
            ("pin", ""),
            ("pin", "-1"),
            ("pin", "1:2"),
            ("pin", "a"),
            ("pin", "99999999999999999999999"),
            ("tab-menu", ""),
            ("tab-menu", "1"),
            ("tab-menu", "1:"),
            ("tab-menu", ":1"),
            ("tab-menu", "1:-5"),
            ("tab-menu", "1:65536"),
            ("tab-menu", "1:2:3:4"),
            ("tab-menu", "1:2:"),
            ("tab-menu", "1::3"),
            ("tab-menu", "1:2:-3"),
            ("tab-menu", "1:2:65536"),
            ("tab-menu", "1:2:y"),
            ("tab-menu", "1:2.5"),
            ("tab-window", ""),
            ("tab-window", "-1"),
            ("tab-window", "1:2"),
            ("tab-window", "a"),
            ("tab-close", ""),
            ("tab-close", "-1"),
            ("tab-close", "1:2"),
            ("tab-close", "a"),
        ] {
            assert_eq!(StripCmd::parse(name, arg), None, "{name}:{arg}");
        }
    }

    #[test]
    fn parses_split_commands_and_refuses_anything_else() {
        assert_eq!(StripCmd::parse("split-open", "7"), Some(StripCmd::SplitOpen(7)));
        assert_eq!(StripCmd::parse("split-separate", "7"), Some(StripCmd::SplitSeparate(7)));
        assert_eq!(StripCmd::parse("split-swap", "7"), Some(StripCmd::SplitSwap(7)));
        assert_eq!(StripCmd::parse("split-ratio", "0"), Some(StripCmd::SplitRatio(0)));
        assert_eq!(StripCmd::parse("split-ratio", "1000"), Some(StripCmd::SplitRatio(1000)));
        for name in ["split-open", "split-separate", "split-swap", "split-ratio"] {
            for arg in ["", "-1", "1.5", "NaN", "7:8", " 7", "99999999999999999999999999"] {
                assert_eq!(StripCmd::parse(name, arg), None, "{name}:{arg}");
            }
        }
        for arg in ["1001", "65535", "65536"] {
            assert_eq!(StripCmd::parse("split-ratio", arg), None, "split-ratio:{arg}");
        }
    }

    #[test]
    fn a_tab_is_offered_beside_the_active_one_only_when_it_can_go_there() {
        let mut tabs = Tabs::new();
        let [a, b, c, d] = [(); 4].map(|()| tabs.add("about:blank", Placement::End));
        assert!(tabs.activate(a));
        assert!(!can_join(&tabs, a));
        assert!(can_join(&tabs, b));
        assert!(!can_join(&tabs, d + 1));
        assert!(tabs.set_pinned(d, true));
        assert!(!can_join(&tabs, d));
        assert!(tabs.join(a, b));
        assert!(!can_join(&tabs, b));
        assert!(can_join(&tabs, c));
    }

    #[test]
    fn maps_ctrl_digits_and_strip_keys() {
        for d in 1..=8u8 {
            assert_eq!(TabKey::from_key(0x30 + u32::from(d), CTRL), Some(TabKey::Select(d)));
            assert_eq!(TabKey::from_key(0x60 + u32::from(d), CTRL), Some(TabKey::Select(d)), "numpad {d}");
        }
        assert_eq!(TabKey::from_key(0x39, CTRL), Some(TabKey::Last));
        assert_eq!(TabKey::from_key(0x69, CTRL), Some(TabKey::Last));
        assert_eq!(TabKey::from_key(0x30, CTRL), None, "Ctrl+0 is zoom reset");
        assert_eq!(TabKey::from_key(vk::T, CTRL_SHIFT), Some(TabKey::Reopen));
        assert_eq!(TabKey::from_key(vk::PRIOR, CTRL_SHIFT), Some(TabKey::MoveLeft));
        assert_eq!(TabKey::from_key(vk::NEXT, CTRL_SHIFT), Some(TabKey::MoveRight));
        assert_eq!(TabKey::from_key(vk::T, CTRL), None, "Ctrl+T is the new-tab shortcut");
        assert_eq!(TabKey::from_key(0x31, CTRL_SHIFT), None, "Ctrl+Shift+1");
        assert_eq!(TabKey::from_key(0x31, SHIFT), None, "Shift+1 types !");
        assert_eq!(TabKey::from_key(0x31, Mods::default()), None);
        assert_eq!(TabKey::from_key(vk::PRIOR, CTRL), None, "Ctrl+PgUp is tab cycling");
    }

    #[test]
    fn altgr_never_matches() {
        for key in 0..=0xFF_u32 {
            for shift in [false, true] {
                assert_eq!(TabKey::from_key(key, Mods { shift, ..ALTGR }), None, "vk {key:#x}");
            }
        }
    }

    #[test]
    fn only_moves_repeat() {
        assert!(TabKey::MoveLeft.repeats() && TabKey::MoveRight.repeats());
        assert!(!TabKey::Reopen.repeats() && !TabKey::Select(1).repeats() && !TabKey::Last.repeats());
    }

    #[test]
    fn key_actions_follow_positions() {
        let mut t = Tabs::new();
        assert_eq!(TabKey::Select(1).action(&t), None, "no tabs");
        let ids: Vec<TabId> = (0..10).map(|i| t.add(&i.to_string(), Placement::End)).collect();
        assert_eq!(TabKey::Select(1).action(&t), Some(KeyAction::Activate(ids[0])));
        assert_eq!(TabKey::Select(8).action(&t), Some(KeyAction::Activate(ids[7])));
        assert_eq!(TabKey::Last.action(&t), Some(KeyAction::Activate(ids[9])), "Ctrl+9 is the 10th of 10");
        assert_eq!(TabKey::Select(0).action(&t), None);
        assert_eq!(TabKey::MoveLeft.action(&t), None, "first tab cannot move left");
        assert_eq!(TabKey::MoveRight.action(&t), Some(KeyAction::Step { id: ids[0], forward: true }));
        t.activate(ids[9]);
        assert_eq!(TabKey::MoveRight.action(&t), None, "last tab cannot move right");
        assert_eq!(TabKey::MoveLeft.action(&t), Some(KeyAction::Step { id: ids[9], forward: false }));
        assert_eq!(TabKey::Reopen.action(&t), Some(KeyAction::Reopen));
        for id in &ids[3..] {
            t.close(*id);
        }
        assert_eq!(TabKey::Select(5).action(&t), None, "Ctrl+5 with three tabs");
        assert_eq!(TabKey::Last.action(&t), Some(KeyAction::Activate(ids[2])));
    }

    #[test]
    fn key_moves_stay_inside_the_pinned_or_unpinned_group() {
        let mut t = Tabs::new();
        let ids: Vec<TabId> = (0..4).map(|i| t.add(&i.to_string(), Placement::End)).collect();
        t.set_pinned(ids[0], true);
        t.set_pinned(ids[1], true);
        // Pinned: 0, 1. Unpinned: 2, 3.
        t.activate(ids[1]);
        assert_eq!(TabKey::MoveRight.action(&t), None, "the last pinned tab cannot move among the others");
        assert_eq!(TabKey::MoveLeft.action(&t), Some(KeyAction::Step { id: ids[1], forward: false }));
        t.activate(ids[2]);
        assert_eq!(TabKey::MoveLeft.action(&t), None, "the first unpinned tab cannot move among the pinned ones");
        assert_eq!(TabKey::MoveRight.action(&t), Some(KeyAction::Step { id: ids[2], forward: true }));
        // Jumping by position counts pinned tabs like any other.
        assert_eq!(TabKey::Select(1).action(&t), Some(KeyAction::Activate(ids[0])));
    }

    #[test]
    fn tab_menu_stays_in_the_window() {
        let parts = |r: wry::Rect| {
            let (p, s) = (r.position.to_logical::<f64>(1.0), r.size.to_logical::<f64>(1.0));
            (p.x, p.y, s.width, s.height)
        };
        let size = |w, h| tao::dpi::LogicalSize::new(w, h);
        let row = |w, h, x, rows| parts(menu_rect(size(w, h), x, None, rows, TopRows::NORMAL));
        assert_eq!(row(1200.0, 800.0, 100.0, 2), (100.0, 36.0, 232.0, 74.0));
        assert_eq!(row(1200.0, 800.0, 100.0, 1), (100.0, 36.0, 232.0, 42.0));
        assert_eq!(row(1200.0, 800.0, 1190.0, 2), (960.0, 36.0, 232.0, 74.0), "pulled in from the right edge");
        assert_eq!(row(200.0, 800.0, 50.0, 2), (8.0, 36.0, 184.0, 74.0), "narrow window: 8px each side");
        assert_eq!(row(1200.0, 90.0, 0.0, 2), (0.0, 36.0, 232.0, 46.0), "short window");

        // The column's menus open where they were asked for.
        let at = |h, x, y, rows| parts(menu_rect(size(1200.0, h), x, Some(y), rows, TopRows::NORMAL));
        assert_eq!(at(800.0, 60.0, 300.0, 2), (60.0, 300.0, 232.0, 74.0));
        assert_eq!(at(800.0, 60.0, 780.0, 2), (60.0, 718.0, 232.0, 74.0), "moved up near the bottom");
        assert_eq!(at(800.0, 60.0, 65535.0, 6), (60.0, 590.0, 232.0, 202.0), "a y past the window");
        assert_eq!(at(150.0, 0.0, 100.0, 6), (0.0, 8.0, 232.0, 134.0), "taller than the window");
        assert_eq!(at(10.0, 0.0, 100.0, 1), (0.0, 1.0, 232.0, 1.0), "no room at all");
    }

    fn closed(url: &str, at: usize) -> ClosedTab {
        ClosedTab { url: url.to_owned(), title: String::new(), at, group: None, container: None }
    }

    #[test]
    fn the_closed_tabs_are_capped_in_all_as_well_as_by_entry() {
        let mut c = ClosedTabs::default();
        let many = |c: &mut ClosedTabs, name: &str| {
            let url = format!("https://{name}.test/");
            c.keep_together((0..crate::session::MAX_TABS).map(|at| closed(&url, at)));
        };
        for name in ["a", "b", "c", "d"] {
            many(&mut c, name);
        }
        assert_eq!(c.len(), 4, "four full entries are the cap, not over it");
        c.push("https://e.test/", 0);
        assert_eq!(urls(&c), ["https://e.test/", "https://d.test/", "https://c.test/", "https://b.test/"]);
        // An entry put back counts too: the oldest goes, here the one returned.
        let taken = c.take(key_of(&c, "https://b.test/")).expect("still there");
        many(&mut c, "f");
        c.put_back(taken);
        assert_eq!(urls(&c), ["https://f.test/", "https://e.test/", "https://d.test/", "https://c.test/"]);
    }

    #[test]
    fn closed_stack_forgets_a_deleted_container() {
        let work = ContainerId::new(2);
        let mut c = ClosedTabs::default();
        c.keep(ClosedTab { container: work, ..closed("https://a.test/", 0) });
        c.keep(closed("https://b.test/", 1));
        c.keep(ClosedTab { container: ContainerId::new(3), ..closed("https://c.test/", 2) });
        c.forget_container(work.unwrap());
        assert_eq!(c.len(), 2);
        assert_eq!(c.pop().and_then(|t| t.container), ContainerId::new(3), "it keeps its container");
        assert_eq!(c.pop(), Some(closed("https://b.test/", 1)));
    }

    #[test]
    fn closed_stack_is_lifo_capped_and_web_only() {
        let mut c = ClosedTabs::default();
        assert_eq!(popped(&mut c), None);
        c.push(crate::url::BLANK, 0);
        c.push("javascript:alert(1)", 0);
        c.push("file:///C:/x", 0);
        assert_eq!(c.len(), 0, "only http(s) pages are remembered");
        for i in 0..MAX_CLOSED + 5 {
            c.keep(closed(&format!("https://e.test/{i}"), i));
        }
        assert_eq!(c.len(), MAX_CLOSED);
        let last = MAX_CLOSED + 4;
        assert_eq!(popped(&mut c), Some((format!("https://e.test/{last}"), last)), "newest first");
        let mut n = 1;
        let mut oldest = None;
        while let Some(e) = popped(&mut c) {
            n += 1;
            oldest = Some(e);
        }
        assert_eq!(n, MAX_CLOSED);
        assert_eq!(oldest, Some(("https://e.test/5".to_string(), 5)), "the five oldest fell off");
    }

    #[test]
    fn closed_stack_remembers_the_settings_page_by_its_address_only() {
        let mut c = ClosedTabs::default();
        c.keep(closed(crate::url::SETTINGS_URL, 2));
        c.keep(closed("taser://settings/privacy", 1));
        c.keep(closed("taser://evil", 1));
        c.keep(closed("TASER://SETTINGS", 1));
        c.keep(closed("xb://ui/settings.html", 1));
        c.keep(closed("http://xb.ui/settings.html", 1));
        assert_eq!(c.len(), 1);
        assert_eq!(popped(&mut c), Some(("taser://settings".to_string(), 2)));
    }

    #[test]
    fn closed_stack_refuses_ui_and_over_long_urls() {
        use crate::url::MAX_URL_LEN;
        let mut c = ClosedTabs::default();
        c.keep(closed("https://xb.ui/", 0));
        c.keep(closed("https://xb.ui/js/core.js", 0));
        c.keep(closed("http://XB.UI./x", 0));
        assert_eq!(c.len(), 0, "never the UI origin");
        let at_cap = format!("https://e.test/{}", "a".repeat(MAX_URL_LEN - 15));
        assert_eq!(at_cap.len(), MAX_URL_LEN);
        c.keep(closed(&format!("{at_cap}a"), 1));
        assert_eq!(c.len(), 0, "one byte over the cap is refused");
        c.keep(closed(&crate::url::cap_url(&format!("{at_cap}{}", "b".repeat(50_000))), 1));
        assert_eq!(c.len(), 0, "a URL cut for display is refused too");
        c.push(&at_cap, 2);
        assert_eq!(popped(&mut c), Some((at_cap, 2)), "exactly at the cap, kept whole");
    }

    #[test]
    fn closed_stack_remembers_the_asked_address_of_a_window_still_loading() {
        let mut tabs = Tabs::new();
        let id = tabs.add("https://a.test/", Placement::End);
        tabs.get_mut(id).unwrap().hand_over(false);
        let mut c = ClosedTabs::default();
        c.remember(&tabs, id);
        assert_eq!(popped(&mut c), Some(("https://a.test/".to_string(), 0)));
    }

    #[test]
    fn closed_stack_forgets_a_deleted_address() {
        let mut c = ClosedTabs::default();
        c.keep(closed("https://a.test/page#part", 0));
        c.keep(closed("https://b.test/", 1));
        c.keep(closed("https://a.test/page", 2));
        c.forget("https://a.test/page");
        assert_eq!(c.len(), 1, "every tab at that address, fragment or not");
        assert_eq!(popped(&mut c), Some(("https://b.test/".to_string(), 1)));
    }

    /// The addresses of the stack, newest first.
    fn urls(c: &ClosedTabs) -> Vec<&str> {
        c.newest_first().map(|(_, e)| first(e).url.as_str()).collect()
    }

    fn key_of(c: &ClosedTabs, url: &str) -> ClosedKey {
        c.newest_first().find(|(_, e)| first(e).url == url).map(|(k, _)| k).expect("the test pushed it")
    }

    fn three() -> ClosedTabs {
        let mut c = ClosedTabs::default();
        c.push("https://a.test/", 0);
        c.push("https://b.test/", 1);
        c.push("https://c.test/", 2);
        c
    }

    /// The addresses of the newest entry's tabs, in order.
    fn newest(c: &ClosedTabs) -> Vec<&str> {
        match c.newest_first().next() {
            Some((_, Closed::Tabs { first, more })) => {
                std::iter::once(first).chain(more).map(|t| t.url.as_str()).collect()
            }
            Some((_, Closed::Window(saved))) => saved.tabs.iter().map(|t| t.url.as_str()).collect(),
            None => Vec::new(),
        }
    }

    /// The first tab of an entry of closed tabs.
    fn first(entry: &Closed) -> &ClosedTab {
        match entry {
            Closed::Tabs { first, .. } => first,
            Closed::Window(saved) => panic!("a window: {saved:?}"),
        }
    }

    /// The newest entry's window.
    fn window(c: &ClosedTabs) -> &SavedWindow {
        match c.newest_first().next() {
            Some((_, Closed::Window(saved))) => saved,
            other => panic!("not a window: {other:?}"),
        }
    }

    /// A window of `urls`, each tab's id its position, showing tab `active`.
    fn window_of(urls: &[&str], active: TabId) -> Tabs {
        let mut tabs = Tabs::default();
        for (id, url) in (0..).zip(urls) {
            tabs.insert(id, url, Placement::End);
        }
        tabs.activate(active);
        tabs
    }

    #[test]
    fn a_closed_window_is_one_entry_with_its_tabs_as_they_were() {
        let mut tabs = window_of(&["https://a.test/", "about:blank", "https://b.test/", "https://c.test/"], 2);
        tabs.set_pinned(0, true);
        let work = ContainerId::new(2);
        for id in [2, 3] {
            let group = tabs.get_mut(id).expect("just inserted");
            group.container = work;
        }
        tabs.restore_group(GroupId(1), Default::default(), Default::default(), true, &[3]);
        tabs.get_mut(0).expect("just inserted").title = "x".repeat(2000);
        let placement = WindowState { x: 10, y: 20, width: 800, height: 600, maximized: true };
        let mut c = ClosedTabs::default();
        c.remember_window(&tabs, placement);
        assert_eq!(c.len(), 1);
        let entry = c.newest_first().next().expect("just remembered").1;
        assert_eq!(entry.count(), 3, "the blank tab has nothing to bring back");
        assert_eq!(entry.face().url, "https://b.test/", "named after the shown tab");
        assert_eq!(entry.face().container, work);
        let saved = window(&c);
        assert_eq!(saved.window, placement);
        assert_eq!(newest(&c), ["https://a.test/", "https://b.test/", "https://c.test/"]);
        assert_eq!(saved.active, 1);
        assert!(saved.tabs[0].pinned);
        assert!(saved.tabs[0].title.chars().count() < 2000, "cut as history titles are");
        assert_eq!(saved.tabs.iter().map(|t| t.group).collect::<Vec<_>>(), [None, None, Some(0)]);
        assert!(saved.groups[0].collapsed);
        assert_eq!(saved.tabs.iter().map(|t| t.container).collect::<Vec<_>>(), [None, Some(2), Some(2)]);
    }

    #[test]
    fn a_closed_window_keeps_its_workspaces_and_forgets_in_all_of_them() {
        let (mut tabs, mut ids) = (Tabs::default(), crate::tabs::TabIds::default());
        let [_, b] = ["https://a.test/", "https://b.test/"].map(|url| tabs.insert(ids.next(), url, Placement::End));
        let second = tabs.add_space(&mut ids).expect("room");
        assert!(tabs.send_to_space(b, second));
        let mut c = ClosedTabs::default();
        c.remember_window(&tabs, WindowState::default());
        assert_eq!(c.newest_first().next().expect("just remembered").1.count(), 2, "of both workspaces");
        c.forget("https://a.test/");
        let entry = c.newest_first().next().expect("the other workspace has a tab").1;
        assert_eq!((entry.count(), entry.face().url), (1, "https://b.test/"));
        c.forget("https://b.test/");
        assert_eq!(c.len(), 0);
    }

    #[test]
    fn a_window_with_nothing_to_bring_back_is_not_remembered() {
        let mut c = ClosedTabs::default();
        c.remember_window(&window_of(&["about:blank"], 0), WindowState::default());
        c.remember_window(&Tabs::default(), WindowState::default());
        assert_eq!(c.len(), 0);
    }

    #[test]
    fn forgetting_keeps_a_closed_windows_shown_tab_and_drops_an_emptied_window() {
        let urls = ["https://a.test/", "https://b.test/", "https://c.test/", "https://d.test/"];
        let mut c = ClosedTabs::default();
        c.remember_window(&window_of(&urls, 2), WindowState::default());
        c.forget("https://a.test/");
        assert_eq!(window(&c).active, 1, "still c");
        assert_eq!(c.newest_first().next().expect("kept").1.face().url, "https://c.test/");
        c.forget("https://c.test/");
        assert_eq!(c.newest_first().next().expect("kept").1.face().url, "https://d.test/", "the next one");
        c.forget("https://d.test/");
        assert_eq!(c.newest_first().next().expect("kept").1.face().url, "https://b.test/", "the last one left");
        c.forget("https://b.test/");
        assert_eq!(c.len(), 0);

        let work = ContainerId::new(2).expect("in range");
        let mut tabs = window_of(&["https://a.test/", "https://b.test/"], 0);
        tabs.get_mut(0).expect("just inserted").container = Some(work);
        c.remember_window(&tabs, WindowState::default());
        c.forget_container(work);
        assert_eq!(newest(&c), ["https://b.test/"], "never back outside its container");
    }

    #[test]
    fn tabs_closed_together_are_one_entry_in_strip_order() {
        let mut tabs = Tabs::new();
        let ids: Vec<TabId> = ["https://a.test/", "about:blank", "https://c.test/", "https://d.test/"]
            .iter()
            .map(|url| tabs.add(url, Placement::End))
            .collect();
        let mut c = ClosedTabs::default();
        c.push("https://old.test/", 0);
        c.remember_together(&tabs, &[ids[3], ids[1], ids[0]]);
        assert_eq!(c.len(), 2);
        // A blank tab has nothing to bring back.
        assert_eq!(newest(&c), ["https://a.test/", "https://d.test/"]);
        let (_, entry) = c.newest_first().next().expect("just kept");
        assert_eq!((entry.count(), first(entry).at), (2, 0));
        // Nothing to keep makes no entry.
        c.remember_together(&tabs, &[ids[1]]);
        c.remember_together(&tabs, &[]);
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn an_entry_of_several_tabs_is_bounded_and_counts_once() {
        let mut c = ClosedTabs::default();
        let many = |n: usize| (0..n).map(|i| closed(&format!("https://e.test/{i}"), i));
        c.keep_together(many(crate::session::MAX_TABS + 3));
        assert_eq!(c.newest_first().next().map(|(_, e)| e.count()), Some(crate::session::MAX_TABS));
        for _ in 0..MAX_CLOSED {
            c.keep_together(many(2));
        }
        assert_eq!(c.len(), MAX_CLOSED, "the oldest entry went, whole");
        assert!(c.newest_first().all(|(_, e)| e.count() == 2));
    }

    #[test]
    fn forgetting_takes_its_tabs_out_of_an_entry_and_drops_an_emptied_one() {
        let work = ContainerId::new(2);
        let mut c = ClosedTabs::default();
        c.keep_together([
            ClosedTab { container: work, ..closed("https://a.test/", 0) },
            closed("https://b.test/", 1),
            closed("https://c.test/#x", 2),
        ]);
        c.keep_together([ClosedTab { container: work, ..closed("https://d.test/", 0) }]);
        c.forget_container(work.expect("in range"));
        assert_eq!(c.len(), 1);
        assert_eq!(newest(&c), ["https://b.test/", "https://c.test/#x"]);
        c.forget("https://c.test/");
        assert_eq!(newest(&c), ["https://b.test/"]);
        c.forget("https://b.test/");
        assert_eq!(c.len(), 0);
    }

    #[test]
    fn closed_stack_lists_newest_first_and_gives_the_entry_asked_for() {
        let mut c = three();
        assert_eq!(urls(&c), ["https://c.test/", "https://b.test/", "https://a.test/"]);
        let b = key_of(&c, "https://b.test/");
        let taken = c.take(b).expect("still there");
        assert_eq!((first(&taken.entry).url.as_str(), first(&taken.entry).at), ("https://b.test/", 1));
        assert_eq!(urls(&c), ["https://c.test/", "https://a.test/"]);
        assert!(c.take(b).is_none(), "gone");
    }

    #[test]
    fn a_closed_tab_is_named_by_its_key_not_by_its_place() {
        let mut c = three();
        let a = key_of(&c, "https://a.test/");
        // Another window closes a tab, and Ctrl+Shift+T takes one back.
        c.push("https://d.test/", 3);
        c.pop();
        c.pop();
        c.push("https://e.test/", 2);
        assert_eq!(c.take(a).map(|t| first(&t.entry).url.clone()), Some("https://a.test/".to_string()));
        // The same address closed again is another entry.
        c.push("https://a.test/", 0);
        assert!(c.take(a).is_none());
    }

    #[test]
    fn a_closed_tab_that_did_not_open_goes_back_to_its_place() {
        let mut c = three();
        let b = key_of(&c, "https://b.test/");
        let taken = c.take(b).expect("still there");
        c.put_back(taken);
        assert_eq!(urls(&c), ["https://c.test/", "https://b.test/", "https://a.test/"]);
        assert_eq!(key_of(&c, "https://b.test/"), b, "the row on screen still names it");
    }

    #[test]
    fn closed_stack_stays_capped_when_an_entry_goes_back() {
        let mut c = ClosedTabs::default();
        for i in 0..MAX_CLOSED {
            c.push(&format!("https://e.test/{i}"), i);
        }
        let oldest = key_of(&c, "https://e.test/0");
        let taken = c.take(oldest).expect("still there");
        c.push("https://e.test/new", 0);
        c.put_back(taken);
        assert_eq!(c.len(), MAX_CLOSED);
        assert!(c.take(oldest).is_none(), "it is the oldest, so it is the one over the cap");
    }

    #[test]
    fn a_closed_tab_keeps_its_title_cut_as_history_titles_are() {
        let mut c = ClosedTabs::default();
        let title = format!("A\u{7}\n{}", "ş".repeat(600));
        c.keep(ClosedTab { url: "https://a.test/".into(), title, at: 0, group: None, container: None });
        let kept = c.pop().expect("kept").title;
        assert_eq!(kept.chars().count(), crate::history::MAX_TITLE);
        assert!(kept.starts_with("Aş"), "{kept}");

        let mut tabs = Tabs::new();
        let id = tabs.add("https://b.test/", Placement::End);
        tabs.get_mut(id).expect("just added").title = "The page's title".into();
        c.remember(&tabs, id);
        assert_eq!(c.pop().expect("remembered").title, "The page's title");
    }

    #[test]
    fn a_closed_tab_keeps_a_title_only_of_its_own_address() {
        /// The title kept for a tab titled "A page" that shows
        /// https://a.test/, once `change` is done to it.
        fn kept(change: fn(&mut Tab)) -> String {
            let mut tabs = Tabs::new();
            let id = tabs.add("https://a.test/", Placement::End);
            let tab = tabs.get_mut(id).expect("just added");
            tab.title = "A page".into();
            tab.page_url = tab.url.clone();
            change(tab);
            let mut closed = ClosedTabs::default();
            closed.remember(&tabs, id);
            closed.pop().expect("remembered").title
        }
        assert_eq!(kept(|_| {}), "A page", "the page is in");
        // The next page is in, its title is not.
        assert_eq!(kept(|t| t.title_stale = true), "");
        // Typed, and the page shown is still the old one.
        assert_eq!(kept(|t| t.set_url("https://b.test/".into())), "");
        // A restored tab nobody has shown, and the settings tab.
        assert_eq!(kept(|t| t.page_url.clear()), "A page");
        // Typed before the tab had a page: the title is the blank page's.
        assert_eq!(
            kept(|t| {
                t.page_url.clear();
                t.loading = true;
            }),
            ""
        );
        // A window a page handed over, its address not loaded yet: what is in
        // the tab is a blank page, titled by whoever opened it.
        assert_eq!(
            kept(|t| {
                t.page_url.clear();
                t.hand_over(false);
                t.title = "A page".into();
            }),
            ""
        );
    }
}
