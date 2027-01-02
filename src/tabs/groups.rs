//! Tab groups: named, coloured, collapsible runs of tabs. `Tabs` alone keeps
//! these true after every change: a group has a tab, its tabs are next to
//! each other, a pinned tab is in none, and the active tab is never in a
//! collapsed one.

use super::{Tab, TabId, TabIds, Tabs};
use std::borrow::Cow;
use std::ops::Range;

/// The longest group name, in characters.
pub const MAX_GROUP_NAME: usize = 64;

/// A group's id, from the same counter as tab ids: no two windows share one,
/// and a removed group's id is never given again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupId(pub u32);

impl TabIds {
    /// An id no group has had, and none will have again.
    pub fn next_group(&mut self) -> GroupId {
        GroupId(self.next())
    }
}

/// The colours a group can have: a closed set, named in the string tables.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GroupColor {
    #[default]
    Grey,
    Blue,
    Red,
    Yellow,
    Green,
    Pink,
    Purple,
    Cyan,
}

impl GroupColor {
    pub const ALL: [Self; 8] =
        [Self::Grey, Self::Blue, Self::Red, Self::Yellow, Self::Green, Self::Pink, Self::Purple, Self::Cyan];

    /// The colour's name in commands, pages and the session file.
    pub fn name(self) -> &'static str {
        match self {
            Self::Grey => "grey",
            Self::Blue => "blue",
            Self::Red => "red",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Pink => "pink",
            Self::Purple => "purple",
            Self::Cyan => "cyan",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.name() == name)
    }

    /// The colour's name for the user.
    fn shown_name(self) -> &'static str {
        match self {
            Self::Grey => crate::i18n::t("group.color.grey"),
            Self::Blue => crate::i18n::t("group.color.blue"),
            Self::Red => crate::i18n::t("group.color.red"),
            Self::Yellow => crate::i18n::t("group.color.yellow"),
            Self::Green => crate::i18n::t("group.color.green"),
            Self::Pink => crate::i18n::t("group.color.pink"),
            Self::Purple => crate::i18n::t("group.color.purple"),
            Self::Cyan => crate::i18n::t("group.color.cyan"),
        }
    }
}

/// Unicode's Bidi_Control characters: in a name they would reorder the text
/// around it.
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// A character that draws nothing by itself: white space, the blank braille
/// cell and Unicode's default ignorable ones. The joiners are among them, so
/// only a whole name of these counts as none.
pub fn is_unseen(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{115F}'..='\u{1160}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2060}'..='\u{206F}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF0}'..='\u{FFF8}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E0FFF}'
        )
}

/// A group's name: at most `MAX_GROUP_NAME` characters, none of them a
/// control or bidirectional control character, no space at either end. It may
/// be empty, as a name that would show nothing is (the strip then says so).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupName(String);

impl GroupName {
    /// A name the user typed: None when it is too long or has a control
    /// character. Bidirectional controls are dropped, so a paste still works.
    pub fn new(text: &str) -> Option<Self> {
        if text.chars().any(char::is_control) {
            return None;
        }
        let kept: String = text.chars().filter(|&c| !is_bidi_control(c)).take(MAX_GROUP_NAME + 1).collect();
        (kept.chars().count() <= MAX_GROUP_NAME).then(|| Self::tidy(&kept))
    }

    /// A stored name: control characters dropped, the rest cut to the length.
    pub fn lossy(text: &str) -> Self {
        let kept: String = text.chars().filter(|&c| !c.is_control() && !is_bidi_control(c)).collect();
        let cut: String = kept.trim().chars().take(MAX_GROUP_NAME).collect();
        Self::tidy(&cut)
    }

    /// Trimmed, or empty when nothing of it would be seen.
    fn tidy(text: &str) -> Self {
        if text.chars().all(is_unseen) { Self::default() } else { Self(text.trim().to_owned()) }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabGroup {
    pub id: GroupId,
    pub name: GroupName,
    pub color: GroupColor,
    pub collapsed: bool,
}

impl TabGroup {
    /// The name as the strip and the tab menu show it: an unnamed group is
    /// told from the others by its colour, in words.
    pub fn shown_name(&self) -> Cow<'_, str> {
        match self.name.as_str() {
            "" => Cow::Owned(crate::i18n::tf("menu.group-unnamed", &[("color", self.color.shown_name())])),
            name => Cow::Borrowed(name),
        }
    }
}

impl Tabs {
    pub fn tab_group(&self, group: GroupId) -> Option<&TabGroup> {
        self.groups.iter().find(|g| g.id == group)
    }

    fn tab_group_mut(&mut self, group: GroupId) -> Option<&mut TabGroup> {
        self.groups.iter_mut().find(|g| g.id == group)
    }

    /// The groups in the order their tabs stand in the strip.
    pub fn groups_in_order(&self) -> impl Iterator<Item = &TabGroup> {
        self.tabs
            .iter()
            .enumerate()
            .filter(|&(i, t)| i == 0 || self.tabs[i - 1].group != t.group)
            .filter_map(|(_, t)| self.tab_group(t.group?))
    }

