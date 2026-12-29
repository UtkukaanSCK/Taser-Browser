//! Split view: two tabs of one window side by side.
//!
//! A pair is two neighbours in the strip, neither pinned, both in the same
//! group or both in none, and a tab is in one pair at most. Every change of
//! `Tabs` keeps that: a new or moved tab goes past a pair it would have come
//! between, a pair moves as one, and closing, pinning or taking out either
//! half separates them.

use super::{Tab, TabId, Tabs};
use std::ops::Range;

/// The left pane's share of the width of the two panes, in thousandths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ratio(u16);

impl Ratio {
    /// Neither pane is ever less than this share.
    pub const MIN: u16 = 150;
    pub const MAX: u16 = 850;
    pub const HALF: Self = Self(500);

    /// `permille`, brought between `MIN` and `MAX`.
    pub fn new(permille: u16) -> Self {
        Self(permille.clamp(Self::MIN, Self::MAX))
    }

    pub fn permille(self) -> u16 {
        self.0
    }
}

impl Default for Ratio {
    fn default() -> Self {
        Self::HALF
    }
}

/// A half that takes the keyboard without a press this many times, with the
/// user never going to it, has its pair separated, so that a page cannot keep
/// fighting for the keyboard however slowly it does so.
const GRABS: u8 = 3;

/// A pair: `right` is the tab after `left` in the strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Split {
    pub left: TabId,
    pub right: TabId,
    pub ratio: Ratio,
}

impl Split {
    /// Whether `id` is one of the two.
    pub fn holds(&self, id: TabId) -> bool {
        self.left == id || self.right == id
    }

    /// The half that is not `id`.
    pub fn other(&self, id: TabId) -> TabId {
        if self.left == id { self.right } else { self.left }
    }
}

impl Tabs {
    /// The pair tab `id` is in.
    pub fn split_of(&self, id: TabId) -> Option<Split> {
        self.splits.iter().find(|s| s.holds(id)).copied()
    }

    /// The other half of tab `id`'s pair.
    pub fn partner(&self, id: TabId) -> Option<TabId> {
        self.split_of(id).map(|s| s.other(id))
    }

    /// Whether tab `id` may be half of a pair.
    pub fn can_split(&self, id: TabId) -> bool {
        self.get(id).is_some_and(|t| !t.pinned)
    }

    /// Joins `left` and `right` half and half. `right` moves to just after
    /// `left` and into its group. A pair either of them was in comes apart.
    /// False, and nothing changes, for the same tab twice, an unknown or
    /// pinned one, or two that are a pair already.
    pub fn join(&mut self, left: TabId, right: TabId) -> bool {
        if left == right || !self.can_split(left) || !self.can_split(right) || self.partner(left) == Some(right) {
            return false;
        }
        self.separate(left);
        self.separate(right);
        let Some(from) = self.index_of(right) else { return false };
        let mut tab = self.tabs.remove(from);
        let Some(at) = self.index_of(left) else {
            // Not reached: `left` is another tab, and it is in the list.
            self.tabs.insert(from, tab);
            return false;
        };
        tab.group = self.tabs[at].group;
        tab.opener = None;
        self.tabs.insert(at + 1, tab);
        self.forget_grabs(left);
        self.forget_grabs(right);
        self.splits.push(Split { left, right, ratio: Ratio::HALF });
        self.settle_groups();
        true
    }

    /// Tab `id` took the keyboard without a press. True when that is once too
    /// often for its pair to stay: the third time since it was joined or the
    /// user last went to it. A tab in no pair is not counted.
    pub fn note_grab(&mut self, id: TabId) -> bool {
        if self.split_of(id).is_none() {
            return false;
        }
        let Some(tab) = self.get_mut(id) else { return false };
        tab.grabs = tab.grabs.saturating_add(1);
        tab.grabs >= GRABS
    }

    /// The user has gone to tab `id`: what its page did before is forgotten.
    pub fn forget_grabs(&mut self, id: TabId) {
        if let Some(tab) = self.get_mut(id) {
            tab.grabs = 0;
        }
    }

    /// How often `note_grab` has counted tab `id` since it was last forgotten.
    #[cfg(any(test, feature = "selftest"))]
    pub fn grabs(&self, id: TabId) -> u8 {
        self.get(id).map_or(0, |t| t.grabs)
    }

    /// Takes tab `id`'s pair apart; both tabs stay where they are. False when
    /// it has none.
    pub fn separate(&mut self, id: TabId) -> bool {
        let before = self.splits.len();
        self.splits.retain(|s| !s.holds(id));
        self.splits.len() != before
    }

