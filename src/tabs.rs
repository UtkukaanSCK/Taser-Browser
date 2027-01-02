//! Tab list state. Rust is the only owner; the UI just renders `to_json()`.

use crate::containers::ContainerId;
use crate::history::{self, Candidate, SuggestSource};
use crate::settings::Section;
use crate::url::display_url;
use std::time::{Duration, Instant};

mod groups;
mod spaces;
mod split;
#[cfg(test)]
pub use groups::MAX_GROUP_NAME;
pub use groups::is_unseen;
pub use groups::{GroupColor, GroupId, GroupName, TabGroup};
pub use spaces::{MAX_SPACES, Space, SpaceId};
pub use split::{Ratio, Split};

/// Most open tabs the address bar offers to switch to.
pub const MAX_TAB_SUGGESTIONS: usize = 3;
/// Most tabs looked at for those (in strip order); a window with more is
/// searched in its first ones only.
pub const MAX_TABS_SEARCHED: usize = 1000;

pub type TabId = u32;

/// The side of a tab the items that close several tabs act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Beside {
    /// "Close other tabs".
    Others,
    /// "Close tabs to the right".
    After,
}

/// Hands out tab ids: one counter for the whole browser, not one per window,
/// so an id never names two tabs and a tab moved between windows keeps its
/// id (the per-tab maps in `privacy` and `native` are keyed by it).
#[derive(Debug)]
pub struct TabIds {
    next: TabId,
}

impl Default for TabIds {
    fn default() -> Self {
        Self { next: 1 }
    }
}

impl TabIds {
    /// An id no tab has had, and none will have again.
    pub fn next(&mut self) -> TabId {
        let id = self.next;
        self.next += 1;
        id
    }
}

/// What a tab shows: a web page in a content webview, or a page of Taser's own
/// (made by the app, in the UI profile; never a content tab). The kind is
/// fixed by the address the tab is made with and only `Tabs::make_web`
/// changes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabKind {
    Web,
    /// The settings page (`taser://settings`), at a section.
    Settings(Section),
}

/// Whether a tab's page runs, or is suspended (`sleep`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Rest {
    /// In use, or not looked at yet.
    #[default]
    Awake,
    /// Not in use since then.
    Unused(Instant),
    /// Due: the profile is being asked whether its site may notify.
    Checking,
    /// Suspension asked for, and not refused.
    Asleep,
}

impl Rest {
    /// The state at `now` of a tab that sleeps once unused for `after`
    /// (None: tabs do not sleep). A tab in use starts its time over.
    pub fn advance(self, after: Option<Duration>, in_use: bool, now: Instant) -> Rest {
        let Some(after) = after.filter(|_| !in_use) else { return Rest::Awake };
        match self {
            Rest::Awake => Rest::Unused(now),
            Rest::Unused(since) if now.saturating_duration_since(since) >= after => Rest::Checking,
            other => other,
        }
    }

    /// When `advance` next has something to do with no other change.
    pub fn due(self, after: Option<Duration>) -> Option<Instant> {
        match self {
            Rest::Unused(since) => since.checked_add(after?),
            Rest::Awake | Rest::Checking | Rest::Asleep => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    pub id: TabId,
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
    /// The tab whose page opened this one (for its group, and to
    /// go back to when this one closes itself).
    pub opener: Option<TabId>,
    /// The page's favicon as a validated `data:image/png;base64,` URL.
    pub favicon: Option<String>,
    /// `favicon` changed since the UI last got it (see `render_json`).
    icon_dirty: bool,
    /// The page is playing audio (shown even while muted).
    pub audible: bool,
    pub muted: bool,
    /// Page zoom in whole percent (100 = actual size), as WebView2 last
    /// reported it. A web tab starts at the default zoom (`page_tools`);
    /// a settings tab is always at 100.
    pub zoom: u16,
    /// The next navigation to start was asked for by the user (address
    /// bar, a picked suggestion); taken by that navigation (see `history`).
    pub user_nav_next: bool,
    /// The navigation in progress, if the user started it (its id).
    pub user_nav: Option<u64>,
    /// The address the page last committed (`url` may already show a typed
    /// one): where its title changes go in history.
    pub page_url: String,
    /// The page's document changed and has not named itself yet: `title` is
    /// still the one before (see `own_title`).
    pub title_stale: bool,
    /// The address a window handed to a page was asked for, until the tab is
    /// given its first one (`set_url`). The opener chose it and can write into
    /// the blank page still there, so the address bar must not name it: `url`
    /// is `about:blank` meanwhile.
    pending: Option<String>,
    /// A blank tab the app itself opened (or sent to `about:blank`), not
    /// navigated since: the only kind the new tab page is written into, as
    /// running a script in a page counts as a user gesture there.
    pub new_tab_page: bool,
    /// The number of the new tab page's picture that page was last sent, 0
    /// for none (`newtab::refresh`).
    pub new_tab_picture: std::cell::Cell<u32>,
    /// Where the new tab page was last told it sits in the window
    /// (`newtab::place_script`), the numbers as bits (a tab is `Eq`); all 0
    /// for a page not told.
    pub new_tab_placed: std::cell::Cell<[u64; 3]>,
    /// The tab's webview was made with the new tab page's background in
    /// place of WebView2's white, and has not had white back yet (see
    /// `App::create_view`).
    pub blank_tint: bool,
    /// Its reader view is up (see `reader`): the strip's Back leaves it.
    pub reading: bool,
    /// Pinned: kept at the left of the strip, narrow, not closed by the
    /// user until unpinned. Only `Tabs` sets it, so pinned tabs always come
    /// first (see `set_pinned`).
    pinned: bool,
    /// Its tab group. Only `Tabs` sets it (see `groups`).
    group: Option<GroupId>,
    kind: TabKind,
    /// Whether the page sleeps (`sleep`).
    pub rest: Rest,
    /// Whether the page is to be closed for having slept long (`tab_release`).
    pub release: crate::tab_release::Release,
    /// How far down the page closed there was scrolled, with its address.
    pub scroll_to: Option<(String, u32)>,
    /// The page has asked for a permission since it was loaded. Nothing says
    /// when such a question is answered, so the tab does not sleep.
    pub asked_permission: bool,
    /// The container the tab is in (`containers`): set as the tab is made,
    /// before its webview, and never changed.
    pub container: Option<ContainerId>,
    /// How often the page took the keyboard from beside without a press,
    /// since the user last went to it. Only `Tabs` sets it (`note_grab`).
    grabs: u8,
}

impl Tab {
    pub fn pinned(&self) -> bool {
        self.pinned
    }

    pub fn group(&self) -> Option<GroupId> {
        self.group
    }

    /// The tab's webview was given to the page that asked for it (see
    /// `pending`). A tab opened in the `background` has nothing else to be
    /// told apart by, so its strip label names the address until the page
    /// has a title (an empty window has none to name).
    pub fn hand_over(&mut self, background: bool) {
        let asked = std::mem::replace(&mut self.url, crate::url::BLANK.to_owned());
        if background && asked != crate::url::BLANK {
            self.title = placeholder_title(&asked);
        }
        self.pending = Some(asked);
    }

    /// The address bar shows `url` from now on: the page committed it (or
    /// gave up on its load), or the user sent the tab there.
    pub fn set_url(&mut self, url: String) {
        if let Some(asked) = self.pending.take()
            && self.title == placeholder_title(&asked)
        {
            self.title.clear();
        }
        self.url = url;
    }

    /// Where the tab is or is headed: what a saved session, "reopen closed
    /// tab" and a move to another window keep. Each loads it as a plain tab,
    /// which no page holds, so it may be shown there.
    pub fn address(&self) -> &str {
        self.pending.as_deref().unwrap_or(&self.url)
    }

    /// False for an address too long to keep whole: what is kept of it is cut
    /// (`url::cap_url`), another address, so it is never loaded again.
    pub fn address_is_whole(&self) -> bool {
        self.address().len() <= crate::url::MAX_URL_LEN
    }

    /// The title when it is of `address`, else none: what is kept with that
    /// address (the session, "reopen closed tab"). A typed address is the
    /// tab's before its page is in, and until then the title is still the old
    /// page's, or the blank page's. The same after a new page is in and before
    /// it has named itself.
    pub fn own_title(&self) -> &str {
        let page_is_in = self.page_url == self.address() && !self.title_stale;
        // No page yet and none on the way: a restored tab nobody has shown, or
        // the settings tab, which Taser titles itself.
        let at_rest = self.page_url.is_empty() && !self.loading && self.address() == self.url;
        if page_is_in || at_rest { &self.title } else { "" }
    }

    /// A blank tab, not one still waiting for its first page.
    pub fn is_blank(&self) -> bool {
        self.url == crate::url::BLANK && self.pending.is_none()
    }

    /// The tab shows a web page, not a page of Taser's own: only then does
    /// it have a content webview, history, zoom and a site behind it.
    pub fn is_web(&self) -> bool {
        self.kind == TabKind::Web
    }

    /// The section of the settings page the tab is at; None for any other tab.
    pub fn settings_section(&self) -> Option<Section> {
        match self.kind {
            TabKind::Settings(section) => Some(section),
            TabKind::Web => None,
        }
    }
}

#[derive(Debug, Default)]
pub struct Tabs {
    tabs: Vec<Tab>,
    active: Option<TabId>,
    /// Every tab, the most recently used first: what Ctrl+Tab walks when it
    /// goes by use (`walk`). The first is the active tab, except during a walk.
    recent: Vec<TabId>,
    /// Where in `recent` the walk under way is; None when there is none.
    walk: Option<usize>,
    /// The tab groups, in the order they were made (see `groups`).
    groups: Vec<TabGroup>,
    /// The pairs shown side by side (see `split`).
    splits: Vec<Split>,
    /// The workspaces (see `spaces`), none or at least two. Everything above
    /// is the strip of the one at `shown`; the others hold their own.
    spaces: Vec<Space>,
    shown: usize,
}

/// Where a new tab goes in the strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Ctrl+T / "+" button: at the end.
    End,
    /// Opened by this tab's page: at the end too, or at the end of the
    /// opener's group, which it joins.
    OpenedBy(TabId),
    /// At this index (clamped to the end): a reopened tab goes back where it was.
    At(usize),
}

/// Window caption for the active tab: `<title> - Taser`, or just the app
/// name for a blank tab or one without a title yet. A private window's name
/// says so ("Taser (private)"; the taskbar and Alt+Tab show it).
pub fn window_title(tab: Option<&Tab>, private: bool) -> String {
    let app = if private { crate::i18n::t("window.title-private") } else { "Taser" };
    match tab {
        Some(t) if t.url != crate::url::BLANK && !t.title.trim().is_empty() => format!("{} - {app}", t.title.trim()),
        _ => app.to_string(),
    }
}

impl Tabs {
    pub fn new() -> Self {
        Self::default()
    }