    /// The strip positions of `group`'s tabs; None when there is no such group.
    pub fn group_run(&self, group: GroupId) -> Option<Range<usize>> {
        let start = self.tabs.iter().position(|t| t.group == Some(group))?;
        let len = self.tabs[start..].iter().take_while(|t| t.group == Some(group)).count();
        Some(start..start + len)
    }

    /// The ids of `group`'s tabs, in strip order.
    pub fn group_members(&self, group: GroupId) -> Vec<TabId> {
        self.tabs.iter().filter(|t| t.group == Some(group)).map(|t| t.id).collect()
    }

    /// The tab is in a collapsed group: the strip does not show it.
    pub(super) fn is_hidden(&self, tab: &Tab) -> bool {
        tab.group.and_then(|g| self.tab_group(g)).is_some_and(|g| g.collapsed)
    }

    /// The shown tab nearest to `group` outside it: the next one after its
    /// tabs, else the one before them.
    pub fn shown_outside(&self, group: GroupId) -> Option<TabId> {
        let run = self.group_run(group)?;
        let shown = |t: &&Tab| !self.is_hidden(t);
        let after = self.tabs[run.end..].iter().find(shown);
        after.or_else(|| self.tabs[..run.start].iter().rev().find(shown)).map(|t| t.id)
    }

    /// Puts tab `id` in a new group under `group` (from `TabIds::next_group`),
    /// with the colour fewest groups have. A tab of another group moves to
    /// just after it first. False for a pinned or unknown tab.
    pub fn new_group(&mut self, group: GroupId, id: TabId) -> bool {
        let Some(from) = self.index_of(id).filter(|&i| !self.tabs[i].pinned) else { return false };
        if self.tab_group(group).is_some() {
            return false;
        }
        let used = |color| self.groups.iter().filter(|g| g.color == color).count();
        let color = GroupColor::ALL.into_iter().min_by_key(|&c| used(c)).unwrap_or_default();
        let unit = self.unit(from);
        let start = unit.start;
        let old = self.tabs[from].group;
        let moved = self.lift(unit);
        // Taken out first: the old group's end is where it now is.
        let at = old.and_then(|old| self.group_run(old)).map_or(start, |run| run.end);
        self.put(at, joined(moved, Some(group)));
        self.groups.push(TabGroup { id: group, name: GroupName::default(), color, collapsed: false });
        self.settle_groups();
        true
    }

    /// Moves tab `id` into `group`, at the end of it nearer to where the tab
    /// was. False for a pinned or unknown tab, an unknown group, or the group
    /// it is already in.
    pub fn add_to_group(&mut self, id: TabId, group: GroupId) -> bool {
        let Some(from) = self.index_of(id).filter(|&i| !self.tabs[i].pinned) else { return false };
        if self.tab_group(group).is_none() || self.tabs[from].group == Some(group) {
            return false;
        }
        let unit = self.unit(from);
        let start = unit.start;
        let moved = self.lift(unit);
        let Some(run) = self.group_run(group) else {
            // Not reached: a group has a tab, and these are not in it.
            self.put(start, moved);
            return false;
        };
        // `run` is as it is with the tabs out: one that stood before them has
        // `start` at most at its start.
        let at = if start <= run.start { run.start } else { run.end };
        self.put(at, joined(moved, Some(group)));
        self.settle_groups();
        true
    }

    /// Takes tab `id` out of its group. The group's first tab stays where it
    /// is; another one moves to just after the group.
    pub fn remove_from_group(&mut self, id: TabId) -> bool {
        let Some(from) = self.index_of(id) else { return false };
        let Some(run) = self.tabs[from].group.and_then(|g| self.group_run(g)) else { return false };
        let unit = self.unit(from);
        let (start, len) = (unit.start, unit.len());
        let moved = self.lift(unit);
        let at = if start == run.start { start } else { run.end - len };
        self.put(at, joined(moved, None));
        self.settle_groups();
        true
    }

    /// Removes `group`; its tabs stay where they are.
    pub fn ungroup(&mut self, group: GroupId) -> bool {
        if self.tab_group(group).is_none() {
            return false;
        }
        for t in self.tabs.iter_mut().filter(|t| t.group == Some(group)) {
            t.group = None;
        }
        self.settle_groups();
        true
    }

    /// Moves `group` with all its tabs, so that its first one is at strip
    /// position `to` once the others have closed up around them. Where that
    /// is inside another group or between a pair, it goes past it, the way it
    /// was going. False, and nothing changes, for an unknown group, a place
    /// past the end or before the pinned tabs' end, or the one it has.
    pub fn move_group(&mut self, group: GroupId, to: usize) -> bool {
        let Some(run) = self.group_run(group) else { return false };
        let from = run.start;
        if to == from || to < self.pinned_count() || to > self.tabs.len() - run.len() {
            return false;
        }
        let forward = to > from;
        let moved = self.lift(run);
        let before = to.checked_sub(1).and_then(|i| self.tabs.get(i)?.group);
        let inside = before.filter(|&g| self.tabs.get(to).is_some_and(|t| t.group == Some(g)));
        let at = match inside.and_then(|g| self.group_run(g)) {
            Some(other) if forward => other.end,
            Some(other) => other.start,
            None => self.past_splits_moving(to, forward),
        };
        self.put(at, joined(moved, Some(group)));
        self.settle_groups();
        true
    }

