//! Workspaces: named sets of a window's tabs, one of them in the strip at a
//! time. The shown one's tabs are the `Tabs`' own; each of the others keeps
//! its strip whole (order, pins, groups, pairs, shown tab) in a `Tabs` of its
//! own, and its pages stay open. A window has none until the first one is
//! added, and then at least two.

use super::{GroupName, Tab, TabId, TabIds, Tabs};
use std::borrow::Cow;

/// At most this many workspaces in a window.
pub const MAX_SPACES: usize = 20;

/// A workspace's id, from the same counter as tab ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpaceId(pub u32);

impl TabIds {
    /// An id no workspace has had, and none will have again.
    fn next_space(&mut self) -> SpaceId {
        SpaceId(self.next())
    }
}

#[derive(Debug)]
pub struct Space {
    pub id: SpaceId,
    /// May be empty, as a group's may (`shown_name` then says so).
    pub name: GroupName,
    /// Its strip while another workspace is shown; empty while it is.
    tabs: Tabs,
}

impl Space {
    pub fn shown_name(&self) -> Cow<'_, str> {
        match self.name.as_str() {
            "" => Cow::Borrowed(crate::i18n::t("workspace.unnamed")),
            name => Cow::Borrowed(name),
        }
    }
}

impl Tabs {
    /// The window has workspaces.
    pub fn has_spaces(&self) -> bool {
        !self.spaces.is_empty()
    }

    /// The workspaces with each one's strip, in order.
    pub fn spaces(&self) -> impl Iterator<Item = (&Space, &Tabs)> {
        self.spaces.iter().enumerate().map(move |(i, s)| (s, if i == self.shown { self } else { &s.tabs }))
    }

    /// The workspace in the strip; None in a window without any.
    pub fn space_shown(&self) -> Option<&Space> {
        self.spaces.get(self.shown)
    }

    /// The ids of the tabs of workspace `id`, in strip order.
    pub fn space_tabs(&self, id: SpaceId) -> Vec<TabId> {
        let strip = self.spaces().find(|(s, _)| s.id == id).map(|(_, strip)| strip);
        strip.map(|strip| strip.tabs.iter().map(|t| t.id).collect()).unwrap_or_default()
    }

    /// The workspace `step` places from the shown one, around the ends.
    pub fn space_beside(&self, step: isize) -> Option<SpaceId> {
        let to = (self.shown as isize + step).rem_euclid(self.spaces.len().max(1) as isize) as usize;
        self.spaces.get(to).filter(|_| to != self.shown).map(|s| s.id)
    }

    /// Adds an empty workspace after the others and returns it. The first one
    /// added makes the tabs there are a workspace too. None at `MAX_SPACES`.
    pub fn add_space(&mut self, ids: &mut TabIds) -> Option<SpaceId> {
        if self.spaces.len() >= MAX_SPACES {
            return None;
        }
        if self.spaces.is_empty() {
            self.push_space(ids);
            self.shown = 0;
        }
        Some(self.push_space(ids))
    }

    /// A workspace named after the first number no other one is named after.
    fn push_space(&mut self, ids: &mut TabIds) -> SpaceId {
        let name = (1..=self.spaces.len() + 1)
            .map(|n| GroupName::lossy(&crate::i18n::tf("workspace.numbered", &[("n", &n.to_string())])))
            .find(|name| self.spaces.iter().all(|s| s.name != *name))
            .unwrap_or_default();
        let id = ids.next_space();
        self.spaces.push(Space { id, name, tabs: Tabs::new() });
        id
    }

    /// True if the name changed.
    pub fn name_space(&mut self, id: SpaceId, name: GroupName) -> bool {
        let Some(s) = self.spaces.iter_mut().find(|s| s.id == id && s.name != name) else { return false };
        s.name = name;
        true
    }

    /// Puts workspace `id` in the strip, with the tab it had active. It may
    /// have no tab: the caller then gives it one (`App::fill`). False for the
    /// shown one and for none of these.
    pub fn show_space(&mut self, id: SpaceId) -> bool {
        let Some(to) = self.spaces.iter().position(|s| s.id == id).filter(|&to| to != self.shown) else {
            return false;
        };
        self.commit_walk();
        let mut spaces = std::mem::take(&mut self.spaces);
        let from = std::mem::replace(&mut self.shown, 0);
        let next = std::mem::take(&mut spaces[to].tabs);
        spaces[from].tabs = std::mem::replace(self, next);
        self.spaces = spaces;
        self.shown = to;
        // The strip forgets the icon of a tab it does not show.
        self.resend_icons();
        true
    }

