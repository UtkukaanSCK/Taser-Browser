//! Tab strip features beyond open/close/switch: reorder (drag and keys),
//! reopen closed tabs, jump to a tab by position, mute, pin, and the tab's
//! context menu.
//!
//! Both vocabularies here are closed sets nested into the ones in
//! `commands`: `StripCmd` comes from the trusted UI (bounds-checked numbers
//! only), `TabKey` from a native key event (no data at all).

use crate::app::{App, NewWindow, UI_HEIGHT};
use crate::commands::{Mods, vk};
use crate::containers::ContainerId;
use crate::native;
use crate::overlay::{self, Mode};
use crate::tab_groups::MenuGroups;
use crate::tabs::{GroupId, Placement, TabId, Tabs};
use crate::url::is_tab_url;
use std::collections::VecDeque;

/// How many closed tabs Ctrl+Shift+T can bring back.
pub const MAX_CLOSED: usize = 25;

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
    /// `tab-window:<id>`: "Move to new window" in the tab's context menu.
    MoveToWindow(TabId),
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
            "tab-window" => Some(Self::MoveToWindow(arg.parse().ok()?)),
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
    tab: ClosedTab,
}

/// Recently closed tabs.
#[derive(Debug, Default)]
pub struct ClosedTabs {
    /// Newest last.
    tabs: VecDeque<(ClosedKey, ClosedTab)>,
    /// The last key given out.
    last_key: u64,
    /// The next reopen is refused, as when WebView2 cannot make the webview.
    #[cfg(feature = "selftest")]
    pub refuse_next: bool,
}

impl ClosedTabs {
    /// Remembers a closed tab. Only http(s) pages and the settings page: a
    /// blank tab has nothing to bring back, and nothing else is ever loaded in
    /// a content tab. Never the UI's own origin, and never a URL over
    /// `MAX_URL_LEN` (refused, not cut: a cut URL would reopen some other
    /// address).
    pub fn keep(&mut self, mut tab: ClosedTab) {
        let url = tab.url.as_str();
        if url != crate::url::SETTINGS_URL && (!is_tab_url(url) || crate::ui::is_ui_url(url)) {
            return;
        }
        tab.title = crate::history::clean_title(&tab.title);
        if self.tabs.len() == MAX_CLOSED {
            self.tabs.pop_front();
        }
        self.last_key += 1;
        self.tabs.push_back((ClosedKey(self.last_key), tab));
    }

    /// `keep` for a tab of no group and no container.
    #[cfg(any(test, feature = "selftest"))]
    pub fn push(&mut self, url: &str, at: usize) {
        self.keep(ClosedTab { url: url.to_string(), title: String::new(), at, group: None, container: None });
    }

    /// Remembers tab `id` of `tabs`, which is about to close.
    pub fn remember(&mut self, tabs: &Tabs, id: TabId) {
        if let (Some(t), Some(i)) = (tabs.get(id), tabs.index_of(id)) {
            let url = t.address().to_owned();
            let title = t.own_title().to_owned();
            self.keep(ClosedTab { url, title, at: i, group: t.group(), container: t.container });
        }
    }

    /// The entries, newest first.
    pub fn newest_first(&self) -> impl Iterator<Item = (ClosedKey, &ClosedTab)> {
        self.tabs.iter().rev().map(|(key, tab)| (*key, tab))
    }

    /// Takes the entry `key` names off the stack; None once it has left it.
    pub fn take(&mut self, key: ClosedKey) -> Option<Taken> {
        let index = self.tabs.iter().position(|(k, _)| *k == key)?;
        let (key, tab) = self.tabs.remove(index)?;
        Some(Taken { key, index, tab })
    }

    /// Returns an entry that did not open to the place it was taken from.
    pub fn put_back(&mut self, taken: Taken) {
        let Taken { key, index, tab } = taken;
        self.tabs.insert(index.min(self.tabs.len()), (key, tab));
        if self.tabs.len() > MAX_CLOSED {
            self.tabs.pop_front();
        }
    }

    #[cfg(any(test, feature = "selftest"))]
    pub fn pop(&mut self) -> Option<ClosedTab> {
        self.tabs.pop_back().map(|(_, tab)| tab)
    }

    /// Forgets the closed tabs of a deleted container: they cannot come back
    /// in it, and must not come back outside it.
    pub fn forget_container(&mut self, container: ContainerId) {
        self.tabs.retain(|(_, t)| t.container != Some(container));
    }

    /// Forgets every closed tab (history deleted or browsing data cleared).
    pub fn clear(&mut self) {
        self.tabs.clear();
    }

    /// Forgets the closed tabs at `url` (compared as history stores it:
    /// without `#fragment` or credentials), as that address left history.
    pub fn forget(&mut self, url: &str) {
        let url = crate::history::normalize(url);
        self.tabs.retain(|(_, t)| crate::history::normalize(&t.url) != url);
    }

