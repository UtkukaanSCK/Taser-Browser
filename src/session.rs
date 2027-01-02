//! What survives a restart: the open tabs (`session.json`) and the window's
//! place (`window.json`). `store` writes and reads the files; this module
//! decides what goes in them, what is accepted back, and when to save.
//!
//! Saves happen `SAVE_DELAY` after a change (tab opened, closed, moved,
//! navigated, retitled, zoomed; window moved or resized) and once more before
//! the app exits, so after a crash the last saved state comes back.
//! Restoring creates only the active tab's webview; the others keep their
//! saved title in the strip and load on first activation (`App::create_view`).

use crate::app::App;
use crate::containers::ContainerId;
use crate::quit::Waits;
use crate::store::{self, Store, Stored};
use crate::tabs::{GroupColor, GroupId, GroupName, MAX_SPACES, Placement, Ratio, TabId, Tabs};
use crate::win::MAX_WINDOWS;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// At most this many tabs are saved or restored (the rest are dropped).
pub const MAX_TABS: usize = 500;
/// Titles are kept to this many characters (as in `App::on_page`).
pub const MAX_TITLE: usize = 512;
/// A saved zoom outside this range (whole percent) is no zoom.
const ZOOM_RANGE: std::ops::RangeInclusive<u16> = 25..=500;
/// How long after a change the state is saved (not pushed back by later changes).
pub const SAVE_DELAY: Duration = Duration::from_millis(1500);
/// How long the exit waits for the files to reach the disk.
const EXIT_FLUSH: Duration = Duration::from_secs(2);

#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
#[serde(default)]
pub struct SavedTab {
    pub url: String,
    pub title: String,
    /// Whole percent, 100 = actual size. A missing value, or one that is no
    /// whole number in range, is 0 here: the tab gets the default zoom, and
    /// the rest of the file is kept.
    #[serde(deserialize_with = "lenient_u16")]
    pub zoom: u16,
    /// Pinned to the left of the strip. Written only when set; missing (an
    /// older file) or anything but `true` reads as unpinned.
    #[serde(deserialize_with = "lenient_bool", skip_serializing_if = "is_false")]
    pub pinned: bool,
    /// The id of the container the tab is in. Written only when it is in one.
    /// A tab whose id is no container's is not brought back (`restore_tabs`).
    #[serde(deserialize_with = "lenient_container", skip_serializing_if = "Option::is_none")]
    pub container: Option<u64>,
    /// The tab's group, by index in its window's `groups`. Written only for
    /// a grouped tab; anything but a whole number reads as none.
    #[serde(deserialize_with = "lenient_group", skip_serializing_if = "Option::is_none")]
    pub group: Option<usize>,
    /// Set on the left tab of a split view pair: the tab after it is the
    /// right one, and this is the left pane's share of the two in thousandths
    /// (`tabs::Ratio`). Anything but a whole number reads as no pair.
    #[serde(deserialize_with = "lenient_split", skip_serializing_if = "Option::is_none")]
    pub split: Option<u16>,
}

/// A number too large is still a number: `sanitize_splits` bounds it.
fn lenient_split<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u16>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_u64().map(|n| u16::try_from(n).unwrap_or(u16::MAX)))
}

/// The last tab of a list being built has no tab after it to be in a pair
/// with: what was after it is left out, or there was nothing.
fn unpair_last(tabs: &mut [SavedTab]) {
    if let Some(last) = tabs.last_mut() {
        last.split = None;
    }
}

/// Drops the saved tabs `keep` refuses. A pair one of whose halves goes is no
/// pair: its mark would join whatever came to stand there.
pub fn retain_tabs(tabs: &mut Vec<SavedTab>, keep: impl Fn(&SavedTab) -> bool) {
    let mut kept = Vec::with_capacity(tabs.len());
    for t in std::mem::take(tabs) {
        if keep(&t) {
            kept.push(t);
        } else {
            unpair_last(&mut kept);
        }
    }
    unpair_last(&mut kept);
    *tabs = kept;
}

/// `retain_tabs` for every workspace of a window. The shown tab of each stays
/// shown; when it goes, the next one is.
pub fn retain_window(w: &mut SavedWindow, keep: impl Fn(&SavedTab) -> bool) {
    let strip = |tabs: &mut Vec<SavedTab>, active: &mut usize| {
        let before = tabs.iter().take(*active).filter(|t| keep(t)).count();
        retain_tabs(tabs, &keep);
        *active = before.min(tabs.len().saturating_sub(1));
    };
    strip(&mut w.tabs, &mut w.active);
    for s in w.spaces.iter_mut().flat_map(|s| &mut s.others) {
        strip(&mut s.tabs, &mut s.active);
    }
}

/// None for no container; a value that is not an id reads as 0, which is no
/// container's: such a tab must not pass for one outside containers.
fn lenient_container<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok((!v.is_null()).then(|| v.as_u64().unwrap_or(0)))
}

/// A tab group, named by its tabs' `SavedTab::group`.
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
#[serde(default)]
pub struct SavedGroup {
    /// Read as `GroupName::lossy` does: bounded, no control characters.
    #[serde(serialize_with = "write_name", deserialize_with = "lenient_name")]
    pub name: GroupName,
    /// A colour's name; an unknown one reads as grey.
    #[serde(serialize_with = "write_color", deserialize_with = "lenient_color")]
    pub color: GroupColor,
    #[serde(deserialize_with = "lenient_bool")]
    pub collapsed: bool,
}

fn lenient_group<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<usize>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_u64().and_then(|n| usize::try_from(n).ok()))
}

fn write_name<S: serde::Serializer>(name: &GroupName, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(name.as_str())
}

fn lenient_name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<GroupName, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_str().map(GroupName::lossy).unwrap_or_default())
}

fn write_color<S: serde::Serializer>(color: &GroupColor, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(color.name())
}

fn lenient_color<'de, D: serde::Deserializer<'de>>(d: D) -> Result<GroupColor, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_str().and_then(GroupColor::parse).unwrap_or_default())
}

/// A window's groups: an entry that is no group reads as an unnamed one, so
/// the indexes its neighbours are named by stay. Anything but a list reads
/// as none. No more groups than tabs can be.
fn lenient_groups<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<SavedGroup>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    let serde_json::Value::Array(list) = v else { return Ok(Vec::new()) };
    Ok(list.into_iter().take(MAX_TABS).map(|g| serde_json::from_value(g).unwrap_or_default()).collect())
}

/// A window's workspaces. The shown one's tabs are the window's own `tabs`,
/// which is all an older Taser reads.
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
#[serde(default)]
pub struct SavedSpaces {
    /// The shown one's name.
    #[serde(serialize_with = "write_name", deserialize_with = "lenient_name")]
    pub name: GroupName,
    /// Its place among all of them.
    #[serde(deserialize_with = "lenient_usize")]
    pub at: usize,
    /// The others, in order, at most `MAX_SPACES - 1`. Anything but a list
    /// reads as none, and an entry that is not a workspace as left out.
    #[serde(deserialize_with = "lenient_spaces")]
    pub others: Vec<SavedSpace>,
}

/// A workspace that is not shown. It may have no tab: only blank ones were
/// open in it.
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
#[serde(default)]
pub struct SavedSpace {
    #[serde(serialize_with = "write_name", deserialize_with = "lenient_name")]
    pub name: GroupName,
    pub tabs: Vec<SavedTab>,
    #[serde(deserialize_with = "lenient_usize")]
    pub active: usize,
    #[serde(deserialize_with = "lenient_groups", skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<SavedGroup>,
}

impl SavedSpaces {
    /// The workspaces of `tabs` (None without any), with at most `room` tabs
    /// in those not shown.
    fn capture(tabs: &Tabs, mut room: usize) -> Option<Self> {
        let shown = tabs.space_shown()?;
        let mut s = Self { name: shown.name.clone(), ..Self::default() };
        for (i, (space, strip)) in tabs.spaces().enumerate() {
            if space.id == shown.id {
                s.at = i;
                continue;
            }
            let Session { tabs, active, groups, .. } = Session::capture(strip);
            s.others.push(SavedSpace { name: space.name.clone(), tabs, active, groups });
        }
        s.cap(&mut room);
        Some(s)
    }

    /// Keeps the first `room` tabs, and takes them off it.
    fn cap(&mut self, room: &mut usize) {
        for s in &mut self.others {
            cap_tabs(&mut s.tabs, &mut s.active, room);
        }
    }

    /// As `sanitize_tabs`; None when no other workspace is left.
    fn sanitized(mut self, room: &mut usize) -> Option<Self> {
        self.others.truncate(MAX_SPACES - 1);
        for s in &mut self.others {
            sanitize_tabs(&mut s.tabs, &mut s.active, *room, s.groups.len());
            *room -= s.tabs.len();
        }
        self.at = self.at.min(self.others.len());
        (!self.others.is_empty()).then_some(self)
    }
}

/// Keeps the first `room` tabs of a strip, and takes them off it.
fn cap_tabs(tabs: &mut Vec<SavedTab>, active: &mut usize, room: &mut usize) {
    if tabs.len() > *room {
        tabs.truncate(*room);
        unpair_last(tabs);
        *active = (*active).min(room.saturating_sub(1));
    }
    *room -= tabs.len();
}

/// Anything but an object reads as no workspaces.
fn lenient_space_set<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<SavedSpaces>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.is_object().then(|| serde_json::from_value(v).ok()).flatten())
}

