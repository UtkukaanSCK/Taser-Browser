//! Workspaces on screen: the strip's workspace button, its panel (the list of
//! them, a name field, new and delete), the tab menu's "Move to workspace"
//! items and the two shortcuts. What a workspace is, and what stays true of
//! them, is `tabs::spaces`.

use crate::app::App;
use crate::close_ask::{self, Closing};
use crate::overlay::{self, Mode, Opener};
use crate::strip::MenuAt;
use crate::tabs::{GroupName, MAX_SPACES, SpaceId, TabId, Tabs};

/// The panel's height in rows of the tab menu (overlay.html), besides one per
/// workspace: "New workspace" and the two-row note of a window without any, or
/// the name field, "New workspace" and "Delete this workspace".
const PANEL_ROWS: usize = 3;

/// UI commands of the workspaces. `id` and `tab` are numbers Rust gave the
/// UI; one that names nothing in the window does nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpaceCmd {
    /// `space-menu:<x>`: the strip's button; the panel's left edge is at `x`.
    Menu(u16),
    /// `space-go:<id>`: a row of the panel: that workspace in the strip.
    Go(SpaceId),
    /// `space-new`: "New workspace": made, shown, and its name asked for.
    New,
    /// `space-name:<id>:<text>`: the name field, as it is typed.
    Rename { id: SpaceId, name: GroupName },
    /// `space-delete:<id>`: "Delete this workspace": its tabs close.
    Delete(SpaceId),
    /// `space-move:<tab>:<id>`: the tab menu's "Move to workspace".
    Move { tab: TabId, to: SpaceId },
    /// `space-move-new:<tab>`: its "Move to new workspace".
    MoveToNew(TabId),
}

impl SpaceCmd {
    pub const NAMES: [&'static str; 7] =
        ["space-menu", "space-go", "space-new", "space-name", "space-delete", "space-move", "space-move-new"];

    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        let number = |text: &str| text.parse::<u32>().ok();
        match (name, arg) {
            ("space-new", None) => Some(Self::New),
            ("space-menu", Some(x)) => x.parse().ok().map(Self::Menu),
            ("space-go", Some(id)) => number(id).map(SpaceId).map(Self::Go),
            ("space-delete", Some(id)) => number(id).map(SpaceId).map(Self::Delete),
            ("space-move-new", Some(tab)) => number(tab).map(Self::MoveToNew),
            ("space-name", Some(arg)) => {
                let (id, text) = arg.split_once(':')?;
                Some(Self::Rename { id: SpaceId(number(id)?), name: GroupName::new(text)? })
            }
            ("space-move", Some(arg)) => {
                let (tab, to) = arg.split_once(':')?;
                Some(Self::Move { tab: number(tab)?, to: SpaceId(number(to)?) })
            }
            _ => None,
        }
    }
}

/// A workspace as the panel lists it.
#[derive(Debug, serde::Serialize)]
struct Row {
    id: u32,
    name: String,
    tabs: usize,
    /// One of its tabs plays sound: with the workspace out of sight, nothing
    /// else says where it comes from.
    playing: bool,
}

/// What the panel draws (`xbw.show`).
#[derive(Debug, serde::Serialize)]
struct PanelView {
    /// The shown workspace's id; None in a window without workspaces.
    shown: Option<u32>,
    /// Its name as it was typed, for the field.
    name: String,
    /// "New workspace" is offered.
    room: bool,
    /// The keyboard goes to the name field.
    rename: bool,
    spaces: Vec<Row>,
}

impl PanelView {
    fn of(tabs: &Tabs, rename: bool) -> Self {
        let shown = tabs.space_shown();
        let row = |(s, strip): (&crate::tabs::Space, &Tabs)| Row {
            id: s.id.0,
            name: s.shown_name().into_owned(),
            tabs: strip.len(),
            playing: tabs.space_tabs(s.id).iter().any(|&id| tabs.get(id).is_some_and(|t| t.audible && !t.muted)),
        };
        Self {
            shown: shown.map(|s| s.id.0),
            name: shown.map(|s| s.name.as_str().to_owned()).unwrap_or_default(),
            room: tabs.spaces().count() < MAX_SPACES,
            rename,
            spaces: tabs.spaces().map(row).collect(),
        }
    }
}

/// The workspace items of a tab's context menu (`xbm.tab`).
#[derive(Debug, Default, serde::Serialize)]
pub struct MenuSpaces {
    /// "Move to new workspace": not for a window's only tab.
    #[serde(rename = "new")]
    can_start: bool,
    /// The workspaces not shown, in order.
    to: Vec<MenuSpace>,
}