    #[cfg(any(test, feature = "selftest"))]
    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    /// The address Ctrl+Shift+T would reopen next.
    #[cfg(feature = "selftest")]
    pub fn newest(&self) -> Option<&str> {
        self.tabs.back().map(|(_, t)| t.url.as_str())
    }
}

/// The tab context menu: its width, row height and padding (overlay.html).
/// The padding is the 4 px above and below the rows and the overlay's 1 px
/// border at the top and the bottom.
const MENU_W: f64 = 232.0;
const MENU_ROW_H: f64 = 32.0;
const MENU_PAD: f64 = 10.0;
const MENU_EDGE: f64 = 8.0;
/// The tab row's height: its menus open just under it, over the toolbar.
const TAB_ROW_H: f64 = 36.0;

/// A menu of `rows` rows at `x`, kept inside the window. With `y` (the tab
/// column) it opens there, moved up as far as it takes to fit; without, it
/// opens under the tab row.
fn menu_rect(size: tao::dpi::LogicalSize<f64>, x: f64, y: Option<f64>, rows: usize) -> wry::Rect {
    let w = MENU_W.min((size.width - 2.0 * MENU_EDGE).max(1.0));
    let x = x.min(size.width - w - MENU_EDGE).max(0.0);
    let full = rows as f64 * MENU_ROW_H + MENU_PAD;
    let (y, h) = match y {
        Some(y) => {
            let h = full.min((size.height - 2.0 * MENU_EDGE).max(1.0));
            (y.min(size.height - h - MENU_EDGE).max(0.0), h)
        }
        None => {
            let y = TAB_ROW_H.min(UI_HEIGHT);
            (y, full.min((size.height - y - MENU_EDGE).max(1.0)))
        }
    };
    overlay::rect(x, y, w, h)
}

/// The current window's rectangle for a tab's or a group's menu of `rows`
/// rows asked for at `at`. Without a tab column the UI's `y` is not used.
pub(crate) fn menu_bounds(app: &App, at: MenuAt, rows: usize) -> wry::Rect {
    let y = at.y.filter(|_| app.side() > 0.0).map(f64::from);
    menu_rect(overlay::win_size(app), f64::from(at.x), y, rows)
}

/// What the tab context menu draws (`xbm.tab`): whether the tab is pinned or
/// muted (the wording of an item), whether "Mute tab" is offered (not for a
/// tab that has no page yet: a restored one nobody has shown), and whether
/// "Move to new window" is offered (not for a window's only tab, nor at
/// `MAX_WINDOWS` windows).
#[derive(serde::Serialize)]
struct MenuView {
    id: TabId,
    pinned: bool,
    muted: bool,
    mutable: bool,
    movable: bool,
    /// The tab group items.
    groups: MenuGroups,
}

/// Opens tab `id`'s context menu: pin or unpin, mute or unmute, the tab
/// group items (none for a pinned tab), move to a new window (not for a
/// window's only tab), and close (not for a pinned tab, which is unpinned
/// first). Asked again while up, it is drawn
/// again, so a right click and the key that follows it cannot toggle it shut.
fn open_menu(app: &mut App, id: TabId, at: MenuAt) {
    let Some((pinned, muted)) = app.win().tabs.get(id).map(|t| (t.pinned(), t.muted)) else { return };
    let mutable = app.page_view(id).is_some();
    // (A private tab is not moved out: the new window would be a normal one, and
    // a page does not change profile, #29.)
    let movable = app.win().tabs.len() > 1 && app.can_open_window() && !app.win().private;
    crate::popup::close(app, false);
    overlay::hand_over_from_strip(app, None);
    if app.win().fullscreen.on() {
        crate::page_tools::leave_fullscreen(app);
    }
    let groups = MenuGroups::of(&app.win().tabs, id);
    let rows = 1 + usize::from(mutable) + usize::from(movable) + usize::from(!pinned) + groups.rows();
    let bounds = menu_bounds(app, at, rows);
    let view = MenuView { id, pinned, muted, mutable, movable, groups };
    let json = serde_json::to_string(&view).unwrap_or_else(|_| "null".into());
    app.win_mut().overlay.menu_tab = Some(id);
    overlay::show(app, Mode::TabMenu, format!("xbm.tab({json})"), bounds);
}