fn lenient_spaces<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<SavedSpace>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    let serde_json::Value::Array(list) = v else { return Ok(Vec::new()) };
    let space = |v: serde_json::Value| v.is_object().then(|| serde_json::from_value(v).ok()).flatten();
    Ok(list.into_iter().filter_map(space).take(MAX_SPACES - 1).collect())
}

/// A whole number of the target type, or 0 for anything else (out of
/// range, negative, fractional, not a number); `sanitize` then applies its
/// usual fallback.
fn lenient<'de, D: serde::Deserializer<'de>, N: TryFrom<u64> + Default>(d: D) -> Result<N, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_u64().and_then(|n| N::try_from(n).ok()).unwrap_or_default())
}

fn lenient_u16<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    lenient(d)
}

fn lenient_usize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<usize, D::Error> {
    lenient(d)
}

/// `true`, or false for anything else.
fn lenient_bool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(d)? == serde_json::Value::Bool(true))
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// The tab strip, in order. Blank tabs are not saved: an empty session
/// starts with one blank tab.
///
/// `tabs` and `active` are the window focused last (it opens first, and an
/// older Taser, which reads only these, opens it); `others` holds every
/// other window. The first window's place is `window` (an older file has
/// none: `window.json` is read then).
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(default)]
pub struct Session {
    pub tabs: Vec<SavedTab>,
    /// Index into `tabs` (anything but a whole number reads as 0).
    #[serde(deserialize_with = "lenient_usize")]
    pub active: usize,
    /// Where the window was (unset: not saved, or not readable).
    #[serde(deserialize_with = "lenient_window", skip_serializing_if = "unset")]
    pub window: WindowState,
    /// The other windows, at most `MAX_WINDOWS - 1`. Anything but a list
    /// reads as none, and an entry that is not a window as left out.
    #[serde(deserialize_with = "lenient_others", skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<SavedWindow>,
    /// The first window's tab groups.
    #[serde(deserialize_with = "lenient_groups", skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<SavedGroup>,
    /// The first window's workspaces. Written only when it has some.
    #[serde(deserialize_with = "lenient_space_set", skip_serializing_if = "Option::is_none")]
    pub spaces: Option<SavedSpaces>,
}

/// One of the other windows: the same as the first one's `tabs`, `active`,
/// `window`, `groups` and `spaces`.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(default)]
pub struct SavedWindow {
    pub tabs: Vec<SavedTab>,
    #[serde(deserialize_with = "lenient_usize")]
    pub active: usize,
    #[serde(deserialize_with = "lenient_window", skip_serializing_if = "unset")]
    pub window: WindowState,
    #[serde(deserialize_with = "lenient_groups", skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<SavedGroup>,
    #[serde(deserialize_with = "lenient_space_set", skip_serializing_if = "Option::is_none")]
    pub spaces: Option<SavedSpaces>,
}

impl SavedWindow {
    /// The tabs of every workspace, the shown one's first.
    pub fn all_tabs(&self) -> impl Iterator<Item = &SavedTab> {
        self.tabs.iter().chain(self.spaces.iter().flat_map(|s| &s.others).flat_map(|s| &s.tabs))
    }

    pub fn all_tabs_mut(&mut self) -> impl Iterator<Item = &mut SavedTab> {
        self.tabs.iter_mut().chain(self.spaces.iter_mut().flat_map(|s| &mut s.others).flat_map(|s| &mut s.tabs))
    }

    /// The first of them.
    pub fn any_tab(&self) -> Option<&SavedTab> {
        self.all_tabs().next()
    }
}

fn unset(w: &WindowState) -> bool {
    !w.is_set()
}

/// A window's place, or unset for anything that is not one (a wrong type in
/// any field too: it costs the place, not the file).
fn lenient_window<'de, D: serde::Deserializer<'de>>(d: D) -> Result<WindowState, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

/// The other windows: the first `MAX_WINDOWS - 1` entries of the list that are
/// windows (one that is not is skipped and does not count). The whole list is
/// already read as JSON (the file is size-capped, `store`); entries are turned
/// into windows one by one until that many are found, so the cap is on what is
/// kept, not on what is read.
fn lenient_others<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<SavedWindow>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    let serde_json::Value::Array(list) = v else { return Ok(Vec::new()) };
    Ok(list.into_iter().filter_map(|w| serde_json::from_value(w).ok()).take(MAX_WINDOWS - 1).collect())
}

/// A tab URL worth saving and safe to load again.
fn restorable(url: &str) -> bool {
    url == crate::url::SETTINGS_URL
        || (crate::url::is_tab_url(url) && !crate::ui::is_ui_url(url) && !url.chars().any(char::is_control))
}

/// Cleans a window's saved tabs: at most `cap` of them, restorable addresses
/// only, bounded titles and zoom, pinned tabs first, `active` still naming
/// the tab it did, groups only as `sanitize_groups` allows.
fn sanitize_tabs(tabs: &mut Vec<SavedTab>, active: &mut usize, cap: usize, groups: usize) {
    let mut kept = Vec::new();
    let mut now_active = 0;
    for (i, mut t) in std::mem::take(tabs).into_iter().enumerate() {
        if kept.len() >= cap {
            break;
        }
        if !restorable(&t.url) {
            unpair_last(&mut kept);
            continue;
        }
        if t.title.chars().count() > MAX_TITLE {
            t.title = t.title.chars().take(MAX_TITLE).collect();
        }
        if !ZOOM_RANGE.contains(&t.zoom) {
            t.zoom = 0;
        }
        // The saved active tab, or if it was dropped the nearest kept
        // one before it (else the first).
        if i <= *active {
            now_active = kept.len();
        }
        kept.push(t);
    }
    // Before the pinned tabs move: a pair's two stay neighbours when they do.
    unpair_last(&mut kept);
    sanitize_splits(&mut kept);
    // Pinned tabs come first in the strip (a hand-edited file may mix
    // them): a stable split that keeps the active tab the active one.
    let pinned = kept.iter().filter(|t| t.pinned).count();
    if kept.iter().skip(pinned).any(|t| t.pinned) {
        let was_active = kept.get(now_active).map(|t| t.pinned);
        let before =
            kept[..now_active.min(kept.len())].iter().filter(|t| t.pinned == was_active.unwrap_or(false)).count();
        now_active = if was_active == Some(true) { before } else { pinned + before };
        let (mut first, rest): (Vec<_>, Vec<_>) = kept.into_iter().partition(|t| t.pinned);
        first.extend(rest);
        kept = first;
    }
    sanitize_groups(&mut kept, groups);
    *tabs = kept;
    *active = now_active;
}

/// Keeps a pair's mark only where there can be one: on a tab that is not
/// the right half of the pair before, neither of the two pinned.
fn sanitize_splits(tabs: &mut [SavedTab]) {
    let mut taken = false;
    for i in 0..tabs.len() {
        let free = tabs.get(i + 1).is_some_and(|next| !next.pinned);
        if let Some(t) = tabs.get_mut(i) {
            t.split = t.split.filter(|_| free && !taken && !t.pinned).map(|n| Ratio::new(n).permille());
            taken = t.split.is_some();
        }
    }
}

/// Keeps a tab's group only when it names one of the `groups`, the tab is
/// not pinned and the group's tabs stand together (their first run counts).
fn sanitize_groups(tabs: &mut [SavedTab], groups: usize) {
    let mut started = HashSet::new();
    let mut before = None;
    for t in tabs {
        t.group = t.group.filter(|&g| !t.pinned && g < groups && (before == Some(g) || started.insert(g)));
        before = t.group;
    }
}

impl Stored for Session {
    const NAME: &'static str = "session.json";
    /// 500 tabs of 8 KiB URLs and 512-character titles fit.
    const MAX_BYTES: u64 = 8 * 1024 * 1024;

    fn sanitize(&mut self) {
        sanitize_tabs(&mut self.tabs, &mut self.active, MAX_TABS, self.groups.len());
        self.window.sanitize();
        // At most `MAX_TABS` tabs in all windows together, the first
        // window's first, and `MAX_WINDOWS` windows; a window left with no
        // tab and no workspaces is no window.
        let mut room = MAX_TABS - self.tabs.len();
        self.spaces = self.spaces.take().and_then(|s| s.sanitized(&mut room));
        let mut kept = Vec::new();
        for mut w in std::mem::take(&mut self.others).into_iter().take(MAX_WINDOWS - 1) {
            sanitize_tabs(&mut w.tabs, &mut w.active, room, w.groups.len());
            room -= w.tabs.len();
            w.spaces = w.spaces.take().and_then(|s| s.sanitized(&mut room));
            if w.tabs.is_empty() && w.spaces.is_none() {
                continue;
            }
            w.window.sanitize();
            kept.push(w);
        }
        self.others = kept;
    }
}

