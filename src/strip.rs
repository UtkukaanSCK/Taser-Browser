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
use crate::tabs::{Placement, TabId, Tabs};
use crate::url::is_tab_url;
use std::collections::VecDeque;

/// How many closed tabs Ctrl+Shift+T can bring back.
pub const MAX_CLOSED: usize = 25;

/// UI commands of the strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StripCmd {
    /// `move:<id>:<index>`: the user dropped tab `id` at strip position `to`.
    Move { id: TabId, to: usize },
    /// `mute:<id>`: the speaker button of a tab.
    ToggleMute(TabId),
    /// `pin:<id>`: pins tab `id`, or unpins it (its context menu).
    TogglePin(TabId),
    /// `tab-menu:<id>:<x>`: right click, Shift+F10 or the Menu key on tab
    /// `id`; the menu opens at strip position `x` (CSS px).
    Menu { id: TabId, x: u16 },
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
                let (id, to) = arg.split_once(':')?;
                Some(Self::Move { id: id.parse().ok()?, to: to.parse::<u16>().ok()?.into() })
            }
            "mute" => Some(Self::ToggleMute(arg.parse().ok()?)),
            "pin" => Some(Self::TogglePin(arg.parse().ok()?)),
            "tab-menu" => {
                let (id, x) = arg.split_once(':')?;
                Some(Self::Menu { id: id.parse().ok()?, x: x.parse().ok()? })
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
    Move { id: TabId, to: usize },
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
    /// stay in the tab's group: pinned tabs among themselves, the others
    /// after them.
    pub fn action(self, tabs: &Tabs) -> Option<KeyAction> {
        let active = tabs.active()?;
        let at = tabs.index_of(active)?;
        let group = tabs.group(at);
        Some(match self {
            Self::Reopen => KeyAction::Reopen,
            Self::Select(n) => KeyAction::Activate(tabs.nth(usize::from(n).checked_sub(1)?)?),
            Self::Last => KeyAction::Activate(tabs.nth(tabs.len().checked_sub(1)?)?),
            Self::MoveLeft => {
                let to = at.checked_sub(1).filter(|to| group.contains(to))?;
                KeyAction::Move { id: active, to }
            }
            Self::MoveRight => {
                let to = Some(at + 1).filter(|to| group.contains(to))?;
                KeyAction::Move { id: active, to }
            }
        })
    }
}

/// A closed tab, as reopening it needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedTab {
    pub url: String,
    /// Its strip position.
    pub at: usize,
    /// It comes back in the same container.
    pub container: Option<ContainerId>,
}

/// Recently closed tabs, newest last.
#[derive(Debug, Default)]
pub struct ClosedTabs(VecDeque<ClosedTab>);

impl ClosedTabs {
    /// Remembers a closed tab. Only http(s) pages and the settings page: a
    /// blank tab has nothing to bring back, and nothing else is ever loaded in
    /// a content tab. Never the UI's own origin, and never a URL over
    /// `MAX_URL_LEN` (refused, not cut: a cut URL would reopen some other
    /// address).
    pub fn push(&mut self, tab: ClosedTab) {
        let url = tab.url.as_str();
        if url != crate::url::SETTINGS_URL && (!is_tab_url(url) || crate::ui::is_ui_url(url)) {
            return;
        }
        if self.0.len() == MAX_CLOSED {
            self.0.pop_front();
        }
        self.0.push_back(tab);
    }

    /// Remembers tab `id` of `tabs`, which is about to close.
    pub fn remember(&mut self, tabs: &Tabs, id: TabId) {
        if let (Some(t), Some(i)) = (tabs.get(id), tabs.index_of(id)) {
            self.push(ClosedTab { url: t.address().to_owned(), at: i, container: t.container });
        }
    }

    pub fn pop(&mut self) -> Option<ClosedTab> {
        self.0.pop_back()
    }

    /// Forgets the closed tabs of a deleted container: they cannot come back
    /// in it, and must not come back outside it.
    pub fn forget_container(&mut self, container: ContainerId) {
        self.0.retain(|t| t.container != Some(container));
    }

