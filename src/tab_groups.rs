//! Tab groups on screen: the commands of the tab menu, the strip's group
//! chips and the group menu, and what closing a group does. The groups
//! themselves, and what stays true of them, are `tabs::groups`.

use crate::app::App;
use crate::close_ask::{self, Closing};
use crate::overlay::{self, Mode};
use crate::strip::MenuAt;
use crate::tabs::{GroupColor, GroupId, GroupName, TabGroup, TabId, Tabs};

/// The group menu's height, in rows of the tab menu (overlay.html): the name,
/// the colours and three items.
const MENU_ROWS: usize = 6;

/// UI commands of the tab groups. `group` and `id` are numbers Rust gave the
/// UI; one that names nothing in the window does nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupCmd {
    /// `group-new:<tab>`: "Add to new group".
    New(TabId),
    /// `group-add:<tab>:<group>`: "Add to group".
    Add { id: TabId, group: GroupId },
    /// `group-remove:<tab>`: "Remove from group".
    Remove(TabId),
    /// `group-toggle:<group>`: its chip: collapse or expand.
    Toggle(GroupId),
    /// `group-menu:<group>:<x>[:<y>]`: right click, Shift+F10 or the Menu key
    /// on its chip; the menu opens at `at`.
    Menu { group: GroupId, at: MenuAt },
    /// `group-move:<group>:<index>`: the user dropped the group by its chip, its
    /// first tab at strip position `to`.
    Move { group: GroupId, to: usize },
    /// `group-name:<group>:<text>`: the menu's name field, as it is typed.
    Rename { group: GroupId, name: GroupName },
    /// `group-color:<group>:<colour>`.
    Color { group: GroupId, color: GroupColor },
    /// `group-newtab:<group>`: "New tab in group".
    NewTab(GroupId),
    /// `group-ungroup:<group>`: "Ungroup".
    Ungroup(GroupId),
    /// `group-close:<group>`: "Close group".
    Close(GroupId),
}

impl GroupCmd {
    pub const NAMES: [&'static str; 11] = [
        "group-new",
        "group-add",
        "group-remove",
        "group-toggle",
        "group-menu",
        "group-move",
        "group-name",
        "group-color",
        "group-newtab",
        "group-ungroup",
        "group-close",
    ];

    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        let arg = arg?;
        let tab = || arg.parse::<TabId>().ok();
        let group = |text: &str| text.parse().ok().map(GroupId);
        let pair = || arg.split_once(':');
        match name {
            "group-new" => tab().map(Self::New),
            "group-add" => {
                let (id, to) = pair()?;
                Some(Self::Add { id: id.parse().ok()?, group: group(to)? })
            }
            "group-remove" => tab().map(Self::Remove),
            "group-toggle" => group(arg).map(Self::Toggle),
            "group-menu" => {
                let (g, at) = pair()?;
                Some(Self::Menu { group: group(g)?, at: MenuAt::parse(at)? })
            }
            // The index is at most a `u16`; `Tabs::move_group` refuses one past the end.
            "group-move" => {
                let (g, to) = pair()?;
                Some(Self::Move { group: group(g)?, to: to.parse::<u16>().ok()?.into() })
            }
            "group-name" => {
                let (g, text) = pair()?;
                Some(Self::Rename { group: group(g)?, name: GroupName::new(text)? })
            }
            "group-color" => {
                let (g, color) = pair()?;
                Some(Self::Color { group: group(g)?, color: GroupColor::parse(color)? })
            }
            "group-newtab" => group(arg).map(Self::NewTab),
            "group-ungroup" => group(arg).map(Self::Ungroup),
            "group-close" => group(arg).map(Self::Close),
            _ => None,
        }
    }
}

/// A group as the menus draw it.
#[derive(Debug, serde::Serialize)]
pub struct GroupView {
    id: u32,
    name: String,
    color: &'static str,
}

impl From<&TabGroup> for GroupView {
    fn from(g: &TabGroup) -> Self {
        Self { id: g.id.0, name: g.name.as_str().to_owned(), color: g.color.name() }
    }
}

/// The group items of a tab's context menu (`xbm.tab`): none for a pinned tab.
#[derive(Debug, Default, serde::Serialize)]
pub struct MenuGroups {
    /// "Add to new group" is offered.
    #[serde(rename = "new")]
    can_start: bool,
    /// "Remove from group" is offered.
    leave: bool,
    /// The window's other groups, in strip order.
    add: Vec<GroupView>,
}

impl MenuGroups {
    pub fn of(tabs: &Tabs, id: TabId) -> Self {
        let Some(tab) = tabs.get(id).filter(|t| !t.pinned()) else { return Self::default() };
        let own = tab.group();
        let add = tabs
            .groups_in_order()
            .filter(|g| Some(g.id) != own)
            .map(|g| GroupView { name: g.shown_name().into_owned(), ..GroupView::from(g) })
            .collect();
        Self { can_start: true, leave: own.is_some(), add }
    }

