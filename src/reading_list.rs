//! The reading list: pages kept to read later, in `reading-list.json` on this
//! computer. A page gets there from the panel's "Add this page", a tab's
//! context menu or the menu of a link (`page_menu`); opening it from the panel
//! marks it as read.
//!
//! - What the file holds is untrusted when it is read back: every item is
//!   checked again and a bad or repeated one is dropped (`sanitize`).
//! - The panel (`ui/js/reading.js`, `Mode::Reading`) draws the rows it is sent
//!   and names one by its number in them: no address comes from a page.
//!
//! Self-test suite: `reading-list`.

use crate::app::App;
use crate::history::{clean_title, recordable, without_userinfo};
use crate::i18n;
use crate::overlay::{self, Mode, win_size};
use crate::page_tools;
use crate::store::{Store, Stored};
use crate::tabs::{Placement, Tab, TabId};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

pub const FILE: &str = "reading-list.json";
/// Most pages kept. One more is refused: nothing is dropped to make room.
const MAX_ITEMS: usize = 500;
/// Larger files are not read and not written.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// What the items may add up to: the file less room for its frame.
const BUDGET: usize = MAX_FILE_BYTES as usize - 64;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Item {
    url: String,
    /// The page's own, or the text of the link it was added from; may be empty.
    #[serde(default, deserialize_with = "crate::settings::lenient_default")]
    title: String,
    #[serde(default, deserialize_with = "crate::settings::lenient_off")]
    read: bool,
}

/// The file: the items, the one added last at the end.
#[derive(Serialize, Deserialize, Default, Debug)]
#[serde(default)]
struct ReadingFile {
    #[serde(deserialize_with = "each_item")]
    items: Vec<Item>,
}