    /// Forgets every closed tab (history deleted or browsing data cleared).
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Forgets the closed tabs at `url` (compared as history stores it:
    /// without `#fragment` or credentials), as that address left history.
    pub fn forget(&mut self, url: &str) {
        let url = crate::history::normalize(url);
        self.0.retain(|t| crate::history::normalize(&t.url) != url);
    }

    #[cfg(any(test, feature = "selftest"))]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// The address Ctrl+Shift+T would reopen next.
    #[cfg(feature = "selftest")]
    pub fn newest(&self) -> Option<&str> {
        self.0.back().map(|t| t.url.as_str())
    }
}

/// The tab context menu: its width, row height and padding (overlay.html).
const MENU_W: f64 = 232.0;
const MENU_ROW_H: f64 = 32.0;
const MENU_PAD: f64 = 8.0;
const MENU_EDGE: f64 = 8.0;
/// The tab row's height: the menu opens just under it, over the toolbar.
const TAB_ROW_H: f64 = 36.0;

/// The tab context menu at strip position `x`, kept inside the window.
fn menu_rect(size: tao::dpi::LogicalSize<f64>, x: f64, rows: usize) -> wry::Rect {
    let w = MENU_W.min((size.width - 2.0 * MENU_EDGE).max(1.0));
    let x = x.min(size.width - w - MENU_EDGE).max(0.0);
    let y = TAB_ROW_H.min(UI_HEIGHT);
    let h = (rows as f64 * MENU_ROW_H + MENU_PAD).min((size.height - y - MENU_EDGE).max(1.0));
    overlay::rect(x, y, w, h)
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
}

/// Opens tab `id`'s context menu: pin or unpin, mute or unmute, move to a new
/// window (not for a window's only tab), and close (not for a pinned tab,
/// which is unpinned first). Asked again while up, it is drawn
/// again, so a right click and the key that follows it cannot toggle it shut.
fn open_menu(app: &mut App, id: TabId, x: u16) {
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
    let rows = 1 + usize::from(mutable) + usize::from(movable) + usize::from(!pinned);
    let bounds = menu_rect(overlay::win_size(app), f64::from(x), rows);
    let json =
        serde_json::to_string(&MenuView { id, pinned, muted, mutable, movable }).unwrap_or_else(|_| "null".into());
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
        StripCmd::Move { id, to } => {
            app.win_mut().tabs.move_to(id, to);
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
        StripCmd::Menu { id, x } => open_menu(app, id, x),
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
        Some(KeyAction::Move { id, to }) => on_command(app, StripCmd::Move { id, to }),
        // The stack is the normal windows': a private window neither feeds it
        // nor draws from it (it would open a normal page in private, or show a
        // private window what the others closed).
        Some(KeyAction::Reopen) if app.win().private => {}
        Some(KeyAction::Reopen) => {
            let Some(closed) = app.closed.pop() else { return };
            // The settings tab comes back where it was, unless the window has
            // one by now (a window has only one).
            if closed.url == crate::url::SETTINGS_URL {
                return crate::settings::open_at(app, None, Placement::At(closed.at));
            }
            match app.open_tab_contained(&closed.url, Placement::At(closed.at), true, closed.container) {
                Ok(id) => {
                    if let Some(v) = app.view(id) {
                        let _ = v.focus();
                    }
                }
                // Keep it for the next try rather than losing it.
                Err(_) => app.closed.push(closed),
            }
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false };
    const CTRL_SHIFT: Mods = Mods { ctrl: true, shift: true, alt: false };
    const ALTGR: Mods = Mods { ctrl: true, shift: false, alt: true };
    const SHIFT: Mods = Mods { ctrl: false, shift: true, alt: false };

    #[test]
    fn parses_strip_commands() {
        assert_eq!(StripCmd::parse("move", "3:0"), Some(StripCmd::Move { id: 3, to: 0 }));
        assert_eq!(StripCmd::parse("move", "3:65535"), Some(StripCmd::Move { id: 3, to: 65535 }));
        assert_eq!(StripCmd::parse("mute", "12"), Some(StripCmd::ToggleMute(12)));
        assert_eq!(StripCmd::parse("pin", "12"), Some(StripCmd::TogglePin(12)));
        assert_eq!(StripCmd::parse("tab-menu", "12:0"), Some(StripCmd::Menu { id: 12, x: 0 }));
        assert_eq!(StripCmd::parse("tab-menu", "12:65535"), Some(StripCmd::Menu { id: 12, x: 65535 }));
        assert_eq!(StripCmd::parse("tab-close", "12"), Some(StripCmd::Close(12)));
        assert_eq!(StripCmd::parse("tab-window", "12"), Some(StripCmd::MoveToWindow(12)));
        for (name, arg) in [
            ("move", ""),
            ("move", "3"),
            ("move", "3:"),
            ("move", ":1"),
            ("move", "3:-1"),
            ("move", "3:65536"),
            ("move", "3:1:2"),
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
            ("tab-menu", "1:2:3"),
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
        assert_eq!(TabKey::MoveRight.action(&t), Some(KeyAction::Move { id: ids[0], to: 1 }));
        t.activate(ids[9]);
        assert_eq!(TabKey::MoveRight.action(&t), None, "last tab cannot move right");
        assert_eq!(TabKey::MoveLeft.action(&t), Some(KeyAction::Move { id: ids[9], to: 8 }));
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
        assert_eq!(TabKey::MoveLeft.action(&t), Some(KeyAction::Move { id: ids[1], to: 0 }));
        t.activate(ids[2]);
        assert_eq!(TabKey::MoveLeft.action(&t), None, "the first unpinned tab cannot move among the pinned ones");
        assert_eq!(TabKey::MoveRight.action(&t), Some(KeyAction::Move { id: ids[2], to: 3 }));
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
        assert_eq!(parts(menu_rect(size(1200.0, 800.0), 100.0, 2)), (100.0, 36.0, 232.0, 72.0));
        assert_eq!(parts(menu_rect(size(1200.0, 800.0), 100.0, 1)), (100.0, 36.0, 232.0, 40.0));
        assert_eq!(
            parts(menu_rect(size(1200.0, 800.0), 1190.0, 2)),
            (960.0, 36.0, 232.0, 72.0),
            "pulled in from the right edge"
        );
        assert_eq!(
            parts(menu_rect(size(200.0, 800.0), 50.0, 2)),
            (8.0, 36.0, 184.0, 72.0),
            "narrow window: 8px each side"
        );
        assert_eq!(parts(menu_rect(size(1200.0, 90.0), 0.0, 2)), (0.0, 36.0, 232.0, 46.0), "short window");
    }

    fn closed(url: &str, at: usize) -> ClosedTab {
        ClosedTab { url: url.to_owned(), at, container: None }
    }

    #[test]
    fn closed_stack_forgets_a_deleted_container() {
        let work = ContainerId::new(2);
        let mut c = ClosedTabs::default();
        c.push(ClosedTab { container: work, ..closed("https://a.test/", 0) });
        c.push(closed("https://b.test/", 1));
        c.push(ClosedTab { container: ContainerId::new(3), ..closed("https://c.test/", 2) });
        c.forget_container(work.unwrap());
        assert_eq!(c.len(), 2);
        assert_eq!(c.pop().and_then(|t| t.container), ContainerId::new(3), "it keeps its container");
        assert_eq!(c.pop(), Some(closed("https://b.test/", 1)));
    }

    #[test]
    fn closed_stack_is_lifo_capped_and_web_only() {
        let mut c = ClosedTabs::default();
        assert_eq!(c.pop(), None);
        c.push(closed(crate::url::BLANK, 0));
        c.push(closed("javascript:alert(1)", 0));
        c.push(closed("file:///C:/x", 0));
        assert_eq!(c.len(), 0, "only http(s) pages are remembered");
        for i in 0..MAX_CLOSED + 5 {
            c.push(closed(&format!("https://e.test/{i}"), i));
        }
        assert_eq!(c.len(), MAX_CLOSED);
        let last = MAX_CLOSED + 4;
        assert_eq!(c.pop(), Some(closed(&format!("https://e.test/{last}"), last)), "newest first");
        let mut n = 1;
        let mut oldest = None;
        while let Some(e) = c.pop() {
            n += 1;
            oldest = Some(e);
        }
        assert_eq!(n, MAX_CLOSED);
        assert_eq!(oldest, Some(closed("https://e.test/5", 5)), "the five oldest fell off");
    }

    #[test]
    fn closed_stack_remembers_the_settings_page_by_its_address_only() {
        let mut c = ClosedTabs::default();
        c.push(closed(crate::url::SETTINGS_URL, 2));
        c.push(closed("taser://settings/privacy", 1));
        c.push(closed("taser://evil", 1));
        c.push(closed("TASER://SETTINGS", 1));
        c.push(closed("xb://ui/settings.html", 1));
        c.push(closed("http://xb.ui/settings.html", 1));
        assert_eq!(c.len(), 1);
        assert_eq!(c.pop(), Some(closed("taser://settings", 2)));
    }

    #[test]
    fn closed_stack_refuses_ui_and_over_long_urls() {
        use crate::url::MAX_URL_LEN;
        let mut c = ClosedTabs::default();
        c.push(closed("https://xb.ui/", 0));
        c.push(closed("https://xb.ui/js/core.js", 0));
        c.push(closed("http://XB.UI./x", 0));
        assert_eq!(c.len(), 0, "never the UI origin");
        let at_cap = format!("https://e.test/{}", "a".repeat(MAX_URL_LEN - 15));
        assert_eq!(at_cap.len(), MAX_URL_LEN);
        c.push(closed(&format!("{at_cap}a"), 1));
        assert_eq!(c.len(), 0, "one byte over the cap is refused");
        c.push(closed(&crate::url::cap_url(&format!("{at_cap}{}", "b".repeat(50_000))), 1));
        assert_eq!(c.len(), 0, "a URL cut for display is refused too");
        c.push(closed(&at_cap, 2));
        assert_eq!(c.pop(), Some(closed(&at_cap, 2)), "exactly at the cap, kept whole");
    }

    #[test]
    fn closed_stack_remembers_the_asked_address_of_a_window_still_loading() {
        let mut tabs = Tabs::new();
        let id = tabs.add("https://a.test/", Placement::End);
        tabs.get_mut(id).unwrap().hand_over(false);
        let mut c = ClosedTabs::default();
        c.remember(&tabs, id);
        assert_eq!(c.pop(), Some(closed("https://a.test/", 0)));
    }

    #[test]
    fn closed_stack_forgets_a_deleted_address() {
        let mut c = ClosedTabs::default();
        c.push(closed("https://a.test/page#part", 0));
        c.push(closed("https://b.test/", 1));
        c.push(closed("https://a.test/page", 2));
        c.forget("https://a.test/page");
        assert_eq!(c.len(), 1, "every tab at that address, fragment or not");
        assert_eq!(c.pop(), Some(closed("https://b.test/", 1)));
    }
}