    /// How many menu items these are.
    pub fn rows(&self) -> usize {
        usize::from(self.can_start) + usize::from(self.leave) + self.add.len()
    }
}

/// `UiCommand::Group`.
pub fn on_command(app: &mut App, cmd: GroupCmd) {
    match cmd {
        GroupCmd::New(id) => {
            let group = app.tab_ids.next_group();
            regroup(app, |tabs| tabs.new_group(group, id));
        }
        GroupCmd::Add { id, group } => regroup(app, |tabs| tabs.add_to_group(id, group)),
        GroupCmd::Remove(id) => regroup(app, |tabs| tabs.remove_from_group(id)),
        GroupCmd::Toggle(group) => toggle(app, group),
        GroupCmd::Menu { group, at } => open_menu(app, group, at),
        GroupCmd::Move { group, to } => {
            app.win_mut().tabs.move_group(group, to);
            // Always answered with a render, as a tab's move is (`StripCmd::Move`).
            app.mark_dirty();
        }
        GroupCmd::Rename { group, name } => {
            if app.win().overlay.mode == Mode::GroupMenu && app.win_mut().tabs.set_group_name(group, name) {
                app.mark_dirty();
            }
        }
        GroupCmd::Color { group, color } => {
            if app.win().overlay.mode == Mode::GroupMenu && app.win_mut().tabs.set_group_color(group, color) {
                app.mark_dirty();
                overlay::run(app, Mode::GroupMenu, &format!("xbg.color(\"{}\")", color.name()));
            }
        }
        GroupCmd::NewTab(group) => {
            if close_menu(app) {
                new_tab(app, group);
            }
        }
        GroupCmd::Ungroup(group) => {
            if close_menu(app) {
                let first = app.win().tabs.group_members(group).first().copied();
                if app.win_mut().tabs.ungroup(group) {
                    app.mark_dirty();
                }
                if !first.is_some_and(|id| crate::strip::focus_tab(app, id)) {
                    app.focus_after_switch();
                }
            }
        }
        GroupCmd::Close(group) => {
            if close_menu(app) {
                app.focus_after_switch();
                close_ask::request(app, Closing::Group(group));
            }
        }
    }
}

/// An item of the tab menu: the change, and the keyboard back to the tab.
fn regroup(app: &mut App, change: impl FnOnce(&mut Tabs) -> bool) {
    if change(&mut app.win_mut().tabs) {
        app.mark_dirty();
    }
    crate::strip::leave_menu(app);
}

/// The group's chip. Collapsing the group with the active tab goes to the
/// nearest shown tab outside it first, or opens a new one when there is none.
/// The keyboard stays on the chip; a new tab's address bar takes it.
fn toggle(app: &mut App, group: GroupId) {
    let Some(collapsed) = app.win().tabs.tab_group(group).map(|g| g.collapsed) else { return };
    let active = app.win().tabs.active().and_then(|id| app.win().tabs.get(id));
    if !collapsed && active.is_some_and(|t| t.group() == Some(group)) {
        match app.win().tabs.shown_outside(group) {
            Some(id) => {
                app.activate(id);
                app.win_mut().focus_pending = false;
            }
            None => {
                app.new_blank_tab();
            }
        }
    }
    if app.win_mut().tabs.set_collapsed(group, !collapsed) {
        app.mark_dirty();
    }
}

/// A new blank tab at the end of `group`, its address bar focused.
fn new_tab(app: &mut App, group: GroupId) {
    if app.win().tabs.tab_group(group).is_none() {
        return;
    }
    if let Some(id) = app.new_blank_tab()
        && app.win_mut().tabs.add_to_group(id, group)
    {
        app.mark_dirty();
    }
}

/// Closes the group's tabs, as Ctrl+W would one by one: Ctrl+Shift+T brings
/// them back, as far as the list of closed tabs reaches (none in a private
/// window). The window stays: when the group holds all its tabs it gets a new
/// one first, and nothing is closed if that fails. The active tab goes last (or
/// is left first), so no other tab is loaded on the way.
pub fn close_group(app: &mut App, group: GroupId) {
    let mut members = app.win().tabs.group_members(group);
    if !members.is_empty() && members.len() == app.win().tabs.len() && app.new_blank_tab().is_none() {
        return;
    }
    let active = app.win().tabs.active();
    if active.is_some_and(|id| members.contains(&id)) {
        match app.win().tabs.shown_outside(group) {
            Some(id) => app.activate(id),
            None => members.sort_by_key(|&id| Some(id) == active),
        }
    }
    for id in members {
        app.close_tab(id, true);
    }
}

/// The group menu at `at`: name, colour, new tab, ungroup and close. Asked
/// again while up, it is drawn again.
fn open_menu(app: &mut App, group: GroupId, at: MenuAt) {
    let Some(view) = app.win().tabs.tab_group(group).map(GroupView::from) else { return };
    crate::popup::close(app, false);
    overlay::hand_over_from_strip(app, None);
    if app.win().fullscreen.on() {
        crate::page_tools::leave_fullscreen(app);
    }
    let bounds = crate::strip::menu_bounds(app, at, MENU_ROWS);
    let json = serde_json::to_string(&view).unwrap_or_else(|_| "null".into());
    app.win_mut().overlay.menu_group = Some(group);
    overlay::show(app, Mode::GroupMenu, format!("xbg.show({json})"), bounds);
}