    /// True if the name changed.
    pub fn set_group_name(&mut self, group: GroupId, name: GroupName) -> bool {
        let Some(g) = self.tab_group_mut(group).filter(|g| g.name != name) else { return false };
        g.name = name;
        true
    }

    /// True if the colour changed.
    pub fn set_group_color(&mut self, group: GroupId, color: GroupColor) -> bool {
        let Some(g) = self.tab_group_mut(group).filter(|g| g.color != color) else { return false };
        g.color = color;
        true
    }

    /// Collapses or expands `group`. True if it changed. The group with the
    /// active tab is not collapsed: activate a tab outside it first.
    pub fn set_collapsed(&mut self, group: GroupId, on: bool) -> bool {
        let holds_active = self.active.and_then(|id| self.get(id)).is_some_and(|t| t.group == Some(group));
        if on && holds_active {
            return false;
        }
        // A walk must not stop on a tab that is hidden now.
        self.commit_walk();
        let Some(g) = self.tab_group_mut(group).filter(|g| g.collapsed != on) else { return false };
        g.collapsed = on;
        true
    }

    /// Makes `members`, next to each other and in no group, a group under
    /// `group`: how a saved session's group comes back. False, and nothing
    /// changes, when they cannot be one.
    pub fn restore_group(
        &mut self,
        group: GroupId,
        name: GroupName,
        color: GroupColor,
        collapsed: bool,
        members: &[TabId],
    ) -> bool {
        let Some(start) = members.first().and_then(|&id| self.index_of(id)) else { return false };
        let Some(run) = self.tabs.get(start..start + members.len()) else { return false };
        let free = run.iter().zip(members).all(|(t, &id)| t.id == id && !t.pinned && t.group.is_none());
        if !free || self.tab_group(group).is_some() {
            return false;
        }
        for t in &mut self.tabs[start..start + members.len()] {
            t.group = Some(group);
        }
        self.groups.push(TabGroup { id: group, name, color, collapsed });
        self.settle_groups();
        true
    }

    /// Puts tab `id`, just reopened at strip position `at`, back into `group`
    /// if that is still there: at `at`, or the nearest place within it.
    pub fn rejoin_group(&mut self, id: TabId, group: GroupId, at: usize) -> bool {
        let Some(from) = self.index_of(id).filter(|&i| !self.tabs[i].pinned) else { return false };
        if self.tab_group(group).is_none() || self.tabs[from].group.is_some() {
            return false;
        }
        let tab = self.tabs.remove(from);
        let Some(run) = self.group_run(group) else {
            self.tabs.insert(from, tab);
            return false;
        };
        let at = self.past_splits(at.clamp(run.start, run.end));
        self.tabs.insert(at, Tab { group: Some(group), ..tab });
        self.settle_groups();
        true
    }

    /// Ctrl+Shift+PgUp/PgDn: one step for tab `id`. At its group's edge the
    /// step leaves the group; next to a group it joins it, or passes it when
    /// it is collapsed. False when nothing changes.
    pub fn step(&mut self, id: TabId, forward: bool) -> bool {
        let Some(from) = self.index_of(id) else { return false };
        // A pair steps as one.
        let unit = self.unit(from);
        let next = if forward { Some(unit.end) } else { unit.start.checked_sub(1) };
        let next = next.filter(|n| self.group(from).contains(n));
        let own = self.tabs[from].group;
        let other = next.and_then(|n| self.tabs[n].group);
        // Where the unit starts once it is past `n` tabs.
        let past = |n: usize| if forward { unit.start + n } else { unit.start - n };
        let (to, group) = match (own, next, other) {
            (Some(own), Some(n), Some(other)) if own == other => (past(self.unit(n).len()), Some(own)),
            (Some(_), _, _) => (unit.start, None),
            (None, _, Some(other)) => match self.group_run(other) {
                Some(run) if self.tab_group(other).is_some_and(|g| g.collapsed) => (past(run.len()), None),
                _ => (unit.start, Some(other)),
            },
            (None, Some(n), None) => (past(self.unit(n).len()), None),
            (None, None, None) => return false,
        };
        let moved = self.lift(unit);
        self.put(to, joined(moved, group));
        self.settle_groups();
        true
    }

    /// The group of a tab or pair dropped at strip positions `at` (it is there
    /// now): `wanted`, what the strip drew around it, when it touches that
    /// group or did not move; the group it landed inside; else none.
    pub(super) fn dropped_into(&self, at: Range<usize>, wanted: Option<GroupId>, stayed: bool) -> Option<GroupId> {
        let tab = self.tabs.get(at.start)?;
        if tab.pinned {
            return None;
        }
        let before = at.start.checked_sub(1).and_then(|i| self.tabs.get(i)?.group);
        let after = self.tabs.get(at.end).and_then(|t| t.group);
        if let Some(w) = wanted
            && (before == wanted || after == wanted || (stayed && tab.group == wanted))
        {
            return Some(w);
        }
        before.filter(|_| before == after)
    }

    /// Where a new tab of no group goes when `at` is asked for: not inside one.
    pub(super) fn past_groups(&self, at: usize) -> usize {
        let before = at.checked_sub(1).and_then(|i| self.tabs.get(i)?.group);
        match before {
            Some(g) if self.tabs.get(at).is_some_and(|t| t.group == Some(g)) => {
                self.group_run(g).map_or(at, |run| run.end)
            }
            _ => at,
        }
    }