/// Gives the keyboard back to tab `id` in the strip, after its context
/// menu closed. False when there is no such tab or the strip is hidden.
pub fn focus_tab(app: &App, id: TabId) -> bool {
    if app.win().tabs.get(id).is_none() || app.win().fullscreen.on() {
        return false;
    }
    let _ = app.win().ui.focus();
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
        StripCmd::MoveToWindow(id) => {
            // A tab of another window (a forged number) is refused, menu and all.
            if app.win().overlay.mode != Mode::TabMenu || app.win().tabs.get(id).is_none() {
                return;
            }
            app.win_mut().overlay.menu_tab = None;
            overlay::close(app);
            if app.win().private {
                return app.focus_after_switch();
            }
            // Refused: the window's only tab. The window itself is made after this
            // event, and the tab moves into it there.
            // (The menu offers it only below `MAX_WINDOWS` windows; a forged
            // command at the limit is refused here, and logged as Ctrl+N is.)
            if app.win().tabs.len() > 1 && !app.request_window(NewWindow { tab: Some(id), ..NewWindow::default() }) {
                log!("no new window for the tab: {} are open", crate::win::MAX_WINDOWS);
            }
            app.focus_after_switch();
        }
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

/// Brings closed tab `key` back: where it was, in its container, and into its
/// group if that is still there. Ctrl+Shift+T and the history list's "Recently
/// closed" rows both come here; neither calls it in a private window. False
/// when the entry has left the stack, its container is gone (the entry is
/// dropped then), or the tab could not be opened (the entry then keeps its
/// place, for the next try).
pub fn reopen(app: &mut App, key: ClosedKey) -> bool {
    let Some(taken) = app.closed.take(key) else { return false };
    let (at, group, container) = (taken.tab.at, taken.tab.group, taken.tab.container);
    // Never opened outside its container, which would sign the request with
    // another account (`session` leaves such a tab out too). Deleting a
    // container drops its entries (`forget_container`); this backs that up.
    if container.is_some_and(|c| app.containers.get(c).is_none()) {
        return false;
    }
    // (The self-test cannot make WebView2 refuse a webview, so it says here
    // that the next one is refused.)
    #[cfg(feature = "selftest")]
    let refused = std::mem::take(&mut app.closed.refuse_next);
    #[cfg(not(feature = "selftest"))]
    let refused = false;
    // The settings tab comes back where it was, unless the window has one by
    // now (a window has only one, and it stays where it is).
    let id = if taken.tab.url == crate::url::SETTINGS_URL {
        let had = app.win().tabs.settings_tab().is_some();
        if !refused {
            crate::settings::open_at(app, None, Placement::At(at));
        }
        let Some(tab) = app.win().tabs.settings_tab() else {
            app.closed.put_back(taken);
            return false;
        };
        (!had).then_some(tab)
    } else {
        let opened = if refused {
            None
        } else {
            app.open_tab_contained(&taken.tab.url, Placement::At(at), true, container)
                .inspect_err(|e| log!("cannot reopen a closed tab: {e}"))
                .ok()
        };
        let Some(id) = opened else {
            app.closed.put_back(taken);
            return false;
        };
        if let Some(v) = app.view(id) {
            let _ = v.focus();
        }
        Some(id)
    };
    if let (Some(id), Some(group)) = (id, group)
        && app.win_mut().tabs.rejoin_group(id, group, at)
    {
        app.mark_dirty();
    }
    true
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
        let row = |w, h, x, rows| parts(menu_rect(size(w, h), x, None, rows));
        assert_eq!(row(1200.0, 800.0, 100.0, 2), (100.0, 36.0, 232.0, 74.0));
        assert_eq!(row(1200.0, 800.0, 100.0, 1), (100.0, 36.0, 232.0, 42.0));
        assert_eq!(row(1200.0, 800.0, 1190.0, 2), (960.0, 36.0, 232.0, 74.0), "pulled in from the right edge");
        assert_eq!(row(200.0, 800.0, 50.0, 2), (8.0, 36.0, 184.0, 74.0), "narrow window: 8px each side");
        assert_eq!(row(1200.0, 90.0, 0.0, 2), (0.0, 36.0, 232.0, 46.0), "short window");

        // The column's menus open where they were asked for.
        let at = |h, x, y, rows| parts(menu_rect(size(1200.0, h), x, Some(y), rows));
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
        c.newest_first().map(|(_, t)| t.url.as_str()).collect()
    }

    fn key_of(c: &ClosedTabs, url: &str) -> ClosedKey {
        c.newest_first().find(|(_, t)| t.url == url).map(|(k, _)| k).expect("the test pushed it")
    }

    fn three() -> ClosedTabs {
        let mut c = ClosedTabs::default();
        c.push("https://a.test/", 0);
        c.push("https://b.test/", 1);
        c.push("https://c.test/", 2);
        c
    }

    #[test]
    fn closed_stack_lists_newest_first_and_gives_the_entry_asked_for() {
        let mut c = three();
        assert_eq!(urls(&c), ["https://c.test/", "https://b.test/", "https://a.test/"]);
        let b = key_of(&c, "https://b.test/");
        let taken = c.take(b).expect("still there");
        assert_eq!((taken.tab.url.as_str(), taken.tab.at), ("https://b.test/", 1));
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
        assert_eq!(c.take(a).map(|t| t.tab.url), Some("https://a.test/".to_string()));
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