/// Closes the group menu for one of its items. False when it is not up.
fn close_menu(app: &mut App) -> bool {
    if app.win().overlay.mode != Mode::GroupMenu {
        return false;
    }
    app.win_mut().overlay.menu_group = None;
    overlay::close(app);
    true
}

/// Esc in the group menu: closes it and puts the keyboard back on the chip,
/// or where a tab switch would put it.
pub fn leave_menu(app: &mut App) {
    let group = app.win().overlay.menu_group;
    if !close_menu(app) {
        return;
    }
    match group.filter(|&g| app.win().tabs.tab_group(g).is_some() && !app.win().fullscreen.on()) {
        Some(g) => {
            app.focus_strip();
            let _ = app.win().ui.evaluate_script(&format!("xb.focusGroup({})", g.0));
        }
        None => app.focus_after_switch(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::UiCommand;
    use crate::tabs::Placement;

    #[test]
    fn parses_group_commands() {
        let p = |m: &str| UiCommand::parse(m);
        let g = |cmd| Some(UiCommand::Group(cmd));
        assert_eq!(p("group-new:4"), g(GroupCmd::New(4)));
        assert_eq!(p("group-add:4:9"), g(GroupCmd::Add { id: 4, group: GroupId(9) }));
        assert_eq!(p("group-remove:4"), g(GroupCmd::Remove(4)));
        assert_eq!(p("group-toggle:9"), g(GroupCmd::Toggle(GroupId(9))));
        let menu = |y| g(GroupCmd::Menu { group: GroupId(9), at: MenuAt { x: 120, y } });
        assert_eq!(p("group-menu:9:120"), menu(None));
        assert_eq!(p("group-menu:9:120:640"), menu(Some(640)));
        for bad in ["group-menu:9:120:", "group-menu:9::640", "group-menu:9:1:2:3", "group-menu:9:1:65536"] {
            assert_eq!(p(bad), None, "{bad}");
        }
        assert_eq!(p("group-move:9:3"), g(GroupCmd::Move { group: GroupId(9), to: 3 }));
        let name = GroupName::new("a:b").expect("short");
        assert_eq!(p("group-name:9:a:b"), g(GroupCmd::Rename { group: GroupId(9), name }));
        assert_eq!(p("group-name:9:"), g(GroupCmd::Rename { group: GroupId(9), name: GroupName::default() }));
        assert_eq!(p("group-color:9:blue"), g(GroupCmd::Color { group: GroupId(9), color: GroupColor::Blue }));
        assert_eq!(p("group-newtab:9"), g(GroupCmd::NewTab(GroupId(9))));
        assert_eq!(p("group-ungroup:9"), g(GroupCmd::Ungroup(GroupId(9))));
        assert_eq!(p("group-close:9"), g(GroupCmd::Close(GroupId(9))));
        for name in GroupCmd::NAMES {
            for bad in [name.to_string(), format!("{name}:"), format!("{name}:x"), format!("{name}:-1")] {
                assert_eq!(p(&bad), None, "{bad}");
            }
        }
        let long = format!("group-name:9:{}", "a".repeat(crate::tabs::MAX_GROUP_NAME + 1));
        for bad in [
            "group-add:4",
            "group-add:4:9:1",
            "group-menu:9:65536",
            "group-move:9",
            "group-move:9:3:1",
            "group-move:9:-1",
            "group-move:9:65536",
            "group-color:9:black",
            "group-name:9:a\nb",
        ] {
            assert_eq!(p(bad), None, "{bad}");
        }
        assert_eq!(p(&long), None);
    }

    #[test]
    fn the_tab_menu_offers_what_can_be_done() {
        let mut t = Tabs::new();
        let ids: Vec<TabId> = (0..3).map(|i| t.add(&i.to_string(), Placement::End)).collect();
        let items = |t: &Tabs, id| {
            let m = MenuGroups::of(t, id);
            (m.can_start, m.leave, m.add.len(), m.rows())
        };
        assert_eq!(items(&t, ids[0]), (true, false, 0, 1));
        t.new_group(GroupId(100), ids[0]);
        t.new_group(GroupId(101), ids[1]);
        assert_eq!(items(&t, ids[0]), (true, true, 1, 3), "its own group is not listed");
        assert_eq!(MenuGroups::of(&t, ids[0]).add[0].name, "Unnamed group (Blue)", "listed as the strip names it");
        assert_eq!(items(&t, ids[2]), (true, false, 2, 3));
        t.set_pinned(ids[2], true);
        assert_eq!(items(&t, ids[2]), (false, false, 0, 0), "a pinned tab is in no group");
        assert_eq!(items(&t, 999), (false, false, 0, 0));
    }
}