/// The items of an array, each read on its own: one that is not an item is
/// skipped, not fatal to the file.
fn each_item<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Item>, D::Error> {
    let raw = Vec::<serde_json::Value>::deserialize(d)?;
    Ok(raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

/// Bytes `item` takes in the file (with its separator).
fn encoded_len(item: &Item) -> usize {
    serde_json::to_string(item).map_or(usize::MAX / 2, |s| s.len() + 1)
}

/// The address as the list keeps it: a web address (not one of Taser's own
/// pages) without `user:password@`. None for any other.
fn kept_address(url: &str) -> Option<String> {
    Some(without_userinfo(url)).filter(|url| recordable(url))
}

impl Stored for ReadingFile {
    const NAME: &'static str = FILE;
    const MAX_BYTES: u64 = MAX_FILE_BYTES;

    fn sanitize(&mut self) {
        let mut seen = HashSet::new();
        let mut bytes = 0;
        let mut kept = Vec::new();
        for item in std::mem::take(&mut self.items) {
            let Some(url) = kept_address(&item.url) else { continue };
            if !seen.insert(url.clone()) {
                continue;
            }
            let item = Item { url, title: clean_title(&item.title), read: item.read };
            bytes += encoded_len(&item);
            if kept.len() >= MAX_ITEMS || bytes > BUDGET {
                break;
            }
            kept.push(item);
        }
        self.items = kept;
    }
}

#[derive(Default)]
pub struct ReadingList {
    store: Option<Store<ReadingFile>>,
    file: ReadingFile,
    loaded: bool,
    /// Bumped whenever the panel is drawn; its rows name the drawing they
    /// were in.
    serial: u32,
    /// The addresses of the rows drawn as `serial`.
    shown: Vec<String>,
}

impl ReadingList {
    /// Nothing is read until the list is first needed (`load`).
    pub fn new(dir: Option<&Path>) -> Self {
        Self { store: dir.map(Store::new), ..Self::default() }
    }

    fn load(&mut self) {
        if !std::mem::replace(&mut self.loaded, true)
            && let Some(store) = &mut self.store
        {
            self.file = store.load().value;
        }
    }

    fn save(&mut self) {
        if let Some(store) = &mut self.store {
            store.save(&self.file);
        }
    }

    /// Puts `url` (as `kept_address` gives it) at the top, unread: one already
    /// there comes back to it, keeping its title if there is no new one. False
    /// when the list is full.
    fn add(&mut self, url: String, title: &str) -> bool {
        self.load();
        let items = &mut self.file.items;
        let at = items.iter().position(|i| i.url == url);
        let mut title = clean_title(title);
        if title.is_empty()
            && let Some(at) = at
        {
            title.clone_from(&items[at].title);
        }
        let item = Item { url, title, read: false };
        let others = items.iter().enumerate().filter(|(i, _)| Some(*i) != at).map(|(_, item)| item);
        let (count, bytes) = others.fold((0, 0), |(n, bytes), item| (n + 1, bytes + encoded_len(item)));
        if count >= MAX_ITEMS || bytes + encoded_len(&item) > BUDGET {
            return false;
        }
        if let Some(at) = at {
            items.remove(at);
        }
        items.push(item);
        self.save();
        true
    }

    /// The address row `i` of the drawing `serial` showed.
    fn row(&self, serial: u32, i: usize) -> Option<String> {
        self.shown.get(i).filter(|_| serial == self.serial).cloned()
    }

    /// Marks `url` as read, as unread, or (None) as what it is not now.
    fn mark(&mut self, url: &str, read: Option<bool>) {
        if let Some(item) = self.file.items.iter_mut().find(|i| i.url == url) {
            item.read = read.unwrap_or(!item.read);
            self.save();
        }
    }

    fn remove(&mut self, url: &str) {
        self.file.items.retain(|i| i.url != url);
        self.save();
    }

    /// The items as the panel lists them: the unread ones first, each part
    /// with the one added last on top.
    fn rows(&self) -> Vec<&Item> {
        let (read, unread): (Vec<_>, Vec<_>) = self.file.items.iter().rev().partition(|i| i.read);
        unread.into_iter().chain(read).collect()
    }

    /// The list as it is now, each page as its address, its title and whether
    /// it is read, in the panel's order.
    #[cfg(feature = "selftest")]
    pub fn listed(&self) -> Vec<(&str, &str, bool)> {
        self.rows().into_iter().map(|i| (i.url.as_str(), i.title.as_str(), i.read)).collect()
    }

    /// The list as the file in `dir` has it.
    #[cfg(feature = "selftest")]
    pub fn saved_in(dir: &Path) -> Self {
        let mut list = Self::new(Some(dir));
        list.load();
        list
    }
}

/// UI commands of the reading list. A row is named by the drawing it was in
/// and its number there; one of an older drawing does nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadingCmd {
    /// `rl-open:<serial>:<row>:<s|t>`: the page, in the active tab or (`t`) in
    /// a new one.
    Open { serial: u32, row: usize, tab: bool },
    /// `rl-mark:<serial>:<row>`: as read, or as unread if it is read.
    Mark { serial: u32, row: usize },
    /// `rl-remove:<serial>:<row>`.
    Remove { serial: u32, row: usize },
    /// `rl-add`: the panel's "Add this page", the active tab's.
    AddPage,
    /// `rl-tab:<id>`: "Add to reading list" in a tab's context menu.
    AddTab(TabId),
}

impl ReadingCmd {
    pub const NAMES: &[&str] = &["rl-open", "rl-mark", "rl-remove", "rl-add", "rl-tab"];

    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        let place = |arg: &str| {
            let (serial, row) = arg.split_once(':')?;
            Some((serial.parse().ok()?, row.parse().ok()?))
        };
        Some(match (name, arg) {
            ("rl-open", Some(arg)) => {
                let (at, how) = arg.rsplit_once(':')?;
                let (serial, row) = place(at)?;
                let tab = match how {
                    "s" => false,
                    "t" => true,
                    _ => return None,
                };
                Self::Open { serial, row, tab }
            }
            ("rl-mark", Some(arg)) => place(arg).map(|(serial, row)| Self::Mark { serial, row })?,
            ("rl-remove", Some(arg)) => place(arg).map(|(serial, row)| Self::Remove { serial, row })?,
            ("rl-add", None) => Self::AddPage,
            ("rl-tab", Some(id)) => Self::AddTab(id.parse().ok()?),
            _ => return None,
        })
    }
}