impl Session {
    /// The current strip, and the other workspaces' ones, as they would be
    /// restored.
    pub fn capture(tabs: &Tabs) -> Self {
        let mut s = Session::default();
        let active = tabs.active();
        // The group last written to `s.groups`: a group's tabs are next to
        // each other, so each group is written once.
        let mut last_group: Option<GroupId> = None;
        // The active tab is not saved: how many saved tabs come before it.
        let mut unsaved_active = None;
        for id in (0..tabs.len()).filter_map(|i| tabs.nth(i)) {
            let Some(t) = tabs.get(id) else { continue };
            let is_active = Some(id) == active;
            if s.tabs.len() >= MAX_TABS || !restorable(t.address()) {
                unpair_last(&mut s.tabs);
                if is_active {
                    unsaved_active = Some(s.tabs.len());
                }
                continue;
            }
            if is_active {
                s.active = s.tabs.len();
            }
            let group = t.group().and_then(|g| {
                if last_group != Some(g) {
                    let of = tabs.tab_group(g)?;
                    s.groups.push(SavedGroup { name: of.name.clone(), color: of.color, collapsed: of.collapsed });
                    last_group = Some(g);
                }
                s.groups.len().checked_sub(1)
            });
            s.tabs.push(SavedTab {
                group,
                url: t.address().to_owned(),
                title: t.own_title().to_owned(),
                zoom: t.zoom,
                pinned: t.pinned(),
                container: t.container.map(ContainerId::get),
                split: tabs.split_of(id).filter(|pair| pair.left == id).map(|pair| pair.ratio.permille()),
            });
        }
        unpair_last(&mut s.tabs);
        if let Some(before) = unsaved_active {
            s.active = s.stand_in(before);
        }
        s.spaces = SavedSpaces::capture(tabs, MAX_TABS - s.tabs.len());
        s
    }

    /// The saved tab that is to be active when the one that was (a blank tab)
    /// is not saved, `at` saved tabs coming before it: the nearest one that no
    /// collapsed group hides, since restoring it as active would expand the
    /// group. Back first, then forward; when all are hidden, the one before.
    fn stand_in(&self, at: usize) -> usize {
        let shown = |t: &SavedTab| !t.group.and_then(|g| self.groups.get(g)).is_some_and(|g| g.collapsed);
        let (before, after) = self.tabs.split_at(at.min(self.tabs.len()));
        before
            .iter()
            .rposition(shown)
            .or_else(|| after.iter().position(shown).map(|i| before.len() + i))
            .unwrap_or_else(|| at.saturating_sub(1))
    }
}

/// The window's normal (not maximized) rect in physical pixels, as tao
/// reports it (outer position, inner size), and whether it was maximized.
/// F11 fullscreen is deliberately not kept: it is left on the next start.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(default)]
pub struct WindowState {
    pub x: i32,
    pub y: i32,
    /// 0 = nothing saved.
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

/// Saved coordinates beyond this are junk (virtual screens are far smaller).
const COORD_LIMIT: i32 = 100_000;
const SIZE_RANGE: std::ops::RangeInclusive<u32> = 100..=32_768;

impl WindowState {
    pub fn is_set(&self) -> bool {
        self.width > 0
    }

    pub fn rect(&self) -> Rect {
        Rect { x: self.x, y: self.y, w: self.width as i32, h: self.height as i32 }
    }
}

impl Stored for WindowState {
    const NAME: &'static str = "window.json";
    const MAX_BYTES: u64 = 4 * 1024;