#[derive(Debug, serde::Serialize)]
struct MenuSpace {
    id: u32,
    name: String,
}

impl MenuSpaces {
    pub fn of(tabs: &Tabs) -> Self {
        let shown = tabs.space_shown().map(|s| s.id);
        let others = tabs.spaces().filter(|(s, _)| Some(s.id) != shown);
        Self {
            can_start: tabs.total() > 1 && tabs.spaces().count() < MAX_SPACES,
            to: others.map(|(s, _)| MenuSpace { id: s.id.0, name: s.shown_name().into_owned() }).collect(),
        }
    }

    /// How many menu items these are.
    pub fn rows(&self) -> usize {
        usize::from(self.can_start) + self.to.len()
    }
}

/// `UiCommand::Space`.
pub fn on_command(app: &mut App, cmd: SpaceCmd) {
    match cmd {
        SpaceCmd::Menu(x) => {
            crate::popup::close(app, false);
            overlay::hand_over_from_strip(app, Some(Opener::Workspaces));
            show_panel(app, x, false);
        }
        SpaceCmd::Go(id) => {
            if close_panel(app) && !show(app, id) {
                app.focus_after_switch();
            }
        }
        SpaceCmd::New => {
            if app.win().overlay.mode == Mode::Workspaces {
                add(app);
            }
        }
        SpaceCmd::Rename { id, name } => {
            if app.win().overlay.mode == Mode::Workspaces && app.win_mut().tabs.name_space(id, name) {
                app.mark_dirty();
            }
        }
        SpaceCmd::Delete(id) => {
            if close_panel(app) {
                app.focus_after_switch();
                close_ask::request(app, Closing::Space(id));
            }
        }
        SpaceCmd::Move { tab, to } => {
            if crate::strip::leave_for_item(app, tab) {
                send(app, tab, to);
            }
        }
        SpaceCmd::MoveToNew(tab) => {
            // (A window's only tab is refused: the menu does not offer it.)
            if crate::strip::leave_for_item(app, tab)
                && app.win().tabs.total() > 1
                && let Some(to) = new_space(app)
            {
                send(app, tab, to);
            }
        }
    }
}

/// The main menu's "Workspaces": the panel, at the right, where the menu was.
pub fn open_from_menu(app: &mut App) {
    show_panel(app, u16::MAX, false);
}

fn show_panel(app: &mut App, x: u16, rename: bool) {
    if app.win().fullscreen.on() {
        crate::page_tools::leave_fullscreen(app);
    }
    let view = PanelView::of(&app.win().tabs, rename);
    let bounds = crate::strip::menu_bounds(app, MenuAt { x, y: None }, PANEL_ROWS + view.spaces.len());
    let json = serde_json::to_string(&view).unwrap_or_else(|_| "null".into());
    overlay::show(app, Mode::Workspaces, format!("xbw.show({json})"), bounds);
}

/// Closes the panel for one of its items. False when it is not up.
fn close_panel(app: &mut App) -> bool {
    if app.win().overlay.mode != Mode::Workspaces {
        return false;
    }
    overlay::close(app);
    true
}

fn new_space(app: &mut App) -> Option<SpaceId> {
    let id = app.wins.current_mut().tabs.add_space(&mut app.tab_ids);
    app.mark_dirty();
    id
}

/// A new workspace with one new tab, shown, and the panel up for its name.
fn add(app: &mut App) {
    let Some(id) = new_space(app) else {
        overlay::close(app);
        return app.focus_after_switch();
    };
    // The panel comes back at once: hidden in between, it would blur, and that
    // blur would close it under the name being typed.
    overlay::hand_over(app);
    // Its tab's page must not take the keyboard as it is made: that would
    // close the panel.
    app.views_unfocused = true;
    show(app, id);
    app.views_unfocused = false;
    // Under the strip's button, which is at the left.
    show_panel(app, 0, true);
}

/// Puts workspace `id` in the current window's strip, and the keyboard where
/// a tab switch would. False for the one that is there and for none.
pub fn show(app: &mut App, id: SpaceId) -> bool {
    if !app.win_mut().tabs.show_space(id) {
        return false;
    }
    app.fill();
    app.show_active();
    app.win_mut().focus_pending = true;
    true
}

/// The next (1) or the previous (-1) workspace, around the ends.
pub fn step(app: &mut App, step: isize) {
    if let Some(id) = app.win().tabs.space_beside(step) {
        show(app, id);
    }
}