    /// Drops the groups with no tab left, and shows the active tab's. Every
    /// change ends here, so the pairs are looked over too.
    pub(super) fn settle_groups(&mut self) {
        self.settle_splits();
        let tabs = &self.tabs;
        self.groups.retain(|g| tabs.iter().any(|t| t.group == Some(g.id)));
        let Some(group) = self.active.and_then(|id| self.get(id)).and_then(|t| t.group) else { return };
        if let Some(g) = self.tab_group_mut(group) {
            g.collapsed = false;
        }
    }
}

/// What `Tabs::lift` took out, as it goes back in: in `group`, and placed by
/// the user, so no longer the opener's.
fn joined(mut tabs: Vec<Tab>, group: Option<GroupId>) -> Vec<Tab> {
    for tab in &mut tabs {
        tab.group = group;
        tab.opener = None;
    }
    tabs
}

#[cfg(test)]
mod tests {
    use super::super::{Beside, Placement, Split};
    use super::*;

    /// What must hold after every change.
    fn check(t: &Tabs) {
        for g in &t.groups {
            let run = t.group_run(g.id).expect("a group has a tab");
            assert_eq!(t.group_members(g.id).len(), run.len(), "a group's tabs are next to each other");
        }
        assert_eq!(t.groups_in_order().count(), t.groups.len());
        for tab in t.iter() {
            assert!(tab.group().is_none_or(|g| t.tab_group(g).is_some()), "no tab of a group that is gone");
            assert!(!(tab.pinned() && tab.group().is_some()), "a pinned tab is in no group");
        }
        assert!(t.tabs.iter().skip(t.pinned_count()).all(|tab| !tab.pinned()));
        if let Some(active) = t.active() {
            assert!(!t.is_hidden(t.get(active).expect("the active tab is in the list")), "the active tab is shown");
        }
        assert_eq!(t.recent.len(), t.len());
        let mut paired = std::collections::BTreeSet::new();
        for split in &t.splits {
            let left = t.index_of(split.left).expect("a pair's tab is in the list");
            assert_eq!(t.index_of(split.right), Some(left + 1), "a pair's tabs are neighbours");
            let (a, b) = (&t.tabs[left], &t.tabs[left + 1]);
            assert!(!a.pinned() && !b.pinned(), "a pinned tab is in no pair");
            assert_eq!(a.group(), b.group(), "a pair is in one group or in none");
            assert!(paired.insert(split.left) && paired.insert(split.right), "a tab is in one pair");
        }
    }

    fn tabs(n: usize) -> (Tabs, Vec<TabId>) {
        let mut t = Tabs::new();
        let ids = (0..n).map(|_| t.add("about:blank", Placement::End)).collect();
        (t, ids)
    }

    fn order(t: &Tabs) -> Vec<TabId> {
        t.ids().collect()
    }

    /// A group under `n` with these tabs, the first one first.
    fn group(t: &mut Tabs, n: u32, members: &[TabId]) -> GroupId {
        let g = GroupId(n);
        assert!(t.new_group(g, members[0]));
        for &id in &members[1..] {
            assert!(t.add_to_group(id, g));
        }
        check(t);
        g
    }

    #[test]
    fn closing_beside_a_tab_takes_every_unpinned_one_there_hidden_ones_too() {
        let (mut t, id) = tabs(6);
        assert!(t.set_pinned(id[0], true) && t.set_pinned(id[1], true));
        let g = group(&mut t, 1000, &[id[3], id[4]]);
        assert!(t.set_collapsed(g, true));
        assert_eq!(t.beside(id[2], Beside::Others), [id[3], id[4], id[5]], "not the pinned ones");
        assert_eq!(t.beside(id[2], Beside::After), [id[3], id[4], id[5]], "hidden ones too");
        assert_eq!(t.beside(id[5], Beside::Others), [id[2], id[3], id[4]]);
        assert!(t.beside(id[5], Beside::After).is_empty(), "nothing to the right");
        assert_eq!(t.beside(id[0], Beside::Others), [id[2], id[3], id[4], id[5]], "from a pinned tab");
        assert_eq!(t.beside(id[0], Beside::After), [id[2], id[3], id[4], id[5]]);
        assert!(t.beside(999, Beside::Others).is_empty(), "no such tab");
        let (one, id) = tabs(1);
        assert!(one.beside(id[0], Beside::Others).is_empty(), "a window's only tab");
    }

    #[test]
    fn a_duplicate_sits_after_its_original_in_its_group_or_among_the_pinned() {
        let (mut t, id) = tabs(4);
        assert!(t.set_pinned(id[0], true));
        assert!(t.place_after(id[3], id[1]));
        assert_eq!(order(&t), [id[0], id[1], id[3], id[2]]);
        check(&t);
        let g = group(&mut t, 1000, &[id[1], id[3]]);
        assert!(t.place_after(id[2], id[1]), "into the group");
        assert_eq!(t.group_members(g), [id[1], id[2], id[3]]);
        check(&t);
        assert!(t.place_after(id[2], id[0]), "out of it, to a pinned one");
        assert_eq!(order(&t), [id[0], id[2], id[1], id[3]]);
        assert_eq!(t.pinned_count(), 2);
        assert_eq!(t.group_members(g), [id[1], id[3]]);
        check(&t);
        assert!(!t.place_after(id[1], id[1]), "itself");
        assert!(!t.place_after(999, id[1]) && !t.place_after(id[1], 999), "no such tab");
        assert_eq!(order(&t), [id[0], id[2], id[1], id[3]]);
    }