    /// Shows the workspace tab `id` is in. False when it is in the strip
    /// already, or nowhere.
    pub(super) fn show_space_of(&mut self, id: TabId) -> bool {
        let of = self.spaces.iter().find(|s| s.tabs.index_of(id).is_some()).map(|s| s.id);
        of.is_some_and(|space| self.show_space(space))
    }

    /// Removes workspace `id`, which has no tab and is not the shown one.
    /// When that leaves one, the window is one without workspaces again.
    pub fn remove_space(&mut self, id: SpaceId) -> bool {
        let at = self.spaces.iter().position(|s| s.id == id && s.tabs.is_empty());
        let Some(at) = at.filter(|&at| at != self.shown) else { return false };
        self.spaces.remove(at);
        if at < self.shown {
            self.shown -= 1;
        }
        if self.spaces.len() == 1 {
            self.spaces.clear();
            self.shown = 0;
        }
        true
    }

    /// Moves tab `id` of the strip to workspace `to`, where it is the active
    /// tab from then on. As in a move to another window it stays pinned and
    /// leaves its group and its pair. The strip may be left empty
    /// (`App::fill`).
    pub fn send_to_space(&mut self, id: TabId, to: SpaceId) -> bool {
        let to = self.spaces.iter().position(|s| s.id == to).filter(|&to| to != self.shown);
        let (Some(to), Some(_)) = (to, self.index_of(id)) else { return false };
        let Some(tab) = self.take(id) else { return false };
        self.spaces[to].tabs.adopt(tab)
    }

    /// Makes the shown workspace the one at `at` (or the last): where a saved
    /// window had it.
    pub fn place_space(&mut self, at: usize) {
        if self.shown < self.spaces.len() {
            let space = self.spaces.remove(self.shown);
            self.shown = at.min(self.spaces.len());
            self.spaces.insert(self.shown, space);
        }
    }

    /// The tabs of the workspaces not shown.
    pub(super) fn resting(&self) -> impl Iterator<Item = &Tab> {
        self.spaces.iter().flat_map(|s| s.tabs.tabs.iter())
    }

    pub(super) fn resting_mut(&mut self) -> impl Iterator<Item = &mut Tab> {
        self.spaces.iter_mut().flat_map(|s| s.tabs.tabs.iter_mut())
    }