    /// Swaps the halves of tab `id`'s pair. The divider stays where it is.
    pub fn swap_sides(&mut self, id: TabId) -> bool {
        let Some(split) = self.split_of(id) else { return false };
        let Some(at) = self.index_of(split.left) else { return false };
        if at + 1 >= self.tabs.len() {
            return false;
        }
        self.tabs.swap(at, at + 1);
        for s in self.splits.iter_mut().filter(|s| s.holds(id)) {
            (s.left, s.right) = (s.right, s.left);
        }
        true
    }

    /// Moves the divider of tab `id`'s pair. True if it moved.
    pub fn set_ratio(&mut self, id: TabId, ratio: Ratio) -> bool {
        let Some(s) = self.splits.iter_mut().find(|s| s.holds(id)) else { return false };
        let moved = s.ratio != ratio;
        s.ratio = ratio;
        moved
    }

    /// Joins two tabs that are a pair's neighbours already, in that order:
    /// how a saved session's pair comes back. False, and nothing changes,
    /// when they cannot be one.
    pub fn restore_split(&mut self, left: TabId, right: TabId, ratio: Ratio) -> bool {
        if self.split_of(left).is_some() || self.split_of(right).is_some() {
            return false;
        }
        self.splits.push(Split { left, right, ratio });
        let pairs = self.splits.len();
        self.settle_splits();
        self.splits.len() == pairs
    }

    /// The strip positions of the tab at `i` and its other half: what moves as
    /// one.
    pub(super) fn unit(&self, i: usize) -> Range<usize> {
        let pair = self.tabs.get(i).and_then(|t| self.split_of(t.id));
        match pair.and_then(|s| self.index_of(s.left)) {
            Some(start) if start + 2 <= self.tabs.len() => start..start + 2,
            _ => i..i + 1,
        }
    }

    /// Whether position `at` is between the halves of a pair.
    fn splits_a_pair(&self, at: usize) -> bool {
        let before = at.checked_sub(1).and_then(|i| self.tabs.get(i));
        before.is_some_and(|b| self.splits.iter().any(|s| s.left == b.id))
    }

    /// Where a tab goes when `at` is asked for: not inside a pair.
    pub(super) fn past_splits(&self, at: usize) -> usize {
        if self.splits_a_pair(at) { at + 1 } else { at }
    }

    /// `past_splits` for something moving: past the pair the way it was going.
    pub(super) fn past_splits_moving(&self, at: usize, forward: bool) -> usize {
        match (self.splits_a_pair(at), forward) {
            (false, _) => at,
            (true, true) => at + 1,
            (true, false) => at - 1,
        }
    }

    /// Takes the unit of the tab at `i` out of the list, to be put back.
    pub(super) fn lift(&mut self, unit: Range<usize>) -> Vec<Tab> {
        self.tabs.drain(unit).collect()
    }

    /// Puts what `lift` took out at position `at`.
    pub(super) fn put(&mut self, at: usize, unit: Vec<Tab>) {
        self.tabs.splice(at..at, unit);
    }