    #[test]
    fn a_groups_tabs_stay_together() {
        let (mut t, id) = tabs(5);
        let g = group(&mut t, 1000, &[id[1], id[3]]);
        assert_eq!(order(&t), [id[0], id[1], id[3], id[2], id[4]]);
        assert!(t.add_to_group(id[0], g), "from the left: to the start");
        assert_eq!(t.group_members(g), [id[0], id[1], id[3]]);
        assert!(!t.add_to_group(id[0], g), "there already");
        assert!(!t.add_to_group(id[2], GroupId(7)), "no such group");

        // A new group out of the middle of another one goes after it.
        let h = GroupId(1001);
        assert!(t.new_group(h, id[1]));
        check(&t);
        assert_eq!(order(&t), [id[0], id[3], id[1], id[2], id[4]]);
        assert_eq!(t.tab_group(g).expect("g").color, GroupColor::Grey);
        assert_eq!(t.tab_group(h).expect("h").color, GroupColor::Blue, "a colour no group has");
        assert!(!t.new_group(h, id[2]), "an id in use");

        // Taken out of the start it stays; out of the middle it goes after.
        assert!(t.add_to_group(id[2], g));
        assert_eq!(t.group_members(g), [id[0], id[3], id[2]]);
        assert!(t.remove_from_group(id[0]));
        assert_eq!(order(&t)[0], id[0]);
        assert!(t.add_to_group(id[0], g));
        assert!(t.remove_from_group(id[3]));
        assert_eq!(order(&t), [id[0], id[2], id[3], id[1], id[4]]);
        assert!(!t.remove_from_group(id[4]), "in no group");
        check(&t);

        assert!(t.ungroup(g));
        assert!(!t.ungroup(g));
        assert!(t.tab_group(g).is_none() && t.get(id[0]).expect("tab").group().is_none());
        check(&t);
    }

    #[test]
    fn a_page_opens_into_its_group_and_a_new_tab_does_not() {
        let (mut t, id) = tabs(3);
        let g = group(&mut t, 1000, &[id[0], id[1]]);
        let popup = t.add("about:blank", Placement::OpenedBy(id[0]));
        assert_eq!(t.get(popup).expect("tab").group(), Some(g));
        let second = t.add("about:blank", Placement::OpenedBy(id[0]));
        assert_eq!(order(&t), [id[0], id[1], popup, second, id[2]], "at the end of the group");
        let end = t.add("about:blank", Placement::End);
        assert_eq!(t.get(end).expect("tab").group(), None);
        let into = t.add("about:blank", Placement::At(1));
        assert_eq!(t.get(into).expect("tab").group(), None);
        assert_eq!(t.index_of(into), t.group_run(g).map(|run| run.end), "past the group, not inside it");
        check(&t);
    }

    #[test]
    fn a_collapsed_group_is_passed_over_and_opens_for_the_active_tab() {
        let (mut t, id) = tabs(4);
        let g = group(&mut t, 1000, &[id[1], id[2]]);
        assert!(t.activate(id[1]));
        assert!(!t.set_collapsed(g, true), "not with the active tab in it");
        assert_eq!(t.shown_outside(g), Some(id[3]), "the next one after the group");
        assert!(t.activate(id[0]));
        assert!(t.set_collapsed(g, true));
        check(&t);

        assert_eq!(t.cycle(1), Some(id[3]));
        assert_eq!(t.cycle(-1), Some(id[3]));
        // By use: id[1] was used after id[2] and id[3], but is hidden.
        assert_eq!(t.walk(false), Some(id[3]));
        assert_eq!(t.walk(false), Some(id[0]));
        t.commit_walk();
        check(&t);

        assert!(t.activate(id[2]), "tab search, Ctrl+3, an extension");
        assert!(!t.tab_group(g).expect("g").collapsed);
        check(&t);
    }

    #[test]
    fn closing_goes_to_a_shown_tab_and_the_last_member_takes_the_group() {
        let (mut t, id) = tabs(4);
        let g = group(&mut t, 1000, &[id[2], id[3]]);
        assert!(t.activate(id[1]));
        assert!(t.set_collapsed(g, true));
        assert!(t.close(id[1]));
        assert_eq!(t.active(), Some(id[0]), "the right one is hidden");
        assert!(t.tab_group(g).expect("g").collapsed);
        // Nothing else to show: the group opens.
        assert!(t.close(id[0]));
        assert!(!t.tab_group(g).expect("g").collapsed);
        check(&t);
        assert!(t.close(id[2]));
        assert!(t.tab_group(g).is_some());
        assert!(t.close(id[3]));
        assert!(t.tab_group(g).is_none());
        check(&t);
    }