    /// How many tabs the strip has (those of the shown workspace).
    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    /// How many tabs all the workspaces have together.
    pub fn total(&self) -> usize {
        self.iter().count()
    }

    /// The strip has no tab. In a window with workspaces that never lasts
    /// (`App::fill`).
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn active(&self) -> Option<TabId> {
        self.active
    }

    /// Every tab of every workspace: the strip's in order, then the others'.
    pub fn iter(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.iter().chain(self.resting())
    }

    /// A tab of any workspace, as every lookup by id alone: a page out of
    /// sight still reports to its tab. What goes by strip position knows the
    /// strip's only.
    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.iter().find(|t| t.id == id)
    }

    pub fn get_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        match self.index_of(id) {
            Some(i) => self.tabs.get_mut(i),
            None => self.resting_mut().find(|t| t.id == id),
        }
    }

    /// The tab showing the settings page, if there is one.
    pub fn settings_tab(&self) -> Option<TabId> {
        self.settings_tabs().next()
    }

    /// Every tab showing the settings page, in `iter`'s order.
    pub fn settings_tabs(&self) -> impl Iterator<Item = TabId> + '_ {
        self.iter().filter(|t| t.settings_section().is_some()).map(|t| t.id)
    }

    /// Moves settings tab `id` to `section`. False for a tab that is not one.
    pub fn set_section(&mut self, id: TabId, section: Section) -> bool {
        let Some(t) = self.get_mut(id).filter(|t| t.settings_section().is_some()) else { return false };
        t.kind = TabKind::Settings(section);
        true
    }

    /// Settings tab `id` becomes the web page at `url` (typed in its address
    /// bar): no page of Taser's own any more. The caller drops its webview.
    /// False for a tab that is not a settings tab.
    pub fn make_web(&mut self, id: TabId, url: &str) -> bool {
        let Some(t) = self.get_mut(id).filter(|t| !t.is_web()) else { return false };
        t.kind = TabKind::Web;
        t.url = url.to_string();
        t.title.clear();
        t.favicon = None;
        t.icon_dirty = true;
        true
    }

    /// Gives every settings tab `title` (the language changed).
    pub fn retitle_settings(&mut self, title: &str) {
        let settings = |t: &&mut Tab| t.settings_section().is_some();
        for t in self.tabs.iter_mut().filter(settings) {
            t.title = title.to_string();
        }
        for t in self.resting_mut().filter(settings) {
            t.title = title.to_string();
        }
    }

    /// Every tab, in `iter`'s order.
    pub fn ids(&self) -> impl Iterator<Item = TabId> + '_ {
        self.iter().map(|t| t.id)
    }

    /// Position of tab `id` in the strip.
    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    /// The tab at strip position `i`.
    pub fn nth(&self, i: usize) -> Option<TabId> {
        self.tabs.get(i).map(|t| t.id)
    }

    /// Adds a tab under `id` (from `TabIds::next`) and returns it. Does not
    /// activate it. One a page opened goes to that page's workspace.
    pub fn insert(&mut self, id: TabId, url: &str, placement: Placement) -> TabId {
        if let Placement::OpenedBy(opener) = placement
            && let Some(strip) = self.resting_strip_of(opener)
        {
            return strip.insert(id, url, placement);
        }
        let tab = Tab {
            id,
            url: url.to_string(),
            title: String::new(),
            loading: false,
            can_back: false,
            can_forward: false,
            opener: match placement {
                Placement::OpenedBy(opener) => Some(opener),
                Placement::End | Placement::At(_) => None,
            },
            favicon: None,
            icon_dirty: false,
            audible: false,
            muted: false,
            zoom: 100,
            user_nav_next: false,
            user_nav: None,
            page_url: String::new(),
            pending: None,
            new_tab_page: false,
            new_tab_picture: Default::default(),
            new_tab_placed: Default::default(),
            title_stale: false,
            blank_tint: false,
            reading: false,
            grabs: 0,
            pinned: false,
            group: None,
            kind: if url == crate::url::SETTINGS_URL { TabKind::Settings(Section::default()) } else { TabKind::Web },
            rest: Rest::Awake,
            release: Default::default(),
            scroll_to: None,
            asked_permission: false,
            container: None,
        };
        let at = match placement {
            Placement::End | Placement::OpenedBy(_) => self.tabs.len(),
            Placement::At(i) => i.min(self.tabs.len()),
        };
        // A new tab is never pinned: it goes after the pinned ones (a
        // tab reopened where a pinned one now is).
        let mut at = at.max(self.pinned_count());
        // A tab opened from a grouped one joins the group, within it; any
        // other one goes past a group it would have split.
        let group = tab.opener.and_then(|o| self.get(o)?.group);
        at = match group.and_then(|g| self.group_run(g)) {
            Some(run) => at.clamp(run.start, run.end),
            None => self.past_groups(at),
        };
        at = self.past_splits(at);
        self.tabs.insert(at, Tab { group, ..tab });
        // A tab not yet shown was used longest ago.
        self.recent.push(id);
        if self.active.is_none() {
            self.active = Some(id);
            self.used(id);
        }
        id
    }

    /// The tabs, other than the active one, whose web address or title
    /// matches typed `text`, best first, at most `limit`: what the address
    /// bar offers to switch to. Ranked as history is (`history::rank`), from
    /// the address and title Taser already holds for each tab, nothing from
    /// the page. A tab without a web address (a blank one, an extension's
    /// page) is never offered. Addresses are matched and shown as
    /// `shown_address` gives them; of two tabs on the same one, the first.
    pub fn matching(&self, text: &str, limit: usize) -> Vec<TabMatch> {
        let open = OpenTabs::new(self.iter(), self.active);
        let found = history::rank(text, &[&open], history::now_secs(), limit);
        found
            .into_iter()
            .filter_map(|s| {
                let id = open.offers.iter().find(|o| o.url == s.u)?.id;
                Some(TabMatch { id, url: s.u, title: s.t })
            })
            .collect()
    }

    /// Makes `id` the active tab, and its workspace the shown one. Returns
    /// false if no such tab.
    pub fn activate(&mut self, id: TabId) -> bool {
        if self.index_of(id).is_none() && !self.show_space_of(id) {
            return false;
        }
        self.commit_walk();
        self.active = Some(id);
        self.used(id);
        self.settle_groups();
        true
    }

    /// `id` is the tab used last.
    fn used(&mut self, id: TabId) {
        self.recent.retain(|t| *t != id);
        self.recent.insert(0, id);
    }

    /// One Ctrl+Tab by order of use: the next tab used less recently
    /// (`reverse`: more recently), around the ends, made active. The order
    /// stays as it is until `commit_walk`, so repeated presses go further.
    /// Tabs of collapsed groups are passed over. None, and nothing changes,
    /// with fewer than two tabs to step between.
    pub fn walk(&mut self, reverse: bool) -> Option<TabId> {
        let n = self.recent.len();
        if n < 2 {
            return None;
        }
        let from = self.walk.unwrap_or(0);
        let shown = |id: TabId| self.get(id).is_some_and(|t| !self.is_hidden(t));
        let (to, id) = (1..n)
            .map(|step| if reverse { (from + n - step) % n } else { (from + step) % n })
            .filter_map(|to| Some((to, *self.recent.get(to)?)))
            .find(|&(_, id)| shown(id))?;
        self.walk = Some(to);
        self.active = Some(id);
        Some(id)
    }

    /// A walk is under way (Ctrl is still held).
    pub fn walking(&self) -> bool {
        self.walk.is_some()
    }

    /// Ends the walk: the tab it is at is the one used last.
    pub fn commit_walk(&mut self) {
        if self.walk.take().is_some()
            && let Some(id) = self.active
        {
            self.used(id);
        }
    }

    /// Removes a tab. If it was active, its split partner becomes active, else
    /// the tab to its right (or else left): one of its own group while that
    /// has any, then one a collapsed group does not hide if there is one.
    /// Returns false if no such tab.
    pub fn close(&mut self, id: TabId) -> bool {
        self.take(id).is_some()
    }

    /// Takes tab `id` out of the list, whole (title, zoom, pinned state, opener),
    /// for another window's list (`adopt`). Like `close`, another tab becomes
    /// active if it was. A pair it was in comes apart.
    pub fn take(&mut self, id: TabId) -> Option<Tab> {
        if let Some(strip) = self.resting_strip_of(id) {
            return strip.take(id);
        }
        let i = self.index_of(id)?;
        self.commit_walk();
        let partner = self.partner(id);
        self.separate(id);
        let tab = self.tabs.remove(i);
        self.recent.retain(|t| *t != id);
        if self.active == Some(id) {
            let shown = |t: &&Tab| !self.is_hidden(t);
            // A group's tabs are next to each other, so its nearest is beside `i`.
            let mate = |j: usize| self.tabs.get(j).filter(|t| t.group.is_some() && t.group == tab.group);
            let near = mate(i).or_else(|| mate(i.checked_sub(1)?));
            let near = near.or_else(|| self.tabs[i..].iter().find(shown));
            let near = near.or_else(|| self.tabs[..i].iter().rev().find(shown));
            let near = near.or_else(|| self.tabs.get(i)).or_else(|| self.tabs.last()).map(|t| t.id);
            self.active = partner.or(near);
            if let Some(next) = self.active {
                self.used(next);
            }
        }
        self.settle_groups();
        Some(tab)
    }

    /// Whether `tab`, of another window, may come here: a window has one
    /// settings tab.
    pub fn takes(&self, tab: &Tab) -> bool {
        tab.is_web() || self.settings_tab().is_none()
    }

    /// Puts a tab from another window's list (`take`) at the end of this one, or
    /// at the end of the pinned tabs if it is pinned, and makes it active.
    /// It keeps its id, so the per-tab state kept by id stays valid, and
    /// leaves its group behind. False, and nothing changes, if a tab with that
    /// id is here already.
    pub fn adopt(&mut self, mut tab: Tab) -> bool {
        if self.get(tab.id).is_some() {
            return false;
        }
        // This window's strip has not had the icon yet (even a strip that is
        // ready), and the tab that opened it is in the other window.
        tab.icon_dirty = true;
        tab.opener = None;
        tab.group = None;
        let at = if tab.pinned { self.pinned_count() } else { self.tabs.len() };
        self.commit_walk();
        self.active = Some(tab.id);
        self.used(tab.id);
        self.tabs.insert(at, tab);
        self.settle_groups();
        true
    }

    /// Moves tab `id` to strip position `to` (the others close up around it;
    /// its split partner comes with it) and into `group`, what the strip drew around it there, when that holds
    /// (see `dropped_into`). False, and nothing changes, for an unknown tab, a
    /// position past the end or across the pinned tabs' end (they stay among
    /// themselves), or when neither the place nor the group would change. A
    /// moved tab forgets its opener: the user placed it, so it is a
    /// tab of its own from then on.
    pub fn move_to(&mut self, id: TabId, to: usize, group: Option<GroupId>) -> bool {
        let Some(from) = self.index_of(id) else { return false };
        if to >= self.tabs.len() || !self.group(from).contains(&to) {
            return false;
        }
        let was = self.tabs[from].group;
        let unit = self.unit(from);
        let (old, len) = (unit.start, unit.len());
        // A pair moves as far as the half that was dragged.
        let among = self.group(from);
        let start = (old + to).saturating_sub(from).min(among.end.saturating_sub(len)).max(among.start);
        let moved = self.lift(unit);
        let start = if start == old { old } else { self.past_splits_moving(start, start > old) };
        self.put(start, moved);
        let now = self.dropped_into(start..start + len, group, start == old);
        if start == old && now == was {
            return false;
        }
        for tab in &mut self.tabs[start..start + len] {
            tab.opener = None;
            tab.group = now;
        }
        self.settle_groups();
        true
    }

    /// How many tabs are pinned: they are the first ones in the strip.
    pub fn pinned_count(&self) -> usize {
        self.tabs.iter().take_while(|t| t.pinned).count()
    }

    /// The strip positions of the group the tab at `i` belongs to: the
    /// pinned tabs or the others.
    pub fn group(&self, i: usize) -> std::ops::Range<usize> {
        let pinned = self.pinned_count();
        if i < pinned { 0..pinned } else { pinned..self.tabs.len() }
    }

    /// Pins or unpins tab `id`. A tab being pinned goes to the end of the
    /// pinned tabs; one being unpinned to the start of the others, so it
    /// stays next to where it was. Like a move, it forgets its opener. True
    /// if it changed.
    pub fn set_pinned(&mut self, id: TabId, on: bool) -> bool {
        let Some(from) = self.index_of(id) else { return false };
        if self.tabs[from].pinned == on {
            return false;
        }
        // A pinned tab is in no pair.
        self.separate(id);
        let mut tab = self.tabs.remove(from);
        tab.pinned = on;
        tab.group = None;
        tab.opener = None;
        let to = self.pinned_count();
        self.tabs.insert(to, tab);
        self.settle_groups();
        true
    }

    /// The tabs that closing `side` of tab `anchor` closes, in strip order:
    /// every one there that is not pinned, those in a collapsed group among
    /// them. None for a tab that is not here.
    pub fn beside(&self, anchor: TabId, side: Beside) -> Vec<TabId> {
        let Some(at) = self.index_of(anchor) else { return Vec::new() };
        let after = match side {
            Beside::Others => 0,
            Beside::After => at + 1,
        };
        self.tabs.iter().skip(after).filter(|t| t.id != anchor && !t.pinned).map(|t| t.id).collect()
    }

    /// Of `asked` (what `beside` gave when the user was asked), the tabs still
    /// to close: here and not pinned, in strip order. None once `anchor` has
    /// left.
    pub fn still_beside(&self, anchor: TabId, asked: &[TabId]) -> Vec<TabId> {
        let mut ids = self.beside(anchor, Beside::Others);
        ids.retain(|id| asked.contains(id));
        ids
    }

    /// Puts tab `copy` right after tab `original`, where a duplicate belongs:
    /// pinned if the original is, and in its group if it is in one. False,
    /// and nothing changes, unless both are here and differ.
    pub fn place_after(&mut self, copy: TabId, original: TabId) -> bool {
        let Some(from) = self.index_of(copy).filter(|_| copy != original) else { return false };
        let Some((pinned, group)) = self.get(original).map(|t| (t.pinned, t.group)) else { return false };
        let tab = self.tabs.remove(from);
        let at = self.past_splits(self.index_of(original).map_or(self.tabs.len(), |i| i + 1));
        self.tabs.insert(at, Tab { pinned, group, opener: None, ..tab });
        self.settle_groups();
        true
    }

    /// Sets a tab's favicon. True if it changed (the UI then gets it once).
    pub fn set_favicon(&mut self, id: TabId, icon: Option<String>) -> bool {
        let Some(t) = self.get_mut(id) else { return false };
        if t.favicon == icon {
            return false;
        }
        t.favicon = icon;
        t.icon_dirty = true;
        true
    }

    /// The UI lost its icons (it was reloaded): send every one again.
    pub fn resend_icons(&mut self) {
        for t in &mut self.tabs {
            t.icon_dirty = true;
        }
    }

    /// The UI has the icons from the last `render_json`.
    pub fn icons_sent(&mut self) {
        for t in &mut self.tabs {
            t.icon_dirty = false;
        }
    }

    /// The tab `step` positions away from the active one, wrapping around,
    /// counting only tabs no collapsed group hides.
    pub fn cycle(&self, step: isize) -> Option<TabId> {
        let active = self.active?;
        let shown: Vec<TabId> = self.tabs.iter().filter(|t| !self.is_hidden(t)).map(|t| t.id).collect();
        let i = shown.iter().position(|&id| id == active)? as isize;
        let n = shown.len() as isize;
        shown.get((i + step).rem_euclid(n) as usize).copied()
    }

    /// Serializes the state the UI needs, without favicons (logs, tests).
    #[cfg(any(test, feature = "selftest"))]
    pub fn to_json(&self) -> String {
        self.json(false)
    }

    /// `to_json` plus `"icon"` (a data URL or null) for each tab whose favicon
    /// changed since `icons_sent`. Icons are up to ~43 KB each, so they are
    /// not resent on every render; the UI keeps the last one per tab.
    pub fn render_json(&self) -> String {
        self.json(true)
    }

    fn json(&self, icons: bool) -> String {
        let mut s = String::with_capacity(64 + self.tabs.len() * 180);
        s.push_str("{\"active\":");
        s.push_str(&self.active.unwrap_or(0).to_string());
        s.push_str(",\"tabs\":[");
        for (i, t) in self.tabs.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str("{\"id\":");
            s.push_str(&t.id.to_string());
            s.push_str(",\"url\":");
            push_json_str(&mut s, &display_url(&t.url));
            s.push_str(",\"title\":");
            push_json_str(&mut s, &t.title);
            s.push_str(",\"loading\":");
            s.push_str(bool_str(t.loading));
            s.push_str(",\"back\":");
            s.push_str(bool_str(t.can_back || t.reading));
            s.push_str(",\"fwd\":");
            s.push_str(bool_str(t.can_forward));
            s.push_str(",\"audio\":");
            s.push_str(bool_str(t.audible));
            s.push_str(",\"muted\":");
            s.push_str(bool_str(t.muted));
            s.push_str(",\"zoom\":");
            s.push_str(&t.zoom.to_string());
            s.push_str(",\"pinned\":");
            s.push_str(bool_str(t.pinned));
            if let Some(split) = self.split_of(t.id) {
                s.push_str(if split.left == t.id { ",\"split\":\"left\"" } else { ",\"split\":\"right\"" });
            }
            if t.settings_section().is_some() {
                s.push_str(",\"kind\":\"settings\"");
            }
            if let Some(c) = t.container {
                s.push_str(",\"container\":");
                s.push_str(&c.get().to_string());
            }
            if let Some(group) = t.group {
                s.push_str(",\"group\":");
                s.push_str(&group.0.to_string());
            }
            if icons && t.icon_dirty {
                s.push_str(",\"icon\":");
                match &t.favicon {
                    Some(icon) => push_json_str(&mut s, icon),
                    None => s.push_str("null"),
                }
            }
            s.push('}');
        }
        s.push(']');
        for (i, g) in self.groups_in_order().enumerate() {
            s.push_str(if i == 0 { ",\"groups\":[" } else { "," });
            s.push_str("{\"id\":");
            s.push_str(&g.id.0.to_string());
            s.push_str(",\"name\":");
            push_json_str(&mut s, &g.shown_name());
            s.push_str(",\"color\":");
            push_json_str(&mut s, g.color.name());
            s.push_str(",\"collapsed\":");
            s.push_str(bool_str(g.collapsed));
            s.push('}');
        }
        if !self.groups.is_empty() {
            s.push(']');
        }
        if let Some(space) = self.space_shown() {
            s.push_str(",\"space\":");
            push_json_str(&mut s, &space.shown_name());
        }
        s.push('}');
        s
    }
}