/// Moves tab `tab` to workspace `to`, which stays out of sight: the strip
/// goes on with the tab that closing this one would show.
fn send(app: &mut App, tab: TabId, to: SpaceId) {
    if app.win_mut().tabs.send_to_space(tab, to) {
        app.fill();
        app.show_active();
    }
    app.focus_after_switch();
}

/// Deletes workspace `id`, after the question if there was one. Its tabs
/// close, pinned ones too, as one entry of the recently closed list (none for
/// a private window). When it is the shown one the next one is shown first.
pub fn delete(app: &mut App, id: SpaceId) {
    let shown = app.win().tabs.space_shown().map(|s| s.id);
    if shown.is_none() || !app.win().tabs.spaces().any(|(s, _)| s.id == id) {
        return;
    }
    let ids = app.win().tabs.space_tabs(id);
    if !app.win().private {
        app.closed.remember_together(&app.wins.current().tabs, &ids);
    }
    if shown == Some(id) {
        step(app, 1);
    }
    for tab in ids {
        app.close_tab(tab, false);
    }
    app.win_mut().tabs.remove_space(id);
    app.mark_dirty();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::UiCommand;
    use crate::tabs::{Placement, TabIds};

    #[test]
    fn parses_workspace_commands() {
        let p = |m: &str| UiCommand::parse(m);
        let s = |cmd| Some(UiCommand::Space(cmd));
        assert_eq!(p("space-menu:120"), s(SpaceCmd::Menu(120)));
        assert_eq!(p("space-go:9"), s(SpaceCmd::Go(SpaceId(9))));
        assert_eq!(p("space-new"), s(SpaceCmd::New));
        let name = GroupName::new("a:b").expect("short");
        assert_eq!(p("space-name:9:a:b"), s(SpaceCmd::Rename { id: SpaceId(9), name }));
        assert_eq!(p("space-name:9:"), s(SpaceCmd::Rename { id: SpaceId(9), name: GroupName::default() }));
        assert_eq!(p("space-delete:9"), s(SpaceCmd::Delete(SpaceId(9))));
        assert_eq!(p("space-move:4:9"), s(SpaceCmd::Move { tab: 4, to: SpaceId(9) }));
        assert_eq!(p("space-move-new:4"), s(SpaceCmd::MoveToNew(4)));
        for name in SpaceCmd::NAMES {
            for bad in [format!("{name}:"), format!("{name}:x"), format!("{name}:-1")] {
                assert_eq!(p(&bad), None, "{bad}");
            }
            assert_eq!(p(name).is_some(), name == "space-new", "{name}");
        }
        let long = format!("space-name:9:{}", "a".repeat(crate::tabs::MAX_GROUP_NAME + 1));
        for bad in ["space-menu:65536", "space-new:1", "space-name:9:a\nb", "space-move:4", "space-move:4:9:1", &long] {
            assert_eq!(p(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_panel_and_the_tab_menu_show_what_there_is() {
        let (mut t, mut ids) = (Tabs::new(), TabIds::default());
        let [a, b] = [ids.next(), ids.next()].map(|id| t.insert(id, "https://a.test/", Placement::End));
        let view = PanelView::of(&t, false);
        assert_eq!((view.shown, view.room, view.spaces.len()), (None, true, 0));
        let menu = MenuSpaces::of(&t);
        assert_eq!((menu.can_start, menu.to.len(), menu.rows()), (true, 0, 1));

        let second = t.add_space(&mut ids).expect("room");
        assert!(t.send_to_space(b, second));
        t.get_mut(b).expect("still open").audible = true;
        let view = PanelView::of(&t, false);
        let rows: Vec<_> = view.spaces.iter().map(|r| (r.name.as_str(), r.tabs, r.playing)).collect();
        assert_eq!(rows, [("Workspace 1", 1, false), ("Workspace 2", 1, true)]);
        assert_eq!(view.name, "Workspace 1");
        let menu = MenuSpaces::of(&t);
        assert_eq!(menu.to.iter().map(|s| s.id).collect::<Vec<_>>(), [second.0], "not the one shown");
        assert!(t.close(b));
        assert!(!MenuSpaces::of(&t).can_start, "the window's only tab");
        while t.add_space(&mut ids).is_some() {}
        t.insert(ids.next(), "https://c.test/", Placement::OpenedBy(a));
        assert!(!MenuSpaces::of(&t).can_start && !PanelView::of(&t, false).room, "no room for another");
    }
}