    #[test]
    fn pinning_and_moving_to_another_window_leave_the_group() {
        let (mut t, id) = tabs(3);
        let g = group(&mut t, 1000, &[id[0], id[1], id[2]]);
        assert!(t.set_pinned(id[1], true));
        assert_eq!(t.get(id[1]).expect("tab").group(), None);
        assert!(!t.new_group(GroupId(1001), id[1]) && !t.add_to_group(id[1], g));
        check(&t);
        assert!(t.set_pinned(id[1], false));
        check(&t);
        let taken = t.take(id[0]).expect("tab");
        let mut other = Tabs::new();
        assert!(other.adopt(taken));
        assert_eq!(other.get(id[0]).expect("tab").group(), None);
        check(&other);
        check(&t);
    }

    #[test]
    fn a_drop_joins_and_leaves_groups() {
        let (mut t, id) = tabs(5);
        let g = group(&mut t, 1000, &[id[1], id[2]]);
        // Between two of its tabs.
        assert!(t.move_to(id[4], 2, Some(g)));
        assert_eq!(t.group_members(g), [id[1], id[4], id[2]]);
        // Far from it, whatever the strip says.
        assert!(t.move_to(id[4], 4, Some(g)));
        assert_eq!(t.get(id[4]).expect("tab").group(), None);
        // Dropped between members with no group said: still inside.
        assert!(t.move_to(id[4], 2, None));
        assert_eq!(t.get(id[4]).expect("tab").group(), Some(g));
        assert!(t.move_to(id[4], 4, None));
        // Just after the last one: outside, unless it was in.
        assert!(!t.move_to(id[3], 3, None));
        assert!(t.move_to(id[3], 3, Some(g)), "after the chip or next to a member");
        assert!(!t.move_to(id[3], 3, Some(g)), "nothing changes");
        // The first tab dragged left of its chip stays at its index.
        assert!(t.move_to(id[1], 1, None));
        assert_eq!(t.get(id[1]).expect("tab").group(), None);
        check(&t);
        // A group of one stays one when the tab is put back.
        let h = group(&mut t, 1001, &[id[0]]);
        assert!(!t.move_to(id[0], 0, Some(h)));
        assert!(t.move_to(id[0], 4, Some(h)));
        assert!(t.tab_group(h).is_none());
        check(&t);
    }

    #[test]
    fn a_group_moves_whole_and_lands_in_no_other() {
        let (mut t, id) = tabs(8);
        assert!(t.set_pinned(id[0], true));
        let g = group(&mut t, 1000, &[id[1], id[2]]);
        let h = group(&mut t, 1001, &[id[4], id[5]]);
        assert!(t.join(id[6], id[7]));
        assert!(t.activate(id[3]) && t.set_collapsed(g, true));
        for (to, why) in
            [(0, "before the pinned tab"), (1, "where it is"), (7, "past the end"), (usize::MAX, "far past")]
        {
            assert!(!t.move_group(g, to), "{why}");
        }
        assert!(!t.move_group(GroupId(7), 2), "no such group");
        assert_eq!(order(&t), id);

        assert!(t.move_group(g, 2), "past one tab");
        assert_eq!(order(&t), [id[0], id[3], id[1], id[2], id[4], id[5], id[6], id[7]]);
        check(&t);
        assert!(t.move_group(g, 3), "asked for inside the other group: after it");
        assert_eq!(order(&t), [id[0], id[3], id[4], id[5], id[1], id[2], id[6], id[7]]);
        check(&t);
        assert!(t.move_group(g, 5), "asked for between a pair: after it");
        assert_eq!(order(&t), [id[0], id[3], id[4], id[5], id[6], id[7], id[1], id[2]]);
        check(&t);
        assert!(t.move_group(g, 5), "and back before it");
        assert_eq!(order(&t), [id[0], id[3], id[4], id[5], id[1], id[2], id[6], id[7]]);
        check(&t);
        assert!(t.move_group(g, 3), "back before the other group");
        assert_eq!(order(&t), [id[0], id[3], id[1], id[2], id[4], id[5], id[6], id[7]]);
        assert!(t.move_group(h, 1), "to the first place after the pinned tab");
        assert_eq!(order(&t), [id[0], id[4], id[5], id[3], id[1], id[2], id[6], id[7]]);
        check(&t);
        assert_eq!((t.group_members(g), t.group_members(h)), (vec![id[1], id[2]], vec![id[4], id[5]]));
        assert!(t.tab_group(g).expect("g").collapsed, "as it was");
        assert_eq!(t.active(), Some(id[3]));
        assert!(t.partner(id[6]) == Some(id[7]), "the pair stays one");
    }

    #[test]
    fn a_pair_moves_with_its_group() {
        let (mut t, id) = tabs(4);
        let g = group(&mut t, 1000, &[id[0], id[1], id[2]]);
        assert!(t.join(id[1], id[2]));
        assert!(t.move_group(g, 1));
        assert_eq!(order(&t), [id[3], id[0], id[1], id[2]]);
        assert_eq!(t.partner(id[1]), Some(id[2]));
        check(&t);
    }