/// `UiCommand::Reading`.
pub fn on_command(app: &mut App, cmd: ReadingCmd) {
    if let ReadingCmd::AddTab(id) = cmd {
        if crate::strip::leave_for_item(app, id) {
            app.focus_after_switch();
            if let Some((url, title)) = app.win().tabs.get(id).and_then(page_of) {
                add_and_say(app, url, &title);
            }
        }
        return;
    }
    // The rest are the panel's.
    if app.win().overlay.mode != Mode::Reading {
        return;
    }
    match cmd {
        ReadingCmd::Open { serial, row, tab } => {
            let Some(url) = app.reading.row(serial, row) else { return };
            // That a page was opened in a private window is not written down.
            if !app.win().private {
                app.reading.mark(&url, Some(true));
            }
            overlay::close(app);
            if !tab {
                app.navigate(&url);
            } else if app.open_tab(&url, Placement::End, true).is_ok() {
                app.focus_after_switch();
            }
        }
        ReadingCmd::Mark { serial, row } => {
            if let Some(url) = app.reading.row(serial, row) {
                app.reading.mark(&url, None);
                render(app, true, false);
            }
        }
        ReadingCmd::Remove { serial, row } => {
            if let Some(url) = app.reading.row(serial, row) {
                app.reading.remove(&url);
                render(app, true, false);
            }
        }
        ReadingCmd::AddPage => {
            if let Some((url, title)) = active_page(app) {
                let added = app.reading.add(url, &title);
                render(app, true, !added);
            }
        }
        ReadingCmd::AddTab(_) => {}
    }
}

/// The page of `tab` and its title, if the list can keep it. Not an address
/// that is only typed: the page in the tab is another one until it loads. A
/// restored tab nobody has shown has no page yet, but its address is known.
fn page_of(tab: &Tab) -> Option<(String, String)> {
    if !tab.is_web() {
        return None;
    }
    let (url, title) = if tab.page_url.is_empty() {
        (tab.address(), tab.own_title())
    } else {
        (tab.page_url.as_str(), if tab.title_stale { "" } else { tab.title.as_str() })
    };
    Some((kept_address(url)?, title.to_owned()))
}

/// Whether a tab's menu offers "Add to reading list".
pub fn can_add(tab: &Tab) -> bool {
    page_of(tab).is_some()
}

fn active_page(app: &App) -> Option<(String, String)> {
    page_of(app.win().tabs.get(app.win().tabs.active()?)?)
}

/// "Add link to reading list" in a page's menu: `text` is the link's.
pub fn add_link(app: &mut App, url: &str, text: &str) {
    if let Some(url) = kept_address(url) {
        add_and_say(app, url, text);
    }
}

/// Adds a page where the list is not in sight, and says how it went.
fn add_and_say(app: &mut App, url: String, title: &str) {
    let said = if app.reading.add(url, title) { i18n::t("reading.added") } else { i18n::t("reading.full") };
    page_tools::say(app, said);
}

/// A row as the panel gets it: title, address, whether it is read, and the
/// site's icon if one is kept.
#[derive(Serialize)]
struct Row<'a> {
    t: &'a str,
    u: &'a str,
    r: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    i: Option<String>,
}

/// What the panel draws (`xbr.show`).
#[derive(Serialize)]
struct PanelView<'a> {
    serial: u32,
    rows: Vec<Row<'a>>,
    /// "Add this page" would do something: the active tab has a page, and it
    /// is not among the unread ones.
    add: bool,
    /// The page was not added: the list is full.
    full: bool,
}

/// The main menu's "Reading list".
pub fn open(app: &mut App) {
    // The panel belongs to the browser frame: fullscreen gives way first.
    if app.win().fullscreen.on() {
        page_tools::leave_fullscreen(app);
    }
    render(app, false, false);
}