    /// The strip of the workspace not shown that tab `id` is in.
    pub(super) fn resting_strip_of(&mut self, id: TabId) -> Option<&mut Tabs> {
        self.spaces.iter_mut().map(|s| &mut s.tabs).find(|t| t.index_of(id).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Placement, Ratio};
    use super::*;

    /// Two tabs in the strip and an empty workspace beside it.
    fn two() -> (Tabs, TabIds, [TabId; 2], [SpaceId; 2]) {
        let (mut t, mut ids) = (Tabs::new(), TabIds::default());
        let [a, b] = [ids.next(), ids.next()].map(|id| t.insert(id, "https://a.test/", Placement::End));
        let second = t.add_space(&mut ids).expect("room");
        let first = t.space_shown().expect("the tabs there were are one").id;
        (t, ids, [a, b], [first, second])
    }

    fn strip(t: &Tabs) -> Vec<TabId> {
        (0..t.len()).filter_map(|i| t.nth(i)).collect()
    }

    #[test]
    fn the_first_workspace_added_makes_two() {
        let (t, _, tabs, [first, second]) = two();
        let names: Vec<_> = t.spaces().map(|(s, strip)| (s.id, s.shown_name().into_owned(), strip.len())).collect();
        assert_eq!(names, [(first, "Workspace 1".into(), 2), (second, "Workspace 2".into(), 0)]);
        assert_eq!(strip(&t), tabs, "nothing moved");
        assert!(!Tabs::new().has_spaces());
    }

    #[test]
    fn each_workspace_keeps_its_strip_as_it_was() {
        let (mut t, mut ids, [a, b], [first, second]) = two();
        assert!(t.activate(b) && t.join(a, b) && t.set_ratio(a, Ratio::new(300)));
        let group = ids.next_group();
        assert!(t.new_group(group, a));
        assert!(t.show_space(second));
        assert!(!t.show_space(second), "shown already");
        assert!(!t.show_space(SpaceId(999)));
        assert_eq!((t.len(), t.total(), t.active()), (0, 2, None));
        let c = t.insert(ids.next(), "https://c.test/", Placement::End);
        assert_eq!((strip(&t), t.active()), (vec![c], Some(c)));
        assert!(t.tab_group(group).is_none(), "the strip shows its own groups only");
        assert!(t.show_space(first));
        assert_eq!((strip(&t), t.active()), (vec![a, b], Some(b)));
        assert_eq!(t.group_members(group), [a, b]);
        assert_eq!(t.split_of(a).expect("a pair").ratio, Ratio::new(300));
        assert!(t.render_json().contains("\"icon\":null"), "the strip has to be sent the icons again");
    }

    #[test]
    fn a_tab_out_of_sight_is_found_and_changed_by_its_id() {
        let (mut t, mut ids, [a, b], [first, second]) = two();
        assert!(t.show_space(second));
        let c = t.insert(ids.next(), "https://c.test/", Placement::End);
        t.get_mut(a).expect("still open").title = "A".into();
        assert!(t.get(a).is_some_and(|t| t.title == "A"));
        assert_eq!(t.ids().collect::<Vec<_>>(), [c, a, b], "the strip's come first");
        assert_eq!((t.index_of(a), t.index_of(c)), (None, Some(0)));
        // What its page opens stays beside it, and what it closes is gone.
        let d = t.insert(ids.next(), "https://d.test/", Placement::OpenedBy(a));
        assert_eq!((strip(&t), t.space_tabs(first)), (vec![c], vec![a, b, d]));
        assert!(t.close(a));
        assert_eq!((t.active(), t.space_tabs(first)), (Some(c), vec![b, d]));
        // Going to one brings its workspace.
        assert!(t.activate(d));
        assert_eq!(t.space_shown().map(|s| s.id), Some(first));
        assert_eq!(t.active(), Some(d));
        assert!(!t.activate(a), "closed");
    }

    #[test]
    fn a_tab_sent_to_another_workspace_is_the_one_shown_there() {
        let (mut t, mut ids, [a, b], [first, second]) = two();
        assert!(t.set_pinned(a, true));
        assert!(t.send_to_space(a, second));
        assert!(!t.send_to_space(a, second), "not in the strip any more");
        assert!(!t.send_to_space(b, first) && !t.send_to_space(b, SpaceId(999)));
        assert!(t.send_to_space(b, second));
        assert_eq!((t.len(), t.total(), t.active()), (0, 2, None), "the strip may be left empty");
        t.insert(ids.next(), "about:blank", Placement::End);
        assert!(t.show_space(second));
        assert_eq!((strip(&t), t.active()), (vec![a, b], Some(b)));
        assert!(t.get(a).is_some_and(|t| t.pinned()));
    }

    #[test]
    fn only_an_empty_workspace_out_of_sight_is_removed_and_one_left_is_none() {
        let (mut t, mut ids, [a, _], [first, second]) = two();
        let third = t.add_space(&mut ids).expect("room");
        assert!(!t.remove_space(first), "shown");
        assert!(t.show_space(third));
        assert!(!t.remove_space(first), "it has tabs");
        assert!(t.remove_space(second));
        assert_eq!(t.space_shown().map(|s| s.id), Some(third), "the one shown stays so");
        assert!(t.show_space(first));
        assert!(t.remove_space(third));
        assert!(!t.has_spaces());
        assert!(t.get(a).is_some());
    }

    #[test]
    fn steps_go_around_and_need_another_workspace() {
        let (mut t, mut ids, _, [first, second]) = two();
        assert_eq!((t.space_beside(1), t.space_beside(-1)), (Some(second), Some(second)));
        let third = t.add_space(&mut ids).expect("room");
        assert_eq!((t.space_beside(1), t.space_beside(-1)), (Some(second), Some(third)));
        assert!(t.show_space(third));
        assert_eq!(t.space_beside(1), Some(first));
        assert_eq!(Tabs::new().space_beside(1), None);
    }

    #[test]
    fn there_is_a_limit_and_a_freed_name_is_used_again() {
        let (mut t, mut ids, _, [_, second]) = two();
        while t.add_space(&mut ids).is_some() {}
        assert_eq!(t.spaces().count(), MAX_SPACES);
        assert!(t.name_space(second, GroupName::lossy("Work")));
        assert!(!t.name_space(second, GroupName::lossy("Work")), "no change");
        assert!(t.remove_space(second));
        t.add_space(&mut ids).expect("room again");
        assert!(t.spaces().last().is_some_and(|(s, _)| s.name.as_str() == "Workspace 2"));
        assert!(t.name_space(t.spaces().last().expect("one").0.id, GroupName::default()));
        assert!(t.spaces().last().is_some_and(|(s, _)| s.shown_name() == "Unnamed workspace"));
    }

    #[test]
    fn the_shown_workspace_goes_back_to_its_place() {
        let (mut t, mut ids, [a, _], [first, second]) = two();
        let third = t.add_space(&mut ids).expect("room");
        t.place_space(1);
        assert_eq!(t.spaces().map(|(s, _)| s.id).collect::<Vec<_>>(), [second, first, third]);
        assert!(t.space_shown().is_some_and(|s| s.id == first) && t.index_of(a).is_some());
        t.place_space(99);
        assert_eq!(t.spaces().last().map(|(s, _)| s.id), Some(first));
    }
}