    #[test]
    fn closing_the_active_tab_stays_in_its_group() {
        let (mut t, id) = tabs(6);
        let g = group(&mut t, 1000, &[id[1], id[2], id[3], id[4]]);
        assert!(t.activate(id[3]));
        assert!(t.close(id[3]));
        assert_eq!(t.active(), Some(id[4]), "the one to its right");
        assert!(t.close(id[4]));
        assert_eq!(t.active(), Some(id[2]), "the last one: the one before it, not the tab after the group");
        assert!(t.close(id[2]));
        assert_eq!(t.active(), Some(id[1]));
        assert!(t.close(id[1]));
        assert!(t.tab_group(g).is_none());
        assert_eq!(t.active(), Some(id[5]), "the group is gone: as with any tab");
        check(&t);
        // A tab of no group goes on as before, into a group too.
        let h = group(&mut t, 1001, &[id[5]]);
        assert!(t.activate(id[0]) && t.close(id[0]));
        assert_eq!(t.active(), t.group_members(h).first().copied());
        check(&t);
    }

    #[test]
    fn a_groups_last_tab_leaves_without_moving() {
        let (mut t, id) = tabs(4);
        let g = group(&mut t, 1000, &[id[2], id[3]]);
        // At the list's end there is nowhere further to drag it.
        assert!(t.move_to(id[3], 3, None));
        assert_eq!(t.get(id[3]).expect("tab").group(), None);
        assert_eq!(t.group_members(g), [id[2]]);
        assert_eq!(order(&t), id);
        check(&t);
        // The only member takes its group with it.
        assert!(t.move_to(id[2], 2, None));
        assert!(t.tab_group(g).is_none());
        assert_eq!(order(&t), id);
        check(&t);
    }

    #[test]
    fn a_keyboard_step_enters_and_leaves_groups() {
        let (mut t, id) = tabs(4);
        let g = group(&mut t, 1000, &[id[1], id[2]]);
        assert!(t.step(id[0], true), "into the group");
        assert_eq!(t.group_members(g), [id[0], id[1], id[2]]);
        assert!(t.step(id[0], true), "within it");
        assert_eq!(order(&t), [id[1], id[0], id[2], id[3]]);
        assert!(t.step(id[0], true));
        assert!(t.step(id[0], true), "out of its end");
        assert_eq!(t.get(id[0]).expect("tab").group(), None);
        assert_eq!(order(&t), [id[1], id[2], id[0], id[3]]);
        assert!(t.activate(id[3]));
        assert!(t.set_collapsed(g, true));
        assert!(t.step(id[0], false), "past a collapsed group");
        assert_eq!(order(&t), [id[0], id[1], id[2], id[3]]);
        assert!(t.step(id[0], true));
        assert_eq!(order(&t), [id[1], id[2], id[0], id[3]]);
        assert!(!t.step(id[3], true), "the end of the strip");
        check(&t);
    }

    #[test]
    fn a_group_is_restored_or_rejoined_only_when_it_can_be() {
        let (mut t, id) = tabs(4);
        assert!(t.set_pinned(id[0], true));
        let g = GroupId(1000);
        let name = GroupName::lossy("work");
        for bad in [&[][..], &[id[0], id[1]], &[id[1], id[3]], &[id[2], id[1]], &[id[3], 999], &[999]] {
            assert!(!t.restore_group(g, name.clone(), GroupColor::Red, true, bad), "{bad:?}");
        }
        assert!(t.restore_group(g, name.clone(), GroupColor::Red, true, &[id[1], id[2]]));
        assert!(t.tab_group(g).expect("g").collapsed);
        assert!(!t.restore_group(GroupId(1001), name, GroupColor::Red, false, &[id[2], id[3]]), "taken");
        check(&t);

        let back = t.add("about:blank", Placement::At(9));
        assert!(t.rejoin_group(back, g, 9), "as near as the group allows");
        assert_eq!(t.group_members(g), [id[1], id[2], back]);
        let early = t.add("about:blank", Placement::At(0));
        assert!(t.rejoin_group(early, g, 2));
        assert_eq!(t.group_members(g), [id[1], early, id[2], back]);
        assert!(!t.rejoin_group(id[3], GroupId(5), 0), "a group that is gone");
        check(&t);
    }

    #[test]
    fn names_are_bounded() {
        let long = "x".repeat(MAX_GROUP_NAME + 1);
        assert_eq!(GroupName::new(&long), None);
        assert_eq!(GroupName::new("a\nb"), None);
        assert_eq!(GroupName::new("  a b ").map(|n| n.as_str().to_owned()), Some("a b".into()));
        assert_eq!(GroupName::new(&"ş".repeat(MAX_GROUP_NAME)).map(|n| n.as_str().chars().count()), Some(64));
        assert_eq!(GroupName::lossy(&long).as_str().len(), MAX_GROUP_NAME);
        assert_eq!(GroupName::lossy("a\u{0}\tb").as_str(), "ab");
        for c in GroupColor::ALL {
            assert_eq!(GroupColor::parse(c.name()), Some(c));
        }
        assert_eq!(GroupColor::parse("Grey"), None);
    }