    fn sanitize(&mut self) {
        let sane = SIZE_RANGE.contains(&self.width)
            && SIZE_RANGE.contains(&self.height)
            && self.x.unsigned_abs() <= COORD_LIMIT as u32
            && self.y.unsigned_abs() <= COORD_LIMIT as u32;
        if !sane {
            *self = WindowState::default();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    fn overlap(&self, o: &Rect) -> (i64, i64) {
        let w = (self.x + self.w).min(o.x + o.w) as i64 - self.x.max(o.x) as i64;
        let h = (self.y + self.h).min(o.y + o.h) as i64 - self.y.max(o.y) as i64;
        (w.max(0), h.max(0))
    }
}

/// Height of the window's top band (the tab row, where it is dragged).
const GRAB_BAND: i32 = 36;

/// Where to open a window saved at `saved`, given the monitors now attached
/// (`monitors[0]` is the primary). It stays put while enough of its top band
/// is on some monitor to grab it; otherwise it moves (and shrinks if need
/// be) onto the monitor it overlaps most, or the primary.
pub fn place(saved: Rect, monitors: &[Rect]) -> Rect {
    let Some(primary) = monitors.first() else { return saved };
    let band = Rect { h: GRAB_BAND.min(saved.h), ..saved };
    let need = (100.min(saved.w) as i64, 20.min(band.h) as i64);
    if monitors.iter().any(|m| {
        let (w, h) = band.overlap(m);
        w >= need.0 && h >= need.1
    }) {
        return saved;
    }
    let target = monitors
        .iter()
        .map(|m| (m, saved.overlap(m)))
        .filter(|(_, (w, h))| w * h > 0)
        .max_by_key(|(_, (w, h))| w * h)
        .map_or(primary, |(m, _)| m);
    let w = saved.w.min(target.w);
    let h = saved.h.min(target.h);
    Rect {
        x: saved.x.clamp(target.x, target.x + target.w - w),
        y: saved.y.clamp(target.y, target.y + target.h - h),
        w,
        h,
    }
}

/// How far a new window is moved from the one it opens beside, down and to
/// the right (physical pixels).
const CASCADE: i32 = 32;

/// Where a new window opens beside one at `from`: the same size, a little
/// down and to the right, and onto a monitor if that leaves it off them
/// (`place`). Unset (left to Windows) when `from` is unset.
pub fn cascade(from: WindowState, monitors: &[Rect]) -> WindowState {
    if !from.is_set() {
        return WindowState::default();
    }
    let moved = Rect { x: from.x.saturating_add(CASCADE), y: from.y.saturating_add(CASCADE), ..from.rect() };
    let r = place(moved, monitors);
    WindowState { x: r.x, y: r.y, width: r.w.max(0) as u32, height: r.h.max(0) as u32, maximized: false }
}

/// The saving side, owned by `App`.
#[derive(Default)]
pub struct Persist {
    session: Option<Store<Session>>,
    window: Option<Store<WindowState>>,
    /// When the pending save is due.
    pub due: Option<Instant>,
    exit_saved: bool,
}

impl Persist {
    /// Opens the files in `dir` (none: nothing is saved) and returns what
    /// was in them, and the first window's place: the one in `session.json`,
    /// or (a file from before it was kept there) `window.json`'s.
    pub fn open(dir: Option<&std::path::Path>) -> (Self, Session, WindowState) {
        let Some(dir) = dir else { return (Self::default(), Session::default(), WindowState::default()) };
        let mut session = Store::<Session>::new(dir);
        let mut window = Store::<WindowState>::new(dir);
        let (tabs, placement) = (session.load(), window.load());
        for (name, source) in [(Session::NAME, tabs.source), (WindowState::NAME, placement.source)] {
            if source == store::Source::Backup {
                log!("{name} restored from its backup");
            }
        }
        // Two files written a moment apart may disagree after a crash
        // between the saves: the window's place goes with its tabs.
        let place = if tabs.value.window.is_set() { tabs.value.window } else { placement.value };
        (Self { session: Some(session), window: Some(window), ..Self::default() }, tabs.value, place)
    }

    /// Replaces `session.json` with an empty session now, on this thread, and
    /// deletes its `.bak` and other copies: the store keeps the previous
    /// run's file as `.bak`, whose tabs are what "clear history and open tabs"
    /// must not leave on disk. False if it could not be written.
    pub fn wipe_session(&mut self) -> bool {
        match &mut self.session {
            Some(s) => match s.wipe_with(&Session::default()) {
                Ok(()) => true,
                Err(e) => {
                    log!("cannot empty {}: {e}", Session::NAME);
                    false
                }
            },
            None => true,
        }
    }

    /// Something worth saving changed: save within `SAVE_DELAY`.
    pub fn changed(&mut self) {
        if self.due.is_none() {
            self.due = Some(Instant::now() + SAVE_DELAY);
        }
    }

    /// The exit save may run again (the self-test checks it and goes on).
    #[cfg(feature = "selftest")]
    pub fn rearm_exit_save(&mut self) {
        self.exit_saved = false;
        crate::instance::set_quitting(false);
    }

    #[cfg(feature = "selftest")]
    pub fn paths(&self) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
        Some((self.session.as_ref()?.path().to_path_buf(), self.window.as_ref()?.path().to_path_buf()))
    }
}

/// Every window's tabs and place as they would be restored: the window
/// focused last first (its tabs are the file's own `tabs`), then the others
/// in the order they were made. A window with only blank tabs has nothing
/// to save and is left out (the first, as an empty `tabs`). At most
/// `MAX_TABS` tabs and `MAX_WINDOWS` windows. A private window is not part of
/// it, whichever it is: nothing of it comes back after a restart (#29).
pub fn capture_all(app: &App) -> Session {
    let mut s = Session::default();
    let mut room = MAX_TABS;
    let mut first = true;
    let focused = app.wins.focused_where(|w| !w.private);
    let order = focused.into_iter().chain(app.wins.ids().into_iter().filter(|id| Some(*id) != focused));
    for id in order {
        let Some(w) = app.wins.get(id).filter(|w| !w.private) else { continue };
        let mut one = Session::capture(&w.tabs);
        cap_tabs(&mut one.tabs, &mut one.active, &mut room);
        if let Some(spaces) = &mut one.spaces {
            spaces.cap(&mut room);
        }
        if first {
            first = false;
            (s.tabs, s.active, s.window, s.groups) = (one.tabs, one.active, w.placement, one.groups);
            s.spaces = one.spaces;
        } else if !one.tabs.is_empty() || one.spaces.is_some() {
            let Session { tabs, active, groups, spaces, .. } = one;
            s.others.push(SavedWindow { tabs, active, window: w.placement, groups, spaces });
        }
    }
    s.others.truncate(MAX_WINDOWS - 1);
    s
}

/// Whether `save` writes the session file. Not when no normal window has a tab
/// (the app quitting after its last tab closed, or only private windows left):
/// the last save stands. Except when the open tabs are forgotten at exit: the
/// empty session then replaces the old one, whatever windows are left.
fn writes_session(normal_tabs: bool, forgets: bool) -> bool {
    normal_tabs || forgets
}

/// Saves both files now (in the background; see `store::flush`). A tab list
/// with no tabs at all is the app quitting after its last tab closed; that
/// tab was saved just before (`App::close_tab`) and stays saved.
pub fn save(app: &mut App) {
    app.persist.due = None;
    // The normal window focused last: its place also goes to `window.json`, for
    // an older Taser, which opens one window. A private window is neither saved
    // nor counted: with only private windows left (the last normal one was
    // closed) the files stay as the last save left them, unless history and
    // open tabs are cleared at exit: then the old tabs must go, so an empty
    // session is written (`writes_session`).
    let placement =
        app.wins.focused_where(|w| !w.private).and_then(|id| app.wins.get(id)).map(|w| w.placement).unwrap_or_default();
    let forgets = crate::exit_clear::forgets_tabs(&app.settings.value);
    let normal_tabs = app.wins.iter().any(|(_, w)| !w.private && !w.tabs.is_empty());
    let session = writes_session(normal_tabs, forgets).then(|| {
        // Clearing history at quit forgets the open tabs too (`exit_clear`).
        if forgets { Session::default() } else { capture_all(app) }
    });
    if let (Some(session), Some(s)) = (session, &mut app.persist.session) {
        s.save(&session);
    }
    if placement.is_set()
        && let Some(w) = &mut app.persist.window
    {
        w.save(&placement);
    }
}

/// End of an event-loop pass: saves if a save is due.
pub fn save_if_due(app: &mut App) {
    if app.persist.due.is_some_and(|due| Instant::now() >= due) {
        save(app);
    }
}

/// Last save before the app exits; waits (briefly) for the disk. Once.
pub fn save_at_exit(app: &mut App, waits: Waits) {
    if std::mem::replace(&mut app.persist.exit_saved, true) {
        return;
    }
    // From here on a second start does not hand over to us (we would drop
    // its address): it waits and becomes the first instance itself.
    crate::instance::set_quitting(true);
    app.each_window(track_window);
    save(app);
    if !store::flush(waits.cap(EXIT_FLUSH)) {
        log!("saving the session took too long; the previous save stays");
    }
}

/// The window moved or was resized: remember its normal rect / maximized
/// state. Minimized and fullscreen states are not what the next start
/// should open with, so they are skipped.
pub fn track_window(app: &mut App) {
    let w = &app.win().window;
    if w.is_minimized() || w.fullscreen().is_some() || app.win().fullscreen.on() {
        return;
    }
    let mut p = app.win().placement;
    p.maximized = w.is_maximized();
    if !p.maximized
        && let Ok(pos) = w.outer_position()
        // Windows parks minimized windows at -32000.
        && pos.x > -COORD_LIMIT
        && pos.y > -COORD_LIMIT
    {
        let size = w.inner_size();
        (p.x, p.y, p.width, p.height) = (pos.x, pos.y, size.width, size.height);
    }
    if p != app.win().placement {
        app.win_mut().placement = p;
        app.persist.changed();
    }
}

/// Appends the saved tabs and shows the saved active one; only that one gets
/// a webview now. Returns the active tab.
pub fn restore(app: &mut App, session: &Session) -> Option<TabId> {
    // The setting asks for a blank or home page start: the saved tabs are
    // not brought back (and the next save replaces them).
    if app.settings.value.startup != crate::settings::Startup::Last {
        return None;
    }
    restore_spaces(app, &session.tabs, session.active, &session.groups, session.spaces.as_ref())
}

/// `restore` for a window the session saved after the first: its tabs go
/// into the current window, which is the new one.
pub fn restore_window(app: &mut App, saved: &SavedWindow) -> Option<TabId> {
    restore_spaces(app, &saved.tabs, saved.active, &saved.groups, saved.spaces.as_ref())
}

/// What a saved tab keeps in the tab made from it. A page of Taser's own is
/// named by Taser (`App::add_tab`) and has no site's zoom: the file's title
/// and zoom are not copied into it.
fn restore_into(tab: &mut crate::tabs::Tab, saved: &SavedTab) {
    if tab.is_web() {
        tab.title.clone_from(&saved.title);
        // Else the new tab keeps the default zoom it was made with.
        if saved.zoom != 0 {
            tab.zoom = saved.zoom;
        }
    }
    tab.new_tab_page = saved.url == crate::url::BLANK;
}

/// The shown workspace's tabs, then the others', into a window that has none
/// yet. Only the tab shown gets a webview.
fn restore_spaces(
    app: &mut App,
    tabs: &[SavedTab],
    active: usize,
    groups: &[SavedGroup],
    spaces: Option<&SavedSpaces>,
) -> Option<TabId> {
    let active = restore_tabs(app, tabs, active, groups);
    let Some(spaces) = spaces else {
        if active.is_some() {
            app.show_active();
        }
        return active;
    };
    for saved in &spaces.others {
        let Some(space) = app.wins.current_mut().tabs.add_space(&mut app.tab_ids) else { break };
        let tabs_now = &mut app.win_mut().tabs;
        let shown = tabs_now.space_shown().map(|s| s.id);
        tabs_now.name_space(space, saved.name.clone());
        tabs_now.show_space(space);
        restore_tabs(app, &saved.tabs, saved.active, &saved.groups);
        if let Some(shown) = shown {
            app.win_mut().tabs.show_space(shown);
        }
    }
    let tabs_now = &mut app.win_mut().tabs;
    if let Some(shown) = tabs_now.space_shown().map(|s| s.id) {
        tabs_now.name_space(shown, spaces.name.clone());
    }
    tabs_now.place_space(spaces.at);
    app.fill();
    app.show_active();
    app.win().tabs.active()
}

fn restore_tabs(app: &mut App, tabs: &[SavedTab], saved_active: usize, groups: &[SavedGroup]) -> Option<TabId> {
    let mut active = None;
    let mut gone = 0;
    let mut members = vec![Vec::new(); groups.len()];
    // The tab made from each saved one, for the pairs.
    let mut made = vec![None; tabs.len()];
    for (i, t) in tabs.iter().enumerate() {
        // A tab of a container that is gone is left out: its address is never
        // opened outside it.
        let container = t.container.map(|n| ContainerId::new(n).filter(|c| app.containers.get(*c).is_some()));
        if container == Some(None) {
            gone += 1;
            continue;
        }
        let id = app.add_tab(&t.url, Placement::End);
        if let Some(of) = made.get_mut(i) {
            *of = Some(id);
        }
        if let Some(tab) = app.win_mut().tabs.get_mut(id) {
            restore_into(tab, t);
            tab.container = container.flatten().filter(|_| tab.is_web());
        }
        if t.pinned {
            app.win_mut().tabs.set_pinned(id, true);
        }
        if i == saved_active || active.is_none() {
            active = Some(id);
        }
        if let Some(of) = t.group.and_then(|g| members.get_mut(g)) {
            of.push(id);
        }
    }
    if gone > 0 {
        log!("{gone} saved tabs not restored: their container is gone (history has their addresses)");
    }
    let id = active?;
    // Before the groups: a collapsed one must not hold the active tab.
    app.win_mut().tabs.activate(id);
    for (g, ids) in groups.iter().zip(&members).filter(|(_, ids)| !ids.is_empty()) {
        let group = app.tab_ids.next_group();
        app.win_mut().tabs.restore_group(group, g.name.clone(), g.color, g.collapsed, ids);
    }
    // After the groups: the two of a pair are in one, or both in none.
    for (i, t) in tabs.iter().enumerate() {
        if let (Some(ratio), Some(Some(left)), Some(Some(right))) = (t.split, made.get(i), made.get(i + 1)) {
            app.win_mut().tabs.restore_split(*left, *right, Ratio::new(ratio));
        }
    }
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::TabIds;

    fn tab(url: &str) -> SavedTab {
        SavedTab { url: url.into(), title: format!("t {url}"), zoom: 100, ..Default::default() }
    }

    fn urls(s: &Session) -> Vec<&str> {
        s.tabs.iter().map(|t| t.url.as_str()).collect()
    }

    #[test]
    fn a_tabs_container_is_never_read_as_no_container() {
        let read = |c: &str| {
            serde_json::from_str::<SavedTab>(&format!(r#"{{"url":"https://a.test/"{c}}}"#)).expect("a tab").container
        };
        assert_eq!(read(""), None);
        assert_eq!(read(r#","container":null"#), None);
        assert_eq!(read(r#","container":2"#), Some(2));
        for odd in [r#""2""#, "-1", "1.5", "true", "[]", "{}", "1e30"] {
            assert_eq!(read(&format!(r#","container":{odd}"#)), Some(0), "{odd}");
        }
        let written = serde_json::to_string(&tab("https://a.test/")).expect("plain data");
        assert!(!written.contains("container"), "{written}");
    }

    #[test]
    fn untrusted_tabs_are_filtered_and_active_follows() {
        let long = format!("https://a.example/{}", "x".repeat(crate::url::MAX_URL_LEN));
        let mut s = Session {
            tabs: vec![
                tab("https://a.example/"),
                tab("javascript:alert(1)"),
                tab("file:///C:/Windows/win.ini"),
                tab(&long),
                tab("http://b.example/"),
                tab("about:blank"),
                tab("https://xb.ui/index.html"),
                tab("https://c.example/\nx"),
                tab("HTTPS://D.example/"),
            ],
            active: 4,
            ..Default::default()
        };
        s.sanitize();
        assert_eq!(urls(&s), ["https://a.example/", "http://b.example/", "HTTPS://D.example/"]);
        assert_eq!(s.active, 1);

        // The active tab was dropped: the nearest kept one before it.
        let mut s = Session {
            tabs: vec![tab("https://a/"), tab("https://b/"), tab("file:///x")],
            active: 2,
            ..Default::default()
        };
        s.sanitize();
        assert_eq!(s.active, 1);
        // ... or the first, if none before it; out-of-range indexes too.
        let mut s = Session { tabs: vec![tab("file:///x"), tab("https://b/")], active: 0, ..Default::default() };
        s.sanitize();
        assert_eq!(s.active, 0);
        let mut s =
            Session { tabs: vec![tab("https://a/"), tab("https://b/")], active: usize::MAX, ..Default::default() };
        s.sanitize();
        assert_eq!(s.active, 1);
        let mut s = Session { tabs: vec![tab("file:///x")], active: 0, ..Default::default() };
        s.sanitize();
        assert_eq!((s.tabs.len(), s.active), (0, 0));
    }

    #[test]
    fn titles_zoom_and_tab_count_are_bounded() {
        let mut t = tab("https://a/");
        t.title = "ğ".repeat(MAX_TITLE + 100);
        t.zoom = 9000;
        let mut z = tab("https://b/");
        z.zoom = 150;
        let mut s = Session { tabs: vec![t, z], active: 0, ..Default::default() };
        s.sanitize();
        assert_eq!(s.tabs[0].title.chars().count(), MAX_TITLE);
        assert_eq!((s.tabs[0].zoom, s.tabs[1].zoom), (0, 150));

        let mut s = Session {
            tabs: (0..MAX_TABS + 50).map(|i| tab(&format!("https://t{i}/"))).collect(),
            active: 520,
            ..Default::default()
        };
        s.sanitize();
        assert_eq!(s.tabs.len(), MAX_TABS);
        assert_eq!(s.active, MAX_TABS - 1);
    }

    #[test]
    fn capture_keeps_a_title_only_of_its_own_address() {
        let mut tabs = Tabs::new();
        let id = tabs.add("https://a/", Placement::End);
        tabs.get_mut(id).unwrap().title = "A page".to_owned();
        let saved = |tabs: &Tabs| Session::capture(tabs).tabs[0].title.clone();
        // A restored tab nobody has shown.
        assert_eq!(saved(&tabs), "A page");
        tabs.get_mut(id).unwrap().page_url = "https://a/".to_owned();
        assert_eq!(saved(&tabs), "A page");
        // The next page is in, its title is not.
        tabs.get_mut(id).unwrap().title_stale = true;
        assert_eq!(saved(&tabs), "");
        // A typed address is the tab's before its page is in.
        let t = tabs.get_mut(id).unwrap();
        t.title_stale = false;
        t.url = "https://b/".to_owned();
        assert_eq!(saved(&tabs), "");
    }

    /// Three workspaces of one window, the second shown.
    fn with_spaces() -> Tabs {
        let (mut tabs, mut ids) = (Tabs::new(), TabIds::default());
        let [a, b, c, d] =
            ["a", "b", "c", "d"].map(|n| tabs.insert(ids.next(), &format!("https://{n}/"), Placement::End));
        let second = tabs.add_space(&mut ids).expect("room");
        let third = tabs.add_space(&mut ids).expect("room");
        assert!(tabs.name_space(third, GroupName::new("Trip").expect("short")));
        assert!(tabs.send_to_space(c, third) && tabs.send_to_space(d, second));
        tabs.activate(b);
        tabs.set_pinned(a, true);
        assert!(tabs.show_space(second));
        tabs
    }

    #[test]
    fn workspaces_are_saved_in_their_order_with_the_shown_one_as_the_window() {
        let s = Session::capture(&with_spaces());
        assert_eq!(urls(&s), ["https://d/"], "what an older Taser opens");
        let spaces = s.spaces.clone().expect("saved");
        assert_eq!((spaces.name.as_str(), spaces.at), ("Workspace 2", 1));
        let rest: Vec<_> = spaces.others.iter().map(|o| (o.name.as_str(), o.tabs.len(), o.active)).collect();
        assert_eq!(rest, [("Workspace 1", 2, 1), ("Trip", 1, 0)]);
        assert!(spaces.others[0].tabs[0].pinned);

        let text = serde_json::to_string(&s).expect("plain data");
        let mut back: Session = serde_json::from_str(&text).expect("its own file");
        back.sanitize();
        assert_eq!(back.spaces, s.spaces);
        let plain = serde_json::to_string(&Session::capture(&Tabs::new())).expect("plain data");
        assert!(!plain.contains("spaces"), "{plain}");
    }

    #[test]
    fn a_broken_list_of_workspaces_loses_no_tab_of_the_window() {
        let read = |spaces: &str| {
            let text = format!(r#"{{"v":1,"tabs":[{{"url":"https://a/"}}],"active":0,"spaces":{spaces}}}"#);
            let mut s: Session = serde_json::from_str(&text).expect("lenient");
            s.sanitize();
            assert_eq!(urls(&s), ["https://a/"], "{spaces}");
            s.spaces
        };
        for none in ["null", "3", "\"x\"", "[]", "{}", r#"{"others":4}"#, r#"{"others":[1,"x",null,[]]}"#] {
            assert_eq!(read(none), None, "{none}");
        }
        let odd = r#"{"name":7,"at":-3,"others":[{"name":"W","active":99,
            "tabs":[{"url":"file:///x"},{"url":"https://b/"}]},{"tabs":[]}]}"#;
        let s = read(odd).expect("two of them");
        assert_eq!((s.name.as_str(), s.at, s.others.len()), ("", 0, 2));
        assert_eq!((s.others[0].tabs.len(), s.others[0].active), (1, 0));
        let many = format!(r#"{{"at":500,"others":[{}]}}"#, vec!["{}"; 100].join(","));
        let s = read(&many).expect("the first ones");
        assert_eq!((s.others.len(), s.at), (MAX_SPACES - 1, MAX_SPACES - 1));
    }

    #[test]
    fn the_tabs_of_every_workspace_count_towards_the_limit() {
        let strip = |n: usize| (0..n).map(|i| tab(&format!("https://t{i}/"))).collect::<Vec<_>>();
        let space = |n| SavedSpace { tabs: strip(n), active: n - 1, ..Default::default() };
        let spaces = Some(SavedSpaces { others: vec![space(300), space(300)], ..Default::default() });
        let others = vec![SavedWindow { tabs: strip(5), ..Default::default() }];
        let mut s = Session { tabs: strip(100), spaces, others, ..Default::default() };
        s.sanitize();
        let spaces = s.spaces.expect("kept");
        assert_eq!(spaces.others.iter().map(|o| (o.tabs.len(), o.active)).collect::<Vec<_>>(), [(300, 299), (100, 99)]);
        assert!(s.others.is_empty(), "no room left for the other window");
    }

    #[test]
    fn capture_skips_blank_tabs() {
        let mut tabs = Tabs::new();
        let a = tabs.add("https://a/", Placement::End);
        let blank = tabs.add("about:blank", Placement::End);
        let b = tabs.add("https://b/", Placement::End);
        tabs.get_mut(b).unwrap().zoom = 125;
        tabs.activate(b);
        let s = Session::capture(&tabs);
        assert_eq!(urls(&s), ["https://a/", "https://b/"]);
        assert_eq!((s.active, s.tabs[1].zoom), (1, 125));
        tabs.activate(blank);
        assert_eq!(Session::capture(&tabs).active, 0);
        tabs.activate(a);
        assert_eq!(Session::capture(&tabs).active, 0);
        let mut only_blank = Tabs::new();
        only_blank.add("about:blank", Placement::End);
        assert_eq!(Session::capture(&only_blank), Session::default());
    }

    #[test]
    fn only_the_exact_settings_address_of_taser_is_kept() {
        let mut s = Session {
            tabs: vec![
                tab("https://a.example/"),
                tab(crate::url::SETTINGS_URL),
                tab("taser://settings/privacy"),
                tab("taser://settings/"),
                tab("TASER://settings"),
                tab("taser://evil"),
                tab("xb://ui/settings.html"),
                tab("http://xb.ui/settings.html"),
            ],
            active: 1,
            ..Default::default()
        };
        s.sanitize();
        assert_eq!(urls(&s), ["https://a.example/", "taser://settings"]);
        assert_eq!(s.active, 1);
    }

    #[test]
    fn capture_saves_the_asked_address_of_a_window_still_loading() {
        let mut tabs = Tabs::new();
        let id = tabs.add("https://a/", Placement::End);
        tabs.get_mut(id).unwrap().hand_over(false);
        assert_eq!(urls(&Session::capture(&tabs)), ["https://a/"]);
    }

    #[test]
    fn capture_saves_the_settings_tab_by_its_address_only() {
        let mut tabs = Tabs::new();
        let a = tabs.add("https://a/", Placement::End);
        let settings = tabs.add(crate::url::SETTINGS_URL, Placement::End);
        assert!(tabs.set_section(settings, crate::settings::Section::Privacy));
        tabs.activate(settings);
        let s = Session::capture(&tabs);
        assert_eq!(urls(&s), ["https://a/", "taser://settings"], "the section is not saved");
        assert_eq!(s.active, 1);
        tabs.activate(a);
        assert_eq!(Session::capture(&tabs).active, 0);
    }

    #[test]
    fn a_saved_zoom_and_title_go_into_a_web_tab_only() {
        let mut tabs = Tabs::new();
        let web = tabs.add("https://a/", Placement::End);
        let settings = tabs.add(crate::url::SETTINGS_URL, Placement::End);
        let named = tabs.get(settings).unwrap().title.clone();
        for id in [web, settings] {
            let saved =
                SavedTab { title: "from the file".into(), zoom: 150, ..tab(tabs.get(id).unwrap().url.as_str()) };
            restore_into(tabs.get_mut(id).unwrap(), &saved);
        }
        assert_eq!((tabs.get(web).unwrap().zoom, tabs.get(web).unwrap().title.as_str()), (150, "from the file"));
        assert_eq!((tabs.get(settings).unwrap().zoom, &tabs.get(settings).unwrap().title), (100, &named));
    }

    #[test]
    fn a_tab_saved_without_a_zoom_keeps_the_default_one() {
        let mut tabs = Tabs::new();
        let id = tabs.add("https://a/", Placement::End);
        let new = tabs.get_mut(id).unwrap();
        new.zoom = 150; // The default zoom, as `App::add_tab` sets it.
        restore_into(new, &SavedTab { zoom: 0, ..tab("https://a/") });
        assert_eq!(tabs.get(id).unwrap().zoom, 150);
    }

    #[test]
    fn wiping_the_session_leaves_no_old_tabs_in_a_backup() {
        let dir = crate::store::tests::temp_dir("session-wipe");
        let old = Session { tabs: vec![tab("https://old.example/")], ..Default::default() };
        Store::<Session>::new(&dir).save_now(&old).unwrap();
        // A later run: its first save keeps the old file as `.bak`.
        let (mut persist, saved, _) = Persist::open(Some(&dir));
        assert_eq!(saved, old);
        persist
            .session
            .as_mut()
            .unwrap()
            .save_now(&Session { tabs: vec![tab("https://new.example/")], ..Default::default() })
            .unwrap();
        let bak = dir.join("session.json.bak");
        assert!(std::fs::read_to_string(&bak).unwrap().contains("old.example"));
        std::fs::write(dir.join("session.json.corrupt"), "old.example").unwrap();
        assert!(persist.wipe_session());
        let text = std::fs::read_to_string(dir.join("session.json")).unwrap();
        assert!(!text.contains("example"), "{text}");
        assert!(!bak.exists() && !dir.join("session.json.corrupt").exists());
        assert!(Persist::default().wipe_session(), "without a folder there is nothing to wipe");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_round_trips_through_the_store() {
        let dir = crate::store::tests::temp_dir("session");
        let s = Session {
            tabs: vec![pin("https://a/"), SavedTab { zoom: 150, ..tab("https://b/") }],
            active: 1,
            ..Default::default()
        };
        Store::<Session>::new(&dir).save_now(&s).unwrap();
        let text = std::fs::read_to_string(dir.join("session.json")).unwrap();
        assert!(text.starts_with(r#"{"v":1,"tabs":[{"url":"https://a/""#), "{text}");
        assert_eq!(Store::<Session>::new(&dir).load().value, s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_zoom_or_active_costs_only_itself() {
        let dir = crate::store::tests::temp_dir("lenient");
        let text = r#"{"v":1,"active":-1,"tabs":[
            {"url":"https://a/","zoom":70000},
            {"url":"https://b/","zoom":-5},
            {"url":"https://c/","zoom":"big"},
            {"url":"https://d/","zoom":1.5},
            {"url":"https://e/","zoom":null},
            {"url":"https://f/","zoom":150}]}"#;
        std::fs::write(dir.join("session.json"), text).unwrap();
        let l = Store::<Session>::new(&dir).load();
        assert_eq!(l.source, crate::store::Source::File);
        assert_eq!(l.value.tabs.iter().map(|t| t.zoom).collect::<Vec<_>>(), [0, 0, 0, 0, 0, 150]);
        assert_eq!(l.value.active, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn pin(url: &str) -> SavedTab {
        SavedTab { pinned: true, ..tab(url) }
    }

    #[test]
    fn groups_are_saved_with_their_tabs() {
        let mut tabs = Tabs::new();
        let a = tabs.add("https://a/", Placement::End);
        let b = tabs.add("https://b/", Placement::End);
        let c = tabs.add("https://c/", Placement::End);
        let blank = tabs.add("about:blank", Placement::End);
        let (first, second) = (GroupId(9001), GroupId(9002));
        assert!(tabs.new_group(first, a));
        assert!(tabs.add_to_group(b, first));
        // A group of unsaved tabs alone is not written.
        assert!(tabs.new_group(second, blank));
        assert!(tabs.set_group_name(first, GroupName::lossy("Work")));
        assert!(tabs.set_group_color(first, GroupColor::Blue));
        tabs.activate(c);
        assert!(tabs.set_collapsed(first, true));
        let s = Session::capture(&tabs);
        assert_eq!(s.tabs.iter().map(|t| t.group).collect::<Vec<_>>(), [Some(0), Some(0), None]);
        assert_eq!(s.groups, [SavedGroup { name: GroupName::lossy("Work"), color: GroupColor::Blue, collapsed: true }]);

        let dir = crate::store::tests::temp_dir("session-groups");
        Store::<Session>::new(&dir).save_now(&s).unwrap();
        let text = std::fs::read_to_string(dir.join("session.json")).unwrap();
        assert!(text.contains(r#""groups":[{"name":"Work","color":"blue","collapsed":true}]"#), "{text}");
        assert_eq!(Store::<Session>::new(&dir).load().value, s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_active_blank_tab_does_not_expand_a_collapsed_group() {
        // The strip as letters, `a` and `b` in one collapsed group, `.` the
        // active blank tab; then the tab saved as active.
        for (strip, active) in [("cab.", "c"), ("ab.c", "c"), ("cab.d", "c"), (".abc", "c"), ("ab.", "b"), (".ab", "a")]
        {
            let mut tabs = Tabs::new();
            let (mut members, mut blank) = (Vec::new(), None);
            for letter in strip.chars() {
                let url = match letter {
                    '.' => "about:blank".to_string(),
                    l => format!("https://{l}/"),
                };
                let id = tabs.add(&url, Placement::End);
                match letter {
                    'a' | 'b' => members.push(id),
                    '.' => blank = Some(id),
                    _ => {}
                }
            }
            let group = GroupId(9001);
            assert!(tabs.new_group(group, members[0]));
            assert!(tabs.add_to_group(members[1], group));
            tabs.activate(blank.expect("every strip has one"));
            assert!(tabs.set_collapsed(group, true));
            let s = Session::capture(&tabs);
            let saved = s.tabs.get(s.active).map(|t| t.url.as_str());
            assert_eq!(saved, Some(format!("https://{active}/").as_str()), "{strip}");
        }
    }

    #[test]
    fn hostile_groups_cost_only_themselves() {
        let dir = crate::store::tests::temp_dir("session-hostile-groups");
        let name = format!(" a\\u0000b{} ", "ğ".repeat(500));
        let text = format!(
            r#"{{"v":1,"tabs":[
            {{"url":"https://p/","pinned":true,"group":0}},
            {{"url":"https://a/","group":0}},
            {{"url":"https://b/","group":0}},
            {{"url":"https://c/","group":"1"}},
            {{"url":"https://d/","group":-1}},
            {{"url":"https://e/","group":99}},
            {{"url":"https://f/","group":3}},
            {{"url":"https://g/","group":2}},
            {{"url":"https://h/","group":3}},
            {{"url":"https://i/","group":18446744073709551615}}],
            "groups":[{{"name":"{name}","color":"octarine","collapsed":"yes"}},5,{{"name":7}},
            {{"name":"x","color":"red","collapsed":true}}],
            "others":[{{"tabs":[{{"url":"https://o/","group":0}}],"groups":"no"}},
            {{"tabs":[{{"url":"https://q/","group":0}}],"groups":[null]}}]}}"#
        );
        std::fs::write(dir.join("session.json"), text).unwrap();
        let l = Store::<Session>::new(&dir).load();
        assert_eq!(l.source, crate::store::Source::File);
        let s = l.value;
        let groups: Vec<_> = s.tabs.iter().map(|t| t.group).collect();
        // Only a group's first run of unpinned tabs keeps it.
        assert_eq!(groups, [None, Some(0), Some(0), None, None, None, Some(3), Some(2), None, None]);
        assert_eq!(s.groups.len(), 4);
        assert_eq!(s.groups[0].name.as_str().chars().count(), crate::tabs::MAX_GROUP_NAME);
        assert!(!s.groups[0].name.as_str().contains('\0'));
        assert_eq!((s.groups[0].color, s.groups[0].collapsed), (GroupColor::Grey, false));
        assert_eq!(s.groups[1], SavedGroup::default());
        assert_eq!(s.groups[2], SavedGroup::default());
        assert_eq!((s.groups[3].color, s.groups[3].collapsed), (GroupColor::Red, true));
        assert_eq!((s.others[0].tabs[0].group, s.others[0].groups.len()), (None, 0));
        assert_eq!((s.others[1].tabs[0].group, s.others[1].groups.len()), (Some(0), 1));

        // No more groups are kept than there can be tabs.
        let many = vec!["{}"; MAX_TABS + 100].join(",");
        std::fs::write(dir.join("session.json"), format!(r#"{{"v":1,"groups":[{many}]}}"#)).unwrap();
        assert_eq!(Store::<Session>::new(&dir).load().value.groups.len(), MAX_TABS);

        // A file from before there were groups.
        std::fs::write(dir.join("session.json"), r#"{"v":1,"tabs":[{"url":"https://a/"}]}"#).unwrap();
        let s = Store::<Session>::new(&dir).load().value;
        assert_eq!((s.tabs[0].group, s.groups.len()), (None, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pinned_tabs_are_kept_first_and_saved_only_when_set() {
        let mut tabs = Tabs::new();
        let a = tabs.add("https://a/", Placement::End);
        let b = tabs.add("https://b/", Placement::End);
        tabs.add("about:blank", Placement::End);
        tabs.set_pinned(b, true);
        tabs.activate(a);
        let s = Session::capture(&tabs);
        assert_eq!(
            s.tabs.iter().map(|t| (t.url.as_str(), t.pinned)).collect::<Vec<_>>(),
            [("https://b/", true), ("https://a/", false)]
        );
        assert_eq!(s.active, 1);
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(json.matches("pinned").count(), 1, "only a pinned tab carries the field: {json}");

        // A hand-edited file that mixes them: pinned first, order kept
        // within each group, the active tab stays active.
        let mut s = Session {
            tabs: vec![tab("https://a/"), pin("https://b/"), tab("https://c/"), pin("https://d/")],
            active: 2,
            ..Default::default()
        };
        s.sanitize();
        assert_eq!(urls(&s), ["https://b/", "https://d/", "https://a/", "https://c/"]);
        assert_eq!(s.active, 3);
        let mut s = Session {
            tabs: vec![tab("https://a/"), pin("https://b/"), tab("https://c/"), pin("https://d/")],
            active: 3,
            ..Default::default()
        };
        s.sanitize();
        assert_eq!(s.active, 1);
        let mut s = Session { tabs: vec![pin("https://a/"), tab("https://b/")], active: 1, ..Default::default() };
        s.sanitize();
        assert_eq!((urls(&s), s.active), (vec!["https://a/", "https://b/"], 1), "already in order: untouched");
    }

    #[test]
    fn a_missing_or_bad_pinned_flag_reads_as_unpinned() {
        let dir = crate::store::tests::temp_dir("pinned");
        let text = r#"{"v":1,"active":0,"tabs":[
            {"url":"https://a/","title":"older file"},
            {"url":"https://b/","pinned":"yes"},
            {"url":"https://c/","pinned":1},
            {"url":"https://d/","pinned":null},
            {"url":"https://e/","pinned":false},
            {"url":"https://f/","pinned":true}]}"#;
        std::fs::write(dir.join("session.json"), text).unwrap();
        let l = Store::<Session>::new(&dir).load();
        assert_eq!(l.source, crate::store::Source::File);
        assert_eq!(
            urls(&l.value),
            ["https://f/", "https://a/", "https://b/", "https://c/", "https://d/", "https://e/"]
        );
        assert_eq!(
            l.value.tabs.iter().map(|t| t.pinned).collect::<Vec<_>>(),
            [true, false, false, false, false, false]
        );
        assert_eq!(l.value.active, 1, "the active tab moved with the split");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn window_state_out_of_range_is_dropped() {
        let ok = WindowState { x: -1920, y: 10, width: 1200, height: 800, maximized: true };
        let mut w = ok;
        w.sanitize();
        assert_eq!(w, ok);
        for bad in [
            WindowState { width: 10, ..ok },
            WindowState { height: 1_000_000, ..ok },
            WindowState { x: i32::MIN, ..ok },
            WindowState { y: 200_000, ..ok },
        ] {
            let mut w = bad;
            w.sanitize();
            assert!(!w.is_set(), "{bad:?}");
        }
    }

    const PRIMARY: Rect = Rect { x: 0, y: 0, w: 1920, h: 1080 };
    const LEFT: Rect = Rect { x: -1280, y: 200, w: 1280, h: 1024 };

    #[test]
    fn a_window_on_a_monitor_stays_put() {
        let r = Rect { x: 100, y: 100, w: 1200, h: 800 };
        assert_eq!(place(r, &[PRIMARY]), r);
        let on_left = Rect { x: -1200, y: 300, w: 1000, h: 700 };
        assert_eq!(place(on_left, &[PRIMARY, LEFT]), on_left);
        // Mostly off screen, but its strip can still be grabbed: kept.
        let hanging = Rect { x: 1700, y: 900, w: 1200, h: 800 };
        assert_eq!(place(hanging, &[PRIMARY]), hanging);
    }

    #[test]
    fn a_window_on_a_missing_monitor_moves_to_a_visible_one() {
        // Saved on the left monitor, which is gone now.
        let r = Rect { x: -1200, y: 300, w: 1000, h: 700 };
        assert_eq!(place(r, &[PRIMARY]), Rect { x: 0, y: 300, w: 1000, h: 700 });
        // Far away and larger than the screen: shrunk onto the primary.
        let r = Rect { x: 5000, y: 5000, w: 2500, h: 1500 };
        assert_eq!(place(r, &[PRIMARY, LEFT]), PRIMARY);
        // Strip above the top of the screen (title bar unreachable).
        let r = Rect { x: 200, y: -500, w: 800, h: 600 };
        assert_eq!(place(r, &[PRIMARY]), Rect { x: 200, y: 0, w: 800, h: 600 });
        // Strip off screen, body over both monitors but more over the left
        // one: moved onto the left one.
        let r = Rect { x: -1000, y: -300, w: 1100, h: 600 };
        assert_eq!(place(r, &[PRIMARY, LEFT]), Rect { x: -1100, y: 200, w: 1100, h: 600 });
        // No monitors known: left to Windows as it was.
        assert_eq!(place(r, &[]), r);
    }

    #[test]
    fn the_session_is_left_alone_without_normal_tabs_unless_the_tabs_are_forgotten() {
        assert!(writes_session(true, false));
        assert!(writes_session(true, true));
        assert!(!writes_session(false, false), "only private windows left: the last save stands");
        assert!(writes_session(false, true), "cleared at exit: the old tabs must not stay on disk");
    }

    fn saved_window(urls: &[&str], at: i32) -> SavedWindow {
        SavedWindow {
            tabs: urls.iter().map(|u| tab(u)).collect(),
            active: 0,
            window: WindowState { x: at, y: at, width: 1000, height: 700, maximized: false },
            ..Default::default()
        }
    }

    #[test]
    fn other_windows_are_saved_with_their_places_and_read_back() {
        let dir = crate::store::tests::temp_dir("others");
        let s = Session {
            tabs: vec![tab("https://a/")],
            active: 0,
            window: WindowState { x: 10, y: 20, width: 1200, height: 800, maximized: true },
            others: vec![saved_window(&["https://b/", "https://c/"], 40), saved_window(&["https://d/"], 80)],
            ..Default::default()
        };
        Store::<Session>::new(&dir).save_now(&s).unwrap();
        let text = std::fs::read_to_string(dir.join("session.json")).unwrap();
        assert!(
            text.starts_with(r#"{"v":1,"tabs":[{"url":"https://a/""#),
            "version and first window as before: {text}"
        );
        assert!(text.contains(r#""window":{"x":10,"y":20,"width":1200,"height":800,"maximized":true}"#), "{text}");
        assert!(text.contains(r#""others":[{"tabs":[{"url":"https://b/""#), "{text}");
        let l = Store::<Session>::new(&dir).load();
        assert_eq!((l.source, l.value), (crate::store::Source::File, s));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_window_writes_no_others_and_an_old_file_reads_as_one_window() {
        let json = serde_json::to_string(&Session { tabs: vec![tab("https://a/")], ..Default::default() }).unwrap();
        assert!(!json.contains("others") && !json.contains("window"), "nothing unset is written: {json}");
        let dir = crate::store::tests::temp_dir("one-window");
        std::fs::write(dir.join("session.json"), r#"{"v":1,"active":0,"tabs":[{"url":"https://a/"}]}"#).unwrap();
        let l = Store::<Session>::new(&dir).load();
        assert_eq!(l.source, crate::store::Source::File);
        assert!(l.value.others.is_empty() && !l.value.window.is_set(), "{:?}", l.value);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hostile_others_or_window_costs_only_itself() {
        let dir = crate::store::tests::temp_dir("others-hostile");
        let first = r#""tabs":[{"url":"https://a/"}],"active":0"#;
        for bad in [
            r#""others":5"#,
            r#""others":"x""#,
            r#""others":null"#,
            r#""others":{"tabs":[{"url":"https://b/"}]}"#,
            r#""others":[3,"x",null,[],{"tabs":5},{"tabs":null}]"#,
            r#""others":[{"tabs":[{"url":"javascript:alert(1)"},{"url":"file:///C:/x"}]}]"#,
            r#""window":5,"others":[]"#,
            r#""window":{"x":"left","width":true}"#,
            r#""window":[1,2,3]"#,
        ] {
            std::fs::write(dir.join("session.json"), format!(r#"{{"v":1,{first},{bad}}}"#)).unwrap();
            let l = Store::<Session>::new(&dir).load();
            assert_eq!(l.source, crate::store::Source::File, "{bad}: the file is read, not moved aside");
            assert_eq!(urls(&l.value), ["https://a/"], "{bad}: the first window is whole");
            assert!(l.value.others.is_empty(), "{bad}: {:?}", l.value.others);
            assert!(!l.value.window.is_set(), "{bad}");
        }
        // A window that is not one among windows that are.
        let text = format!(
            r#"{{"v":1,{first},"others":[{{"tabs":5}},{{"tabs":[{{"url":"https://b/"}}],"window":{{"x":"a"}}}},
            {{"tabs":[{{"url":"https://c/"}}],"active":"last","window":{{"x":7,"y":8,"width":900,"height":600}}}}]}}"#
        );
        std::fs::write(dir.join("session.json"), text).unwrap();
        let l = Store::<Session>::new(&dir).load().value;
        assert_eq!(l.others.len(), 2);
        assert!(!l.others[0].window.is_set(), "a window whose place is junk opens where Windows puts it");
        assert_eq!((l.others[1].window.x, l.others[1].window.width, l.others[1].active), (7, 900, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_windows_and_tabs_of_a_file_are_capped_and_the_first_window_comes_first() {
        // More windows than allowed: the first MAX_WINDOWS - 1 are looked at.
        let mut s = Session {
            tabs: vec![tab("https://a/")],
            others: (0..MAX_WINDOWS + 30).map(|i| saved_window(&["https://w/"], i as i32)).collect(),
            ..Default::default()
        };
        s.sanitize();
        assert_eq!(s.others.len(), MAX_WINDOWS - 1);
        // ... and entries that are no window do not count against the cap.
        let junk = r#"7,"x",null,[1],"#.repeat(MAX_WINDOWS + 30);
        let many = junk + &r#"{"tabs":[{"url":"https://w/"}]},"#.repeat(MAX_WINDOWS + 30);
        let read: Session =
            serde_json::from_str(&format!(r#"{{"tabs":[],"others":[{}{{}}]}}"#, many)).expect("lenient");
        assert_eq!(read.others.len(), MAX_WINDOWS - 1);

        // All windows together hold MAX_TABS tabs, the first window's first.
        let urls = |n: usize, tag: &str| (0..n).map(|i| format!("https://{tag}{i}/")).collect::<Vec<_>>();
        let win = |tag: &str, n: usize| SavedWindow {
            tabs: urls(n, tag).iter().map(|u| tab(u)).collect(),
            ..Default::default()
        };
        let mut s = Session {
            tabs: urls(200, "a").iter().map(|u| tab(u)).collect(),
            others: vec![win("b", 200), win("c", 200), win("d", 50)],
            ..Default::default()
        };
        s.sanitize();
        let counts: Vec<usize> = std::iter::once(s.tabs.len()).chain(s.others.iter().map(|w| w.tabs.len())).collect();
        assert_eq!(counts, [200, 200, 100], "the first window whole, then in order until the tabs run out");
        assert_eq!(counts.iter().sum::<usize>(), MAX_TABS);
    }

    #[test]
    fn a_window_with_no_tab_left_is_dropped_and_places_are_checked() {
        let mut s = Session {
            tabs: vec![tab("https://a/")],
            window: WindowState { x: 5, y: 5, width: 1_000_000, height: 700, maximized: false },
            others: vec![
                saved_window(&["javascript:alert(1)", "about:blank"], 10),
                SavedWindow {
                    window: WindowState { x: i32::MAX, ..saved_window(&[], 0).window },
                    ..saved_window(&["https://b/"], 0)
                },
                SavedWindow { active: 9, ..saved_window(&["https://c/", "https://d/"], 30) },
            ],
            ..Default::default()
        };
        s.sanitize();
        assert!(!s.window.is_set(), "a first window of absurd size has no place");
        assert_eq!(s.others.len(), 2, "the window with nothing to restore is gone");
        assert!(!s.others[0].window.is_set(), "a place far off the screen is dropped");
        assert_eq!((s.others[1].active, s.others[1].window.x), (1, 30), "an active tab past the end is the last one");
    }

    #[test]
    fn a_new_window_opens_beside_the_one_it_was_asked_in() {
        let from = WindowState { x: 100, y: 120, width: 1200, height: 800, maximized: true };
        let at = cascade(from, &[PRIMARY]);
        assert_eq!((at.x, at.y, at.width, at.height, at.maximized), (132, 152, 1200, 800, false));
        // Near the screen's edge it is moved back so it can be grabbed.
        let edge = WindowState { x: 1900, y: 1070, width: 600, height: 400, maximized: false };
        let at = cascade(edge, &[PRIMARY]);
        assert!(at.is_set() && at.x + at.width as i32 <= PRIMARY.w, "{at:?}");
        // No place known: left to Windows.
        assert!(!cascade(WindowState::default(), &[PRIMARY]).is_set());
    }

    fn splits(s: &Session) -> Vec<Option<u16>> {
        s.tabs.iter().map(|t| t.split).collect()
    }

    /// A session file's text, read and cleaned as `store` does it.
    fn read_tabs(tabs: &str) -> Session {
        let mut s: Session = serde_json::from_str(&format!(r#"{{"tabs":[{tabs}]}}"#)).expect("a session");
        s.sanitize();
        s
    }

    #[test]
    fn a_split_pair_and_its_divider_come_back() {
        let mut tabs = Tabs::new();
        let ids = ["https://a/", "https://b/", "https://c/"].map(|url| tabs.add(url, Placement::End));
        assert!(tabs.join(ids[1], ids[2]));
        assert!(tabs.set_ratio(ids[1], Ratio::new(300)));
        let s = Session::capture(&tabs);
        assert_eq!(splits(&s), [None, Some(300), None]);
        let json = serde_json::to_string(&s).expect("json");
        assert_eq!(json.matches("\"split\"").count(), 1, "written on the left tab only: {json}");
        let mut back: Session = serde_json::from_str(&json).expect("a session");
        back.sanitize();
        assert_eq!(back, s);
    }

    #[test]
    fn a_pair_with_a_half_that_is_not_saved_is_not_saved_as_one() {
        // A blank tab is not saved, so what follows it must not take its place.
        let mut tabs = Tabs::new();
        let ids = ["https://a/", crate::url::BLANK, "https://c/"].map(|url| tabs.add(url, Placement::End));
        assert!(tabs.join(ids[0], ids[1]));
        let s = Session::capture(&tabs);
        assert_eq!(urls(&s), ["https://a/", "https://c/"]);
        assert_eq!(splits(&s), [None, None]);
        // Nor one cut in two by the cap.
        let mut tabs = Tabs::new();
        let ids: Vec<TabId> = (0..=MAX_TABS).map(|i| tabs.add(&format!("https://{i}/"), Placement::End)).collect();
        assert!(tabs.join(ids[MAX_TABS - 1], ids[MAX_TABS]));
        let s = Session::capture(&tabs);
        assert_eq!((s.tabs.len(), s.tabs.last().and_then(|t| t.split)), (MAX_TABS, None));
    }

    #[test]
    fn a_hand_edited_file_makes_no_pair_that_cannot_be_one() {
        let a = r#"{"url":"https://a/","split":500}"#;
        let b = r#"{"url":"https://b/","split":500}"#;
        let c = r#"{"url":"https://c/","split":500}"#;
        let plain = r#"{"url":"https://p/"}"#;
        // Three in a row that all say so: one pair, the first two.
        assert_eq!(splits(&read_tabs(&format!("{a},{b},{c}"))), [Some(500), None, None]);
        // No tab after it.
        assert_eq!(splits(&read_tabs(a)), [None]);
        // The other half is not brought back.
        let gone = r#"{"url":"file:///x"}"#;
        assert_eq!(splits(&read_tabs(&format!("{a},{gone},{plain}"))), [None, None]);
        // Either half pinned.
        let pinned = r#"{"url":"https://d/","pinned":true,"split":500}"#;
        assert_eq!(splits(&read_tabs(&format!("{a},{pinned}"))), [None, None]);
        assert_eq!(splits(&read_tabs(&format!("{pinned},{plain}"))), [None, None]);
        // A pair stays one when a pinned tab after it moves to the front.
        let s = read_tabs(&format!("{a},{plain},{pinned}"));
        assert_eq!(urls(&s), ["https://d/", "https://a/", "https://p/"]);
        assert_eq!(splits(&s), [None, Some(500), None]);
    }

    #[test]
    fn a_saved_divider_is_bounded_and_anything_else_is_no_pair() {
        let ratio = |value: &str| {
            let tabs = format!(r#"{{"url":"https://a/","split":{value}}},{{"url":"https://b/"}}"#);
            read_tabs(&tabs).tabs[0].split
        };
        assert_eq!(ratio("0"), Some(Ratio::MIN));
        assert_eq!(ratio("321"), Some(321));
        assert_eq!(ratio("70000"), Some(Ratio::MAX));
        assert_eq!(ratio("18446744073709551615"), Some(Ratio::MAX));
        for value in ["null", "-1", "0.5", "1e300", "\"500\"", "\"NaN\"", "true", "[500]", "{}"] {
            assert_eq!(ratio(value), None, "{value}");
        }
    }

    #[test]
    fn a_tab_taken_out_of_a_saved_window_takes_its_pair_with_it() {
        let mut tabs = vec![tab("https://a/"), tab("https://b/"), tab("https://c/"), tab("https://d/")];
        tabs[0].split = Some(400);
        tabs[2].split = Some(600);
        let mut kept = tabs.clone();
        retain_tabs(&mut kept, |t| t.url != "https://b/");
        assert_eq!(kept.iter().map(|t| t.split).collect::<Vec<_>>(), [None, Some(600), None]);
        let mut kept = tabs.clone();
        retain_tabs(&mut kept, |t| t.url != "https://a/");
        assert_eq!(kept.iter().map(|t| t.split).collect::<Vec<_>>(), [None, Some(600), None]);
        let mut kept = tabs;
        retain_tabs(&mut kept, |t| t.url != "https://d/");
        assert_eq!(kept.iter().map(|t| t.split).collect::<Vec<_>>(), [Some(400), None, None]);
    }
}