fn bool_str(b: bool) -> &'static str {
    if b { "true" } else { "false" }
}

/// Appends `v` as a JSON string literal. Escapes everything that could break
/// out of a `<script>`-less `evaluate_script` call too (U+2028/2029, `<`).
pub fn push_json_str(out: &mut String, v: &str) {
    out.push('"');
    for c in v.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003c"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// An open tab the address bar offers to switch to (`Tabs::matching`).
#[derive(Debug, PartialEq)]
pub struct TabMatch {
    pub id: TabId,
    /// The tab's address as `shown_address` gives it.
    pub url: String,
    pub title: String,
}

/// A tab's address as a suggestion shows and matches it: as kept in
/// history (no `#fragment`, no `user:password@`) and as the address box
/// shows it (an ASCII host). Never the raw address, so a row cannot show
/// `https://bank.example@evil.example/` or a password, nor match on them.
pub fn shown_address(url: &str) -> String {
    crate::policy::display(&history::normalize(url)).into_owned()
}

/// The strip label of a handed window's background tab (`Tab::hand_over`),
/// no longer than a page's title is kept.
fn placeholder_title(url: &str) -> String {
    shown_address(url).chars().take(512).collect()
}

/// One tab `matching` may offer.
struct Offer<'a> {
    id: TabId,
    url: String,
    title: &'a str,
}