    #[test]
    fn a_name_drops_bidi_controls_and_may_not_be_invisible() {
        for (typed, kept) in [
            ("a\u{202E}b", "ab"),
            ("\u{200F} work \u{2069}", "work"),
            ("\u{061C}\u{200E}", ""),
            ("\u{200B}", ""),
            (" \u{200C}\u{200D} \u{FEFF}\u{3164}\u{2800} ", ""),
            // The joiners inside a name stay: Persian and joined emoji need them.
            ("\u{645}\u{6CC}\u{200C}\u{62E}", "\u{645}\u{6CC}\u{200C}\u{62E}"),
            ("\u{1F468}\u{200D}\u{1F469}", "\u{1F468}\u{200D}\u{1F469}"),
        ] {
            assert_eq!(GroupName::new(typed).map(|n| n.as_str().to_owned()), Some(kept.to_owned()), "{typed:?}");
            assert_eq!(GroupName::lossy(typed).as_str(), kept, "{typed:?}");
        }
        // Dropped characters do not count towards the length.
        let full = "a".repeat(MAX_GROUP_NAME);
        let typed = GroupName::new(&format!("\u{202E}{full}\u{202C}"));
        assert_eq!(typed, Some(GroupName::lossy(&full)));
        assert_eq!(GroupName::new(&format!("{full}b")), None);
    }

    #[test]
    fn an_unnamed_group_is_shown_by_its_colour() {
        let (mut t, id) = tabs(2);
        let g = group(&mut t, 1000, &[id[1]]);
        assert!(t.set_group_color(g, GroupColor::Blue));
        assert_eq!(t.tab_group(g).map(|g| g.shown_name().into_owned()).as_deref(), Some("Unnamed group (Blue)"));
        assert!(t.to_json().contains(r#""name":"Unnamed group (Blue)""#), "{}", t.to_json());
        assert!(t.set_group_name(g, GroupName::lossy("Work")));
        assert_eq!(t.tab_group(g).map(|g| g.shown_name().into_owned()).as_deref(), Some("Work"));
    }

    #[test]
    fn json_names_the_groups_only_when_there_are_some() {
        let (mut t, id) = tabs(2);
        assert!(!t.to_json().contains("group"));
        let g = group(&mut t, 1000, &[id[1]]);
        assert!(t.set_group_name(g, GroupName::lossy("<a\"")));
        assert!(t.set_group_color(g, GroupColor::Cyan));
        let json = t.to_json();
        let want = r#""group":1000}],"groups":[{"id":1000,"name":"\u003ca\"","color":"cyan","collapsed":false}]}"#;
        assert!(json.ends_with(want), "{json}");
        serde_json::from_str::<serde_json::Value>(&json).expect("valid JSON");
    }

    /// Every operation in a fixed, mixed-up order: the rules hold after each.
    #[test]
    fn the_rules_hold_under_any_order_of_changes() {
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let (mut t, _) = tabs(6);
        let mut ids = TabIds { next: 10_000 };
        for _ in 0..20_000 {
            let tab = t.nth(next(t.len())).unwrap_or(0);
            let other = t.nth(next(t.len())).unwrap_or(0);
            let g = t.groups.get(next(t.groups.len())).map_or(GroupId(1), |g| g.id);
            let to = next(t.len() + 1);
            // Moving tabs about never takes a pair apart: only closing,
            // pinning, taking out, joining and separating do.
            let pairs = t.splits.clone();
            let mut keeps_pairs = true;
            match next(22) {
                0 => drop(t.new_group(ids.next_group(), tab)),
                1 => drop(t.add_to_group(tab, g)),
                2 => drop(t.remove_from_group(tab)),
                3 => drop(t.ungroup(g)),
                4 => drop(t.set_collapsed(g, next(2) == 0)),
                5 => drop(t.activate(tab)),
                6 => drop(t.walk(next(2) == 0)),
                7 => t.commit_walk(),
                8 => {
                    keeps_pairs = false;
                    t.set_pinned(tab, next(3) == 0);
                }
                9 => drop(t.move_to(tab, to, (next(2) == 0).then_some(g))),
                10 => drop(t.step(tab, next(2) == 0)),
                11 if t.len() > 1 => {
                    keeps_pairs = false;
                    t.close(tab);
                }
                12 if t.len() < 12 => drop(t.add("about:blank", Placement::OpenedBy(other))),
                13 if t.len() < 12 => drop(t.add("about:blank", Placement::At(to))),
                14 if t.len() < 12 => {
                    let back = t.add("about:blank", Placement::At(to));
                    t.rejoin_group(back, g, to);
                }
                15 if t.len() > 1 => {
                    keeps_pairs = false;
                    if let Some(taken) = t.take(tab) {
                        assert!(t.adopt(taken));
                    }
                }
                16 => drop(t.cycle(1).map(|id| t.activate(id))),
                17 => {
                    keeps_pairs = false;
                    t.join(tab, other);
                }
                18 => {
                    keeps_pairs = false;
                    t.separate(tab);
                }
                19 => drop(t.swap_sides(tab)),
                20 if t.len() < 12 => {
                    let copy = t.add("about:blank", Placement::End);
                    t.place_after(copy, tab);
                }
                _ => drop(t.add_to_group(tab, g)),
            }
            check(&t);
            if keeps_pairs {
                let halves = |s: &Split| (s.left.min(s.right), s.left.max(s.right));
                let now: Vec<_> = t.splits.iter().map(halves).collect();
                assert!(pairs.iter().all(|p| now.contains(&halves(p))), "a move took a pair apart");
            }
        }
    }
}