/// `keep`: an update of the open panel (the keyboard stays where it is).
fn render(app: &mut App, keep: bool, full: bool) {
    app.reading.load();
    let page = active_page(app).map(|(url, _)| url);
    let list = &app.reading;
    let serial = list.serial.wrapping_add(1);
    let items = list.rows();
    let view = PanelView {
        serial,
        rows: items
            .iter()
            .map(|i| Row { t: &i.title, u: &i.url, r: i.read, i: overlay::site_icon(app, &i.url) })
            .collect(),
        add: page.is_some_and(|url| !items.iter().any(|i| i.url == url && !i.read)),
        full,
    };
    let Ok(json) = serde_json::to_string(&view) else { return };
    let shown = items.iter().map(|i| i.url.clone()).collect();
    app.reading.serial = serial;
    app.reading.shown = shown;
    let bounds = overlay::panel_rect(win_size(app), app.top_rows());
    overlay::show(app, Mode::Reading, format!("xbr.show({json},{keep})"), bounds);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::UiCommand;
    use crate::tabs::{TabIds, Tabs};

    fn list(urls: &[&str]) -> ReadingList {
        let mut list = ReadingList::default();
        for url in urls {
            assert!(list.add((*url).into(), ""), "{url}");
        }
        list
    }

    fn rows(list: &ReadingList) -> Vec<(&str, bool)> {
        list.rows().into_iter().map(|i| (i.url.as_str(), i.read)).collect()
    }

    fn read(json: &str) -> Vec<Item> {
        let mut file: ReadingFile = serde_json::from_str(json).expect("an object");
        file.sanitize();
        file.items
    }

    #[test]
    fn unread_pages_come_first_and_the_last_added_on_top() {
        let (a, b, c) = ("https://a.example/", "https://b.example/", "https://c.example/");
        let mut l = list(&[a, b, c]);
        assert_eq!(rows(&l), [(c, false), (b, false), (a, false)]);
        l.mark(c, None);
        l.mark(a, Some(true));
        assert_eq!(rows(&l), [(b, false), (c, true), (a, true)]);
        l.mark(c, None);
        assert_eq!(rows(&l), [(c, false), (b, false), (a, true)]);
        l.remove(b);
        assert_eq!(rows(&l), [(c, false), (a, true)]);
    }

    #[test]
    fn a_page_added_again_is_unread_and_on_top_with_its_title() {
        let (a, b) = ("https://a.example/", "https://b.example/");
        let mut l = ReadingList::default();
        assert!(l.add(a.into(), " First\n") && l.add(b.into(), "B"));
        l.mark(a, Some(true));
        assert!(l.add(a.into(), ""));
        assert_eq!(rows(&l), [(a, false), (b, false)]);
        assert_eq!(l.rows()[0].title, "First");
        assert!(l.add(a.into(), "New name"));
        assert_eq!((l.rows()[0].title.as_str(), l.rows().len()), ("New name", 2));
    }

    #[test]
    fn a_full_list_refuses_a_page_and_drops_none() {
        let mut l = ReadingList::default();
        for i in 0..MAX_ITEMS {
            assert!(l.add(format!("https://a.example/{i}"), ""));
        }
        assert!(!l.add("https://a.example/more".into(), ""));
        assert_eq!(l.file.items.len(), MAX_ITEMS);
        assert!(l.add("https://a.example/0".into(), ""), "one already there is no more than before");
        assert_eq!(l.file.items.len(), MAX_ITEMS);
        // Long addresses fill the file before the count does.
        let mut l = ReadingList::default();
        let long = |i: usize| format!("https://a.example/{i}/{}", "x".repeat(8000));
        let added = (0..MAX_ITEMS).take_while(|&i| l.add(long(i), "")).count();
        assert!(added < MAX_ITEMS, "{added}");
        let bytes = serde_json::to_string(&l.file).expect("encodes").len() as u64;
        assert!(bytes + 16 <= MAX_FILE_BYTES, "{bytes}");
    }

    #[test]
    fn a_row_of_an_older_drawing_is_none() {
        let l = ReadingList { serial: 3, shown: vec!["https://a.example/".into()], ..ReadingList::default() };
        assert_eq!(l.row(3, 0).as_deref(), Some("https://a.example/"));
        assert_eq!((l.row(2, 0), l.row(3, 1)), (None, None));
    }

    #[test]
    fn a_hostile_file_is_read_as_far_as_it_is_fit() {
        let items = read(
            r#"{"v":1,"items":[7,null,{"title":"no address"},{"url":5},
                {"url":"javascript:alert(1)"},{"url":"file:///C:/x"},{"url":"http://xb.ui/"},
                {"url":"https://me:pw@a.example/#part","title":"a\u0007b","read":true},
                {"url":"https://a.example/#part","title":"again"},
                {"url":"https://b.example/","title":["x"],"read":"yes"}]}"#,
        );
        let item = |url: &str, title: &str, read| Item { url: url.into(), title: title.into(), read };
        assert_eq!(items, [item("https://a.example/#part", "ab", true), item("https://b.example/", "", false)]);
        let many: Vec<_> =
            (0..MAX_ITEMS + 5).map(|i| serde_json::json!({ "url": format!("https://a.example/{i}") })).collect();
        assert_eq!(read(&serde_json::json!({ "items": many }).to_string()).len(), MAX_ITEMS);
        assert!(read("{}").is_empty());
    }

    #[test]
    fn the_list_comes_back_from_its_file() {
        let dir = crate::store::tests::temp_dir("reading-list");
        let mut l = ReadingList::new(Some(&dir));
        assert!(l.add("https://a.example/".into(), "A") && l.add("https://b.example/".into(), ""));
        l.mark("https://a.example/", Some(true));
        assert!(crate::store::flush(std::time::Duration::from_secs(5)));
        let mut back = ReadingList::new(Some(&dir));
        back.load();
        assert_eq!(back.file.items, l.file.items);
        assert_eq!(rows(&back), [("https://b.example/", false), ("https://a.example/", true)]);
    }

    #[test]
    fn only_a_tab_with_a_web_page_is_offered() {
        let (mut tabs, mut ids) = (Tabs::new(), TabIds::default());
        let id = tabs.insert(ids.next(), "https://a.example/", Placement::End);
        // Restored, not shown yet.
        assert!(page_of(tabs.get(id).expect("there")).is_some_and(|(url, _)| url == "https://a.example/"));
        // A typed address is not the page yet.
        let tab = tabs.get_mut(id).expect("there");
        tab.page_url = "https://b.example/".into();
        tab.title = "B".into();
        tab.title_stale = false;
        assert_eq!(page_of(tab), Some(("https://b.example/".into(), "B".into())));
        tab.title_stale = true;
        assert_eq!(page_of(tab), Some(("https://b.example/".into(), String::new())));
        let blank = tabs.insert(ids.next(), crate::url::BLANK, Placement::End);
        assert!(!can_add(tabs.get(blank).expect("there")));
    }

    #[test]
    fn parses_reading_commands() {
        let p = |m: &str| UiCommand::parse(m);
        let r = |cmd| Some(UiCommand::Reading(cmd));
        assert_eq!(p("rl-open:3:7:s"), r(ReadingCmd::Open { serial: 3, row: 7, tab: false }));
        assert_eq!(p("rl-open:3:7:t"), r(ReadingCmd::Open { serial: 3, row: 7, tab: true }));
        assert_eq!(p("rl-mark:3:0"), r(ReadingCmd::Mark { serial: 3, row: 0 }));
        assert_eq!(p("rl-remove:3:0"), r(ReadingCmd::Remove { serial: 3, row: 0 }));
        assert_eq!(p("rl-add"), r(ReadingCmd::AddPage));
        assert_eq!(p("rl-tab:12"), r(ReadingCmd::AddTab(12)));
        for name in ReadingCmd::NAMES {
            for bad in [format!("{name}:"), format!("{name}:x"), format!("{name}:-1"), format!("{name}:1:2:3:4")] {
                assert_eq!(p(&bad), None, "{bad}");
            }
            assert_eq!(p(name).is_some(), *name == "rl-add", "{name}");
        }
        for bad in ["rl-open:3:7", "rl-open:3:7:x", "rl-mark:3", "rl-mark:4294967296:0", "rl-add:https://a.example/"] {
            assert_eq!(p(bad), None, "{bad}");
        }
    }
}