    /// Forgets the pairs that are pairs no longer. Every change keeps them
    /// whole itself; this is what holds if one does not.
    pub(super) fn settle_splits(&mut self) {
        let tabs = &self.tabs;
        self.splits.retain(|s| {
            tabs.windows(2).any(|w| {
                let (a, b) = (&w[0], &w[1]);
                a.id == s.left && b.id == s.right && !a.pinned && !b.pinned && a.group == b.group
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::Placement;
    use super::*;
    use crate::tabs::GroupId;

    fn tabs(n: usize) -> (Tabs, Vec<TabId>) {
        let mut t = Tabs::new();
        let ids = (0..n).map(|_| t.add("about:blank", Placement::End)).collect();
        (t, ids)
    }

    fn order(t: &Tabs) -> Vec<TabId> {
        t.ids().collect()
    }

    fn pair(t: &Tabs, id: TabId) -> Option<(TabId, TabId)> {
        t.split_of(id).map(|s| (s.left, s.right))
    }

    #[test]
    fn a_ratio_is_never_outside_what_leaves_both_panes_usable() {
        assert_eq!(Ratio::new(0).permille(), Ratio::MIN);
        assert_eq!(Ratio::new(u16::MAX).permille(), Ratio::MAX);
        assert_eq!(Ratio::new(500), Ratio::HALF);
        assert_eq!(Ratio::default(), Ratio::HALF);
        assert_eq!(Ratio::new(321).permille(), 321);
    }

    #[test]
    fn joining_puts_the_other_tab_on_the_right_and_leaves_the_active_one() {
        let (mut t, id) = tabs(4);
        assert!(t.join(id[0], id[2]));
        assert_eq!(order(&t), [id[0], id[2], id[1], id[3]]);
        assert_eq!(pair(&t, id[2]), Some((id[0], id[2])));
        assert_eq!(t.partner(id[0]), Some(id[2]));
        assert_eq!(t.active(), Some(id[0]));
        assert!(!t.join(id[0], id[2]) && !t.join(id[2], id[0]), "a pair already");
        assert!(!t.join(id[1], id[1]), "itself");
        assert!(!t.join(id[1], 999) && !t.join(999, id[1]), "no such tab");
    }

    #[test]
    fn the_third_grab_of_a_half_is_one_too_many_however_far_apart() {
        let (mut t, id) = tabs(3);
        assert!(!t.note_grab(id[1]), "in no pair");
        assert!(t.join(id[0], id[1]));
        assert!(!t.note_grab(id[1]) && !t.note_grab(id[1]));
        assert!(t.note_grab(id[1]), "the third");
        assert!(t.note_grab(id[1]), "and each one after it");
        assert_eq!(t.grabs(id[0]), 0, "each half has its own count");
        assert!(!t.note_grab(id[2]) && t.grabs(id[2]) == 0, "in no pair");
    }

    #[test]
    fn going_to_a_half_or_joining_it_anew_starts_its_count_again() {
        let (mut t, id) = tabs(3);
        assert!(t.join(id[0], id[1]));
        assert!(!t.note_grab(id[1]) && !t.note_grab(id[1]));
        t.forget_grabs(id[1]);
        assert!(!t.note_grab(id[1]) && !t.note_grab(id[1]));
        // Apart and together again.
        assert!(t.separate(id[0]) && t.join(id[0], id[1]));
        assert_eq!(t.grabs(id[1]), 0);
        // With another tab.
        assert!(!t.note_grab(id[1]));
        assert!(t.join(id[1], id[2]));
        assert_eq!(t.grabs(id[1]), 0);
    }

    #[test]
    fn a_tab_from_before_moves_to_the_right_of_the_one_it_joins() {
        let (mut t, id) = tabs(3);
        assert!(t.join(id[2], id[0]));
        assert_eq!(order(&t), [id[1], id[2], id[0]]);
        assert_eq!(pair(&t, id[0]), Some((id[2], id[0])));
    }

    #[test]
    fn joining_takes_the_group_of_the_left_tab() {
        let (mut t, id) = tabs(4);
        let (a, b) = (GroupId(1), GroupId(2));
        assert!(t.new_group(a, id[0]) && t.new_group(b, id[3]));
        assert!(t.join(id[0], id[3]));
        assert_eq!(t.get(id[3]).expect("there").group(), Some(a));
        assert!(t.tab_group(b).is_none(), "the group it left had only it");
    }

    #[test]
    fn a_pinned_tab_is_not_joined_and_pinning_a_half_separates() {
        let (mut t, id) = tabs(3);
        assert!(t.set_pinned(id[0], true));
        assert!(!t.join(id[0], id[1]) && !t.join(id[1], id[0]));
        assert!(t.join(id[1], id[2]));
        assert!(t.set_pinned(id[2], true));
        assert_eq!(t.split_of(id[1]), None);
        assert_eq!(order(&t), [id[0], id[2], id[1]]);
    }

    #[test]
    fn joining_again_comes_apart_from_the_old_partner() {
        let (mut t, id) = tabs(4);
        assert!(t.join(id[0], id[1]) && t.join(id[2], id[3]));
        assert!(t.join(id[0], id[2]));
        assert_eq!(pair(&t, id[0]), Some((id[0], id[2])));
        assert_eq!(t.split_of(id[1]), None);
        assert_eq!(t.split_of(id[3]), None);
        assert_eq!(order(&t), [id[0], id[2], id[1], id[3]]);
    }

    #[test]
    fn closing_a_half_leaves_the_other_active_and_alone() {
        let (mut t, id) = tabs(4);
        assert!(t.join(id[1], id[2]));
        assert!(t.activate(id[2]));
        assert!(t.close(id[2]));
        assert_eq!(t.active(), Some(id[1]), "the other half, not the tab to the right");
        assert_eq!(t.split_of(id[1]), None);

        assert!(t.join(id[1], id[3]));
        assert!(t.activate(id[0]));
        assert!(t.close(id[3]));
        assert_eq!(t.active(), Some(id[0]), "a pair not looked at changes nothing");
        assert_eq!(t.split_of(id[1]), None);
    }

    #[test]
    fn nothing_new_comes_between_a_pair() {
        let (mut t, id) = tabs(3);
        assert!(t.join(id[0], id[1]));
        let at = t.add("about:blank", Placement::At(1));
        assert_eq!(order(&t), [id[0], id[1], at, id[2]]);
        assert!(t.place_after(at, id[0]));
        assert_eq!(order(&t), [id[0], id[1], at, id[2]], "a duplicate goes after the pair");
        assert_eq!(pair(&t, id[0]), Some((id[0], id[1])));
    }

    #[test]
    fn a_pair_moves_as_one() {
        let (mut t, id) = tabs(4);
        assert!(t.join(id[0], id[1]));
        assert!(t.move_to(id[0], 2, None));
        assert_eq!(order(&t), [id[2], id[3], id[0], id[1]]);
        assert!(t.move_to(id[1], 1, None));
        assert_eq!(order(&t), [id[0], id[1], id[2], id[3]]);
        assert!(t.step(id[1], true));
        assert_eq!(order(&t), [id[2], id[0], id[1], id[3]]);
        assert!(t.step(id[0], false));
        assert_eq!(order(&t), [id[0], id[1], id[2], id[3]]);
        assert!(!t.step(id[0], false), "at the start");
        assert_eq!(pair(&t, id[0]), Some((id[0], id[1])));
    }

    #[test]
    fn a_tab_moved_into_a_pair_passes_it() {
        let (mut t, id) = tabs(3);
        assert!(t.join(id[1], id[2]));
        assert!(t.move_to(id[0], 1, None));
        assert_eq!(order(&t), [id[1], id[2], id[0]]);
        assert!(t.move_to(id[0], 1, None));
        assert_eq!(order(&t), [id[0], id[1], id[2]]);
        assert!(t.step(id[0], true));
        assert_eq!(order(&t), [id[1], id[2], id[0]]);
    }

    #[test]
    fn group_changes_take_both_halves() {
        let (mut t, id) = tabs(4);
        assert!(t.join(id[1], id[2]));
        let g = GroupId(1);
        assert!(t.new_group(g, id[2]));
        assert_eq!(t.group_members(g), [id[1], id[2]]);
        assert!(t.add_to_group(id[0], g));
        assert!(t.remove_from_group(id[1]));
        assert_eq!(t.group_members(g), [id[0]]);
        assert_eq!(order(&t), [id[0], id[1], id[2], id[3]]);
        assert!(t.add_to_group(id[1], g));
        assert_eq!(t.group_members(g), [id[0], id[1], id[2]]);
        assert_eq!(pair(&t, id[1]), Some((id[1], id[2])));
    }

    #[test]
    fn swapping_changes_sides_and_keeps_the_divider() {
        let (mut t, id) = tabs(3);
        assert!(t.join(id[0], id[1]));
        assert!(t.set_ratio(id[1], Ratio::new(300)));
        assert!(!t.set_ratio(id[0], Ratio::new(300)), "there already");
        assert!(t.swap_sides(id[0]));
        assert_eq!(order(&t), [id[1], id[0], id[2]]);
        let split = t.split_of(id[0]).expect("a pair still");
        assert_eq!((split.left, split.right, split.ratio), (id[1], id[0], Ratio::new(300)));
        assert!(!t.swap_sides(id[2]) && !t.set_ratio(id[2], Ratio::HALF));
    }

    #[test]
    fn a_tab_moved_to_another_window_comes_apart_first() {
        let (mut t, id) = tabs(3);
        assert!(t.join(id[0], id[1]));
        let taken = t.take(id[0]).expect("there");
        assert_eq!(t.split_of(id[1]), None);
        let (mut other, _) = tabs(0);
        assert!(other.adopt(taken));
        assert_eq!(other.split_of(id[0]), None);
    }

    #[test]
    fn only_neighbours_that_can_be_a_pair_come_back_as_one() {
        let (mut t, id) = tabs(5);
        assert!(t.set_pinned(id[0], true));
        assert!(t.new_group(GroupId(1), id[4]));
        assert!(!t.restore_split(id[0], id[1], Ratio::HALF), "one is pinned");
        assert!(!t.restore_split(id[1], id[3], Ratio::HALF), "not neighbours");
        assert!(!t.restore_split(id[2], id[1], Ratio::HALF), "the wrong way round");
        assert!(!t.restore_split(id[2], id[2], Ratio::HALF), "one tab");
        assert!(!t.restore_split(id[3], id[4], Ratio::HALF), "two groups");
        assert!(!t.restore_split(id[1], 999, Ratio::HALF), "no such tab");
        assert!(t.restore_split(id[1], id[2], Ratio::new(200)));
        assert!(!t.restore_split(id[2], id[3], Ratio::HALF), "one is taken");
        assert_eq!(t.split_of(id[2]).map(|s| s.ratio), Some(Ratio::new(200)));
    }
}