/// The tabs `matching` may offer, as a source for `history::rank`: one per
/// shown address, so tabs on the same page leave room for others. Each
/// counts as visited once, now, so only how well it matches orders them.
struct OpenTabs<'a> {
    offers: Vec<Offer<'a>>,
}

impl<'a> OpenTabs<'a> {
    fn new(tabs: impl Iterator<Item = &'a Tab>, skip: Option<TabId>) -> Self {
        let mut seen = std::collections::HashSet::new();
        let offers = tabs
            .take(MAX_TABS_SEARCHED)
            .filter(|t| Some(t.id) != skip && history::recordable(&t.url))
            .filter_map(|t| {
                let url = shown_address(&t.url);
                seen.insert(url.clone()).then_some(Offer { id: t.id, url, title: &t.title })
            })
            .collect();
        OpenTabs { offers }
    }
}

impl SuggestSource for OpenTabs<'_> {
    fn each<'s>(&'s self, f: &mut dyn FnMut(Candidate<'s, '_>)) {
        let now = history::now_secs();
        for o in &self.offers {
            let key = history::url_key(&o.url);
            let tkey = history::search_fold(o.title);
            f(Candidate { url: &o.url, title: o.title, key: &key, tkey: &tkey, last: now, count: 1, weight: 1.0 });
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Each test runs on its own thread, so each has its own counter.
    static TEST_IDS: std::cell::RefCell<TabIds> = std::cell::RefCell::new(TabIds::default());
}

#[cfg(test)]
impl Tabs {
    /// For tests that do not care about the counter: adds a tab under the
    /// next id of a counter of the test's own (the app uses `App::tab_ids`).
    pub fn add(&mut self, url: &str, placement: Placement) -> TabId {
        let id = TEST_IDS.with_borrow_mut(TabIds::next);
        self.insert(id, url, placement)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_address_is_never_taken_for_the_whole_one() {
        let mut t = Tabs::new();
        let id = t.add(crate::url::BLANK, Placement::End);
        let at_cap = format!("https://e.test/{}", "a".repeat(crate::url::MAX_URL_LEN - 15));
        let whole = |t: &mut Tabs, url: String| {
            let tab = t.get_mut(id).expect("just added");
            tab.set_url(url);
            tab.address_is_whole()
        };
        assert!(t.get(id).expect("just added").address_is_whole(), "a blank tab is as good as any");
        assert!(whole(&mut t, at_cap.clone()));
        assert!(!whole(&mut t, crate::url::cap_url(&format!("{at_cap}{}", "b".repeat(50_000)))));
    }

    #[test]
    fn a_window_takes_no_second_settings_tab() {
        let mut here = Tabs::new();
        let mut there = Tabs::new();
        let web = here.add("https://a.test/", Placement::End);
        let settings = here.add(crate::url::SETTINGS_URL, Placement::End);
        let may = |there: &Tabs, id| there.takes(here.get(id).expect("just added"));
        assert!(may(&there, web) && may(&there, settings));
        there.add(crate::url::SETTINGS_URL, Placement::End);
        assert!(may(&there, web) && !may(&there, settings));
    }

    #[test]
    fn closing_after_the_question_takes_only_what_was_asked_about() {
        let mut t = Tabs::new();
        let ids: Vec<TabId> = (0..4).map(|_| t.add("https://a.test/", Placement::End)).collect();
        let asked = t.beside(ids[0], Beside::Others);
        assert_eq!(asked, ids[1..]);
        // Meanwhile: one is pinned, one closes, one opens.
        t.set_pinned(ids[1], true);
        t.close(ids[2]);
        t.add("https://b.test/", Placement::End);
        assert_eq!(t.still_beside(ids[0], &asked), [ids[3]]);
        t.close(ids[0]);
        assert!(t.still_beside(ids[0], &asked).is_empty(), "the anchor is gone");
    }

    #[test]
    fn ids_count_up_from_one_and_never_repeat() {
        let mut ids = TabIds::default();
        let first = ids.next();
        let second = ids.next();
        assert_eq!((first, second), (1, 2));
        // Two lists fed from one counter never share an id.
        let (mut a, mut b) = (Tabs::new(), Tabs::new());
        let x = a.insert(ids.next(), "x", Placement::End);
        let y = b.insert(ids.next(), "y", Placement::End);
        let z = a.insert(ids.next(), "z", Placement::End);
        assert_eq!([x, y, z], [3, 4, 5]);
        a.close(x);
        assert_ne!(ids.next(), x, "a closed tab's id is not handed out again");
    }

    #[test]
    fn a_handed_window_names_no_address_until_it_is_given_one() {
        let mut t = Tabs::new();
        let asked = "https://bank.example:444/login";
        let id = t.add(asked, Placement::End);
        let tab = t.get_mut(id).unwrap();
        tab.hand_over(false);
        assert_eq!((tab.url.as_str(), tab.title.as_str()), (crate::url::BLANK, ""));
        assert_eq!(tab.address(), asked);
        assert!(!tab.is_blank(), "it is waiting for a page");
        assert!(!t.to_json().contains("bank.example"), "nothing drawn names it");
        let tab = t.get_mut(id).unwrap();
        tab.set_url("https://other.example/".into());
        assert_eq!(tab.address(), "https://other.example/");
        assert_eq!(tab.url, "https://other.example/");
        // A load given up: the blank page it was left on.
        tab.hand_over(false);
        tab.set_url(crate::url::BLANK.into());
        assert!(tab.is_blank());
    }

    #[test]
    fn a_handed_background_tab_is_labelled_until_the_page_has_a_title() {
        let mut t = Tabs::new();
        let id = t.add("https://user:secret@a.example/p#f", Placement::End);
        let tab = t.get_mut(id).unwrap();
        tab.hand_over(true);
        assert_eq!(tab.title, "https://a.example/p", "as a suggestion shows it");
        tab.set_url(crate::url::BLANK.into());
        assert_eq!(tab.title, "", "the label of a load given up goes");
        tab.set_url("https://a.example/".into());
        tab.hand_over(true);
        tab.title = "A page".into();
        tab.set_url("https://a.example/".into());
        assert_eq!(tab.title, "A page", "a title of the page's own stays");
        let id = t.add(crate::url::BLANK, Placement::End);
        let tab = t.get_mut(id).unwrap();
        tab.hand_over(true);
        assert_eq!(tab.title, "", "an empty window has no address to name");
    }

    fn order(t: &Tabs) -> Vec<TabId> {
        t.ids().collect()
    }

    fn titled(t: &mut Tabs, url: &str, title: &str) -> TabId {
        let id = t.add(url, Placement::End);
        if let Some(tab) = t.get_mut(id) {
            tab.title = title.into();
        }
        id
    }

    /// The tabs `matching` finds, by id.
    fn found(t: &Tabs, text: &str, limit: usize) -> Vec<TabId> {
        t.matching(text, limit).into_iter().map(|m| m.id).collect()
    }

    #[test]
    fn offers_other_tabs_whose_address_or_title_matches() {
        let mut t = Tabs::new();
        let active = titled(&mut t, "https://news.example/", "Daily news");
        let docs = titled(&mut t, "https://docs.example.org/guide", "The guide");
        let mail = titled(&mut t, "https://mail.example.com/inbox", "Inbox (3) - news letters");
        titled(&mut t, "about:blank", "news");
        titled(&mut t, "chrome-extension://abcdefghijklmnopabcdefghijklmnop/page.html", "news");
        assert_eq!(t.active(), Some(active));
        assert_eq!(found(&t, "docs", 3), [docs], "by address");
        assert_eq!(found(&t, "guide", 3), [docs], "by title (3 characters or more)");
        assert_eq!(found(&t, "news", 3), [mail], "not the active tab, a blank one or an extension's page");
        assert!(found(&t, "th", 3).is_empty(), "short text matches addresses only");
        assert_eq!(found(&t, "the", 3), [docs]);
        assert!(found(&t, "nothing", 3).is_empty());
        assert!(found(&t, "   ", 3).is_empty());
        assert!(found(&t, "docs", 0).is_empty());
        let row = &t.matching("docs", 3)[0];
        assert_eq!((row.url.as_str(), row.title.as_str()), ("https://docs.example.org/guide", "The guide"));
        // Once another tab is active, the first one is offered too.
        assert!(t.activate(docs));
        assert_eq!(found(&t, "news.example", 3), [active]);
    }

    #[test]
    fn a_dotted_or_dotless_i_in_a_title_matches_any_i() {
        let mut t = Tabs::new();
        titled(&mut t, "about:blank", "");
        let dotted = titled(&mut t, "https://a.example/", "İstanbul");
        let dotless = titled(&mut t, "https://b.example/", "ıSTANBUL");
        let english = titled(&mut t, "https://c.example/", "Inbox");
        let mut both = found(&t, "istanbul", 3);
        both.sort_unstable();
        assert_eq!(both, [dotted, dotless]);
        let mut both = found(&t, "ISTANBUL", 3);
        both.sort_unstable();
        assert_eq!(both, [dotted, dotless]);
        assert_eq!(found(&t, "inbox", 3), [english]);
        assert_eq!(found(&t, "INB", 3), [english]);
    }

    #[test]
    fn shows_and_matches_no_userinfo_or_fragment() {
        let mut t = Tabs::new();
        titled(&mut t, "about:blank", "");
        let spoof = titled(&mut t, "https://bank.example:secret@evil.example/login#top", "Log in");
        assert!(found(&t, "bank", 3).is_empty(), "text before the @ is not the address");
        assert!(found(&t, "secret", 3).is_empty(), "nor is a password");
        assert!(found(&t, "top", 3).is_empty(), "nor the fragment");
        let rows = t.matching("evil", 3);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].id, rows[0].url.as_str()), (spoof, "https://evil.example/login"));
    }

    #[test]
    fn offers_each_address_once_and_at_most_the_limit() {
        let mut t = Tabs::new();
        titled(&mut t, "about:blank", "");
        let first = titled(&mut t, "https://same.example/", "Same");
        titled(&mut t, "https://same.example/", "Same again");
        titled(&mut t, "https://same.example/#part", "Same, further down");
        assert_eq!(found(&t, "same", 3), [first], "the first of the tabs on one page");
        // Tabs on one page take one place, leaving the others theirs.
        let other = titled(&mut t, "https://same.example/other", "Other");
        assert_eq!(found(&t, "same", 3), [first, other]);
        for i in 0..10 {
            titled(&mut t, &format!("https://many{i}.example/"), "Many");
        }
        assert_eq!(t.matching("many", MAX_TAB_SUGGESTIONS).len(), MAX_TAB_SUGGESTIONS);
        // The best match first: an address that starts with the text.
        let exact = titled(&mut t, "https://manyx.example/", "Other");
        assert_eq!(found(&t, "manyx", 3), [exact]);
    }

    #[test]
    fn searches_the_first_tabs_only() {
        let mut t = Tabs::new();
        titled(&mut t, "about:blank", "");
        for i in 1..MAX_TABS_SEARCHED - 1 {
            titled(&mut t, &format!("https://filler{i}.example/"), "");
        }
        let last = titled(&mut t, "https://last.example/", "Last");
        let late = titled(&mut t, "https://late.example/", "Late");
        assert_eq!(t.ids().position(|id| id == last), Some(MAX_TABS_SEARCHED - 1));
        assert_eq!(t.ids().position(|id| id == late), Some(MAX_TABS_SEARCHED));
        assert_eq!(found(&t, "last", 3), [last], "the last tab searched");
        assert!(found(&t, "late", 3).is_empty(), "the first tab past the bound");
    }

    #[test]
    fn first_tab_becomes_active() {
        let mut t = Tabs::new();
        assert_eq!(t.active(), None);
        let a = t.add("about:blank", Placement::End);
        assert_eq!(t.active(), Some(a));
        let b = t.add("about:blank", Placement::End);
        assert_eq!(t.active(), Some(a), "adding does not steal focus");
        assert!(t.activate(b));
        assert_eq!(t.active(), Some(b));
        assert!(!t.activate(999));
    }

    #[test]
    fn ids_are_unique_even_after_close() {
        let mut t = Tabs::new();
        let a = t.add("x", Placement::End);
        t.close(a);
        let b = t.add("x", Placement::End);
        assert_ne!(a, b);
    }

    #[test]
    fn a_tab_a_page_opens_goes_to_the_end() {
        let mut t = Tabs::new();
        let a = t.add("a", Placement::End);
        let b = t.add("b", Placement::End);
        let c = t.add("c", Placement::OpenedBy(a));
        assert_eq!(order(&t), vec![a, b, c]);
        let d = t.add("d", Placement::OpenedBy(999));
        assert_eq!(order(&t), vec![a, b, c, d], "an unknown opener too");
    }

    #[test]
    fn popups_from_one_opener_keep_their_order() {
        let mut t = Tabs::new();
        let o = t.add("o", Placement::End);
        let x = t.add("x", Placement::End);
        let a = t.add("a", Placement::OpenedBy(o));
        let b = t.add("b", Placement::OpenedBy(o));
        assert_eq!(order(&t), vec![o, x, a, b], "A then B, not B then A");
        // A popup of a popup too.
        let a1 = t.add("a1", Placement::OpenedBy(a));
        assert_eq!(order(&t), vec![o, x, a, b, a1]);
        assert_eq!(t.get(a1).unwrap().opener, Some(a));
        assert_eq!(t.get(b).unwrap().opener, Some(o));
        assert_eq!(t.get(x).unwrap().opener, None);
    }

    #[test]
    fn window_title_follows_active_tab() {
        let mut t = Tabs::new();
        let a = t.add(crate::url::BLANK, Placement::End);
        assert_eq!(window_title(None, false), "Taser");
        assert_eq!(window_title(t.get(a), false), "Taser", "blank tab");
        t.get_mut(a).unwrap().title = "about:blank".into();
        assert_eq!(window_title(t.get(a), false), "Taser", "blank tab with WebView2's URL title");
        t.get_mut(a).unwrap().url = "https://example.com/".into();
        t.get_mut(a).unwrap().title = "  ".into();
        assert_eq!(window_title(t.get(a), false), "Taser", "no title yet");
        t.get_mut(a).unwrap().title = " Example Domain ".into();
        assert_eq!(window_title(t.get(a), false), "Example Domain - Taser");
        // The language tables have the private name; a private window says so.
        let private = crate::i18n::t("window.title-private");
        assert_ne!(private, "Taser");
        assert_eq!(window_title(None, true), private);
        assert_eq!(window_title(t.get(a), true), format!("Example Domain - {private}"));
    }

    #[test]
    fn closing_active_selects_right_then_left() {
        let mut t = Tabs::new();
        let a = t.add("a", Placement::End);
        let b = t.add("b", Placement::End);
        let c = t.add("c", Placement::End);
        t.activate(b);
        assert!(t.close(b));
        assert_eq!(t.active(), Some(c), "right neighbour");
        assert!(t.close(c));
        assert_eq!(t.active(), Some(a), "left neighbour when closing last");
        assert!(t.close(a));
        assert_eq!(t.active(), None);
        assert!(t.is_empty());
        assert!(!t.close(a), "closing twice is a no-op");
    }

    #[test]
    fn closing_inactive_keeps_active() {
        let mut t = Tabs::new();
        let a = t.add("a", Placement::End);
        let b = t.add("b", Placement::End);
        t.close(b);
        assert_eq!(t.active(), Some(a));
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn cycle_wraps_both_ways() {
        let mut t = Tabs::new();
        assert_eq!(t.cycle(1), None);
        let a = t.add("a", Placement::End);
        assert_eq!(t.cycle(1), Some(a));
        let b = t.add("b", Placement::End);
        let c = t.add("c", Placement::End);
        assert_eq!(t.cycle(1), Some(b));
        assert_eq!(t.cycle(-1), Some(c));
        t.activate(c);
        assert_eq!(t.cycle(1), Some(a));
    }

    #[test]
    fn json_shape_and_escaping() {
        let mut t = Tabs::new();
        let a = t.add("about:blank", Placement::End);
        {
            let tab = t.get_mut(a).unwrap();
            tab.title = "He said \"hi\" \\ </script>\u{2028}\u{1}".into();
            tab.loading = true;
            tab.can_back = true;
        }
        // `<`, U+2028 and control chars must come out as backslash-u escapes
        // (spelled with format! so no editor ever turns them into raw chars).
        let u = |hex: &str| format!("{}u{hex}", '\\');
        let title = format!(r#"He said \"hi\" \\ {}/script>{}{}"#, u("003c"), u("2028"), u("0001"));
        let expected = format!(
            r#"{{"active":1,"tabs":[{{"id":1,"url":"","title":"{title}","loading":true,"back":true,"fwd":false,"audio":false,"muted":false,"zoom":100,"pinned":false}}]}}"#
        );
        let json = t.to_json();
        assert_eq!(json, expected);
        assert!(!json.contains('<') && !json.contains('\u{2028}'));
        assert_eq!(Tabs::new().to_json(), r#"{"active":0,"tabs":[]}"#);
    }

    #[test]
    fn move_to_reorders_and_rejects_bad_targets() {
        let mut t = Tabs::new();
        let a = t.add("a", Placement::End);
        let b = t.add("b", Placement::End);
        let c = t.add("c", Placement::OpenedBy(a));
        assert_eq!(order(&t), vec![a, b, c]);
        assert!(t.move_to(c, 1, None));
        assert_eq!(order(&t), vec![a, c, b]);
        assert!(t.move_to(a, 2, None));
        assert_eq!(order(&t), vec![c, b, a], "to the end");
        assert!(t.move_to(a, 0, None));
        assert_eq!(order(&t), vec![a, c, b], "back to the front");
        assert!(t.move_to(c, 2, None));
        assert_eq!(order(&t), vec![a, b, c]);
        assert_eq!(t.get(c).unwrap().opener, None, "a moved tab forgets its opener");
        assert!(!t.move_to(b, 1, None), "already there");
        assert!(!t.move_to(b, 3, None), "past the end");
        assert!(!t.move_to(b, usize::MAX, None));
        assert!(!t.move_to(999, 0, None), "unknown tab");
        assert_eq!(order(&t), vec![a, b, c], "failed moves change nothing");
        assert_eq!(t.active(), Some(a), "moving never changes the active tab");
        assert_eq!((t.index_of(c), t.nth(2), t.nth(3)), (Some(2), Some(c), None));
    }

    #[test]
    fn placement_at_clamps_to_the_end() {
        let mut t = Tabs::new();
        let a = t.add("a", Placement::End);
        let b = t.add("b", Placement::At(0));
        let c = t.add("c", Placement::At(1));
        let d = t.add("d", Placement::At(99));
        assert_eq!(order(&t), vec![b, c, a, d]);
        assert_eq!(t.get(c).unwrap().opener, None);
    }

    #[test]
    fn icons_are_sent_once_and_again_after_a_ui_reload() {
        let mut t = Tabs::new();
        let a = t.add("a", Placement::End);
        let b = t.add("b", Placement::End);
        let icon = "data:image/png;base64,AAAA".to_string();
        assert!(!t.render_json().contains("icon"), "no icon yet, none sent");
        assert!(t.set_favicon(a, Some(icon.clone())));
        assert!(!t.set_favicon(a, Some(icon.clone())), "same icon is no change");
        assert!(!t.set_favicon(999, None));
        let j = t.render_json();
        assert!(j.contains(r#""icon":"data:image/png;base64,AAAA""#), "{j}");
        assert!(!t.to_json().contains("icon"), "to_json never carries icons");
        t.icons_sent();
        assert!(!t.render_json().contains("icon"), "sent once");
        assert!(t.set_favicon(a, None));
        assert!(
            t.render_json().contains(r#""id":1,"#) && t.render_json().contains(r#""icon":null"#),
            "cleared icon is sent as null"
        );
        t.icons_sent();
        t.set_favicon(b, Some(icon.clone()));
        t.icons_sent();
        t.resend_icons();
        let j = t.render_json();
        assert_eq!(j.matches(r#""icon":"#).count(), 2, "UI reload resends every tab's icon: {j}");
    }

    fn pinned(t: &Tabs) -> Vec<TabId> {
        t.ids().filter(|&id| t.get(id).unwrap().pinned()).collect()
    }

    #[test]
    fn a_tab_taken_from_one_list_is_adopted_whole_by_another() {
        let mut ids = TabIds::default();
        let (mut a, mut b) = (Tabs::new(), Tabs::new());
        let x = a.insert(ids.next(), "x", Placement::End);
        let y = a.insert(ids.next(), "y", Placement::End);
        let z = a.insert(ids.next(), "z", Placement::End);
        a.activate(y);
        a.get_mut(y).unwrap().title = "Why".into();
        a.get_mut(y).unwrap().zoom = 150;
        a.get_mut(y).unwrap().opener = Some(x);
        a.set_favicon(y, Some("data:image/png;base64,AAAA".into()));
        a.icons_sent();
        let tab = a.take(y).expect("y is there");
        assert_eq!((order(&a), a.active()), (vec![x, z], Some(z)), "the tab to its right is active now");
        assert!(a.take(y).is_none(), "gone");
        assert!(b.adopt(tab));
        let moved = b.get(y).expect("same id");
        assert_eq!((moved.title.as_str(), moved.zoom, b.active()), ("Why", 150, Some(y)));
        assert_eq!(moved.opener, None, "the tab that opened it stayed behind");
        assert!(b.render_json().contains("data:image/png;base64,AAAA"), "the new strip is sent the icon too");
    }

    #[test]
    fn an_adopted_pinned_tab_stays_pinned_and_goes_after_the_pinned_ones() {
        let mut ids = TabIds::default();
        let (mut a, mut b) = (Tabs::new(), Tabs::new());
        let p = a.insert(ids.next(), "p", Placement::End);
        let q = a.insert(ids.next(), "q", Placement::End);
        let r = b.insert(ids.next(), "r", Placement::End);
        let s = b.insert(ids.next(), "s", Placement::End);
        assert!(a.set_pinned(p, true));
        assert!(b.set_pinned(s, true));
        let tab = a.take(p).expect("p");
        assert!(b.adopt(tab));
        assert!(b.get(p).unwrap().pinned());
        assert_eq!(order(&b), vec![s, p, r], "among the pinned ones, before the others");
        assert_eq!(b.pinned_count(), 2);
        // An unpinned one goes to the end.
        let tab = a.take(q).expect("q");
        assert!(b.adopt(tab));
        assert_eq!(order(&b), vec![s, p, r, q]);
        // The same id twice is refused.
        let copy = b.get(q).unwrap().clone();
        assert!(!b.adopt(copy));
        assert_eq!(b.len(), 4);
    }

    #[test]
    fn pinning_moves_a_tab_to_the_end_of_the_pinned_ones() {
        let mut t = Tabs::new();
        let a = t.add("a", Placement::End);
        let b = t.add("b", Placement::End);
        let c = t.add("c", Placement::End);
        let d = t.add("d", Placement::OpenedBy(c));
        t.activate(c);
        assert_eq!(t.pinned_count(), 0);
        assert!(t.set_pinned(c, true));
        assert_eq!((order(&t), pinned(&t)), (vec![c, a, b, d], vec![c]));
        assert_eq!(t.get(c).unwrap().opener, None);
        assert_eq!(t.get(d).unwrap().opener, Some(c), "its popups keep their opener");
        assert!(t.set_pinned(b, true));
        assert_eq!((order(&t), pinned(&t)), (vec![c, b, a, d], vec![c, b]), "after the pinned ones");
        assert!(!t.set_pinned(b, true), "already pinned");
        assert!(!t.set_pinned(999, true), "unknown tab");
        assert_eq!(t.active(), Some(c), "pinning never changes the active tab");
        // Unpinning: to the start of the others, next to where it was.
        assert!(t.set_pinned(c, false));
        assert_eq!((order(&t), pinned(&t)), (vec![b, c, a, d], vec![b]));
        assert!(!t.set_pinned(a, false), "not pinned");
        assert_eq!((t.pinned_count(), t.group(0), t.group(1), t.group(3)), (1, 0..1, 1..4, 1..4));
    }

    #[test]
    fn moves_stay_inside_their_group() {
        let mut t = Tabs::new();
        let [a, b, c, d, e] = ["a", "b", "c", "d", "e"].map(|u| t.add(u, Placement::End));
        t.set_pinned(a, true);
        t.set_pinned(b, true);
        assert_eq!(order(&t), vec![a, b, c, d, e]);
        assert!(!t.move_to(b, 2, None), "a pinned tab does not leave the pinned ones");
        assert!(!t.move_to(c, 1, None), "nor does another tab join them");
        assert!(!t.move_to(e, 0, None));
        assert!(t.move_to(b, 0, None));
        assert!(t.move_to(c, 4, None));
        assert_eq!(order(&t), vec![b, a, d, e, c]);
        assert_eq!(pinned(&t), vec![b, a]);
    }

    #[test]
    fn new_tabs_go_after_the_pinned_ones() {
        let mut t = Tabs::new();
        let a = t.add("a", Placement::End);
        let b = t.add("b", Placement::End);
        t.set_pinned(a, true);
        t.set_pinned(b, true);
        let x = t.add("x", Placement::At(0));
        assert_eq!(order(&t), vec![a, b, x], "a reopened tab never lands among them");
        // So does what a pinned tab's page opens, at the end.
        let p1 = t.add("p1", Placement::OpenedBy(a));
        let p2 = t.add("p2", Placement::OpenedBy(a));
        assert_eq!(order(&t), vec![a, b, x, p1, p2]);
        assert_eq!(pinned(&t), vec![a, b], "and are not pinned");
        assert!(t.to_json().contains(r#""id":1,"url":"a","title":"","loading":false,"back":false,"fwd":false,"audio":false,"muted":false,"zoom":100,"pinned":true}"#));
        // Closing a pinned tab (the app's own closes) keeps the order.
        assert!(t.close(a));
        assert_eq!((order(&t), t.pinned_count()), (vec![b, x, p1, p2], 1));
    }

    #[test]
    fn the_settings_address_makes_a_settings_tab() {
        let mut t = Tabs::new();
        let web = t.add("https://example.com/", Placement::End);
        assert!(t.get(web).is_some_and(Tab::is_web), "a page is a web tab");
        assert_eq!(t.settings_tab(), None);
        let s = t.add(crate::url::SETTINGS_URL, Placement::End);
        assert!(!t.get(s).unwrap().is_web());
        assert_eq!(t.get(s).unwrap().settings_section(), Some(Section::default()));
        assert_eq!(t.get(web).unwrap().settings_section(), None);
        assert_eq!(t.settings_tab(), Some(s));
        // The address alone decides: a look-alike is a web tab.
        for url in ["taser://settings/privacy", "TASER://SETTINGS", "xb://ui/settings.html", "about:blank"] {
            let id = t.add(url, Placement::End);
            assert!(t.get(id).unwrap().is_web(), "{url}");
        }
        assert_eq!(t.settings_tabs().collect::<Vec<_>>(), vec![s]);
        assert!(t.to_json().contains(&format!(r#""id":{s},"url":"taser://settings""#)));
        assert_eq!(t.to_json().matches(r#""kind":"settings""#).count(), 1, "only the settings tab says so");
    }

    #[test]
    fn a_settings_tab_keeps_its_section_and_can_become_a_page() {
        let mut t = Tabs::new();
        let web = t.add("https://example.com/", Placement::End);
        let s = t.add(crate::url::SETTINGS_URL, Placement::End);
        assert!(t.set_section(s, Section::Privacy));
        assert_eq!(t.get(s).unwrap().settings_section(), Some(Section::Privacy));
        assert!(!t.set_section(web, Section::Privacy), "a page has no section");
        assert!(!t.set_section(999, Section::Privacy));
        assert_eq!(t.get(web).unwrap().settings_section(), None);
        t.retitle_settings("Ayarlar");
        assert_eq!(t.get(s).unwrap().title, "Ayarlar");
        assert_eq!(t.get(web).unwrap().title, "", "a page keeps its title");
        // Typing an address in the tab turns it into that page.
        assert!(!t.make_web(web, "https://a.example/"), "a page is not made a page again");
        assert!(t.make_web(s, "https://a.example/"));
        let tab = t.get(s).unwrap();
        assert!(tab.is_web() && tab.url == "https://a.example/" && tab.title.is_empty());
        assert_eq!(t.settings_tab(), None);
        assert!(!t.to_json().contains("settings"));
    }

    #[test]
    fn a_tab_sleeps_only_after_it_is_unused_for_the_whole_time() {
        let after = Some(Duration::from_secs(60));
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let unused = Rest::Awake.advance(after, false, start);
        assert_eq!(unused, Rest::Unused(start));
        assert_eq!(unused.due(after), Some(at(60)));
        assert_eq!(unused.advance(after, false, at(59)), unused, "the time does not start over");
        assert_eq!(unused.advance(after, false, at(60)), Rest::Checking);
        assert_eq!(Rest::Checking.advance(after, false, at(61)), Rest::Checking);
        assert_eq!(Rest::Asleep.advance(after, false, at(61)), Rest::Asleep);
        assert_eq!((Rest::Asleep.due(after), Rest::Awake.due(after), Rest::Checking.due(after)), (None, None, None));
        for rest in [Rest::Awake, unused, Rest::Checking, Rest::Asleep] {
            assert_eq!(rest.advance(after, true, at(600)), Rest::Awake, "a tab in use: {rest:?}");
            assert_eq!(rest.advance(None, false, at(600)), Rest::Awake, "sleeping off: {rest:?}");
        }
        assert_eq!(unused.due(None), None);
    }

    /// The order Ctrl+Tab goes by, the tab used last first.
    fn recent(t: &Tabs) -> Vec<TabId> {
        assert_eq!(t.recent.len(), t.len(), "every tab, once");
        assert!(t.ids().all(|id| t.recent.contains(&id)), "every tab, once");
        if !t.walking() {
            assert_eq!(t.recent.first().copied(), t.active(), "the active tab was used last");
        }
        t.recent.clone()
    }

    #[test]
    fn the_order_of_use_follows_every_change_of_tabs() {
        let mut t = Tabs::new();
        let a = t.add("a", Placement::End);
        let b = t.add("b", Placement::End);
        let c = t.add("c", Placement::End);
        assert_eq!(recent(&t), [a, b, c], "never shown: in the order they came");
        t.activate(c);
        t.activate(b);
        assert_eq!(recent(&t), [b, c, a]);
        // Closing the active tab goes to its neighbour, as before.
        t.close(b);
        assert_eq!(t.active(), Some(c));
        assert_eq!(recent(&t), [c, a]);
        let d = t.add("d", Placement::At(0));
        assert_eq!(recent(&t), [c, a, d]);
        t.close(a);
        assert_eq!(recent(&t), [c, d]);
        let mut other = Tabs::new();
        let e = other.add("e", Placement::End);
        let moved = t.take(c).unwrap();
        assert_eq!(recent(&t), [d]);
        other.adopt(moved);
        assert_eq!(recent(&other), [c, e]);
    }

    #[test]
    fn a_walk_goes_further_back_and_is_committed_once() {
        let mut t = Tabs::new();
        assert_eq!(t.walk(false), None);
        let a = t.add("a", Placement::End);
        assert_eq!(t.walk(false), None, "one tab");
        let b = t.add("b", Placement::End);
        let c = t.add("c", Placement::End);
        t.activate(b);
        t.activate(c);
        assert_eq!(recent(&t), [c, b, a]);
        // Held: back, further back, around.
        assert_eq!(t.walk(false), Some(b));
        assert_eq!(t.walk(false), Some(a));
        assert_eq!(t.walk(false), Some(c));
        assert_eq!(t.walk(true), Some(a), "Shift goes the other way");
        assert_eq!(recent(&t), [c, b, a], "the order stands while Ctrl is held");
        assert_eq!(t.active(), Some(a));
        t.commit_walk();
        assert!(!t.walking());
        assert_eq!(recent(&t), [a, c, b]);
        // One press and release goes back and forth.
        assert_eq!(t.walk(false), Some(c));
        t.commit_walk();
        assert_eq!(t.walk(false), Some(a));
        t.commit_walk();
        assert_eq!(recent(&t), [a, c, b]);
        // Shift first: the tab used longest ago.
        assert_eq!(t.walk(true), Some(b));
        // Anything else that changes tabs ends the walk where it is.
        let d = t.add("d", Placement::End);
        assert!(t.walking(), "a tab opened behind does not");
        t.activate(d);
        assert_eq!(recent(&t), [d, b, a, c]);
        t.walk(false);
        t.close(a);
        assert!(!t.walking());
        assert_eq!(recent(&t), [b, d, c]);
    }
}
