//! Taser's entries in the menu a right click opens in a web page: a link in a
//! new tab, window, private window or beside the page, an image in a tab, and
//! a search for the selected text. The rest of the menu stays WebView2's own
//! (`native::page_menu` puts these in it). What is offered and what it does is
//! decided here; the page only says what was clicked, and only a choice in the
//! menu does anything.
//!
//! Self-test suite: `page-menu`.

use std::cell::RefCell;
use std::collections::HashSet;

use crate::app::{App, NewWindow};
use crate::i18n;
use crate::search::Search;
use crate::settings::Engine;
use crate::tabs::{Placement, TabId};
use crate::url::is_tab_url;

/// Longest selection (bytes) a search is offered for, as in the address bar's
/// list.
const MAX_SEARCH: usize = 2048;

/// How much of the selection the menu shows (characters).
const MAX_SHOWN: usize = 32;

/// What was right-clicked, as WebView2 says. All of it is the page's.
#[derive(Debug, Default)]
pub struct Target {
    pub link: Option<String>,
    /// The link's text, where it has one.
    pub link_text: Option<String>,
    /// The address of the image, if it is one.
    pub image: Option<String>,
    /// The selected text, unless it is in a text box.
    pub selection: Option<String>,
}

/// Where the page is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub tab: TabId,
    /// In a container: a new window's tab would be outside it.
    pub contained: bool,
    /// In a private window.
    pub private: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// A new tab behind the page.
    Tab,
    /// A new window, private if the page's is.
    Window,
    PrivateWindow,
    /// A new tab at the right of the page.
    Split,
    /// Nothing opens: the link goes on the reading list (`reading_list`).
    Read,
    /// The image, in a new tab behind the page.
    Image,
    /// A search, in a new tab in front.
    Search,
}

/// An entry of the menu: what it says, and what choosing it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub label: String,
    pub action: Action,
    pub url: String,
    /// The link's text, for `Action::Read`; empty for the others.
    pub text: String,
}

thread_local! {
    /// The pinned tabs, which cannot be half of a pair. Kept by `note_pins`
    /// and `forget_tab`, read when a menu is asked for, which is outside the
    /// app's own events.
    static PINNED: RefCell<HashSet<TabId>> = RefCell::new(HashSet::new());
}

/// Whether each of these tabs is pinned.
pub fn note_pins(tabs: impl Iterator<Item = (TabId, bool)>) {
    PINNED.with_borrow_mut(|pinned| {
        for (id, on) in tabs {
            if on {
                pinned.insert(id);
            } else {
                pinned.remove(&id);
            }
        }
    });
}

/// Tab `id` is closed.
pub fn forget_tab(id: TabId) {
    PINNED.with_borrow_mut(|pinned| pinned.remove(&id));
}

/// The entries for `target` in the tab at `place`, in the menu's order.
pub fn entries(target: &Target, place: Place) -> Vec<Entry> {
    let pinned = PINNED.with_borrow(|p| p.contains(&place.tab));
    entries_with(target, place, pinned, &crate::search::current())
}

fn entries_with(target: &Target, place: Place, pinned: bool, search: &Search) -> Vec<Entry> {
    let mut out = Vec::new();
    if let Some(url) = target.link.as_deref().filter(|u| is_tab_url(u)) {
        let mut add = |label: &str, action| {
            out.push(Entry { label: label.to_string(), action, url: url.to_string(), text: String::new() });
        };
        add(i18n::t("page-menu.link-tab"), Action::Tab);
        if !pinned {
            add(i18n::t("page-menu.link-split"), Action::Split);
        }
        if !place.contained {
            add(i18n::t("page-menu.link-window"), Action::Window);
        }
        // In a private window the entry above opens one.
        if !place.private {
            add(i18n::t("page-menu.link-private"), Action::PrivateWindow);
        }
        out.push(Entry {
            label: i18n::t("page-menu.link-read").to_string(),
            action: Action::Read,
            url: url.to_string(),
            text: one_line(target.link_text.as_deref().unwrap_or_default()),
        });
    }
    if let Some(url) = target.image.as_deref().filter(|u| is_tab_url(u)) {
        out.push(Entry {
            label: i18n::t("page-menu.image-tab").to_string(),
            action: Action::Image,
            url: url.to_string(),
            text: String::new(),
        });
    }
    out.extend(target.selection.as_deref().and_then(|text| search_entry(text, search)));
    out
}

/// A page's text as one line, without what is not seen or reorders it.
fn one_line(text: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    words.chars().filter(|&c| !c.is_control() && !crate::extensions::is_bidi_control(c)).collect()
}

/// The search for `selection`; None for one that is empty or too long. The
/// words are searched for as they are: no keyword, and no address, is read
/// in them.
fn search_entry(selection: &str, search: &Search) -> Option<Entry> {
    if selection.len() > MAX_SEARCH {
        return None;
    }
    let words = one_line(selection);
    if words.chars().all(crate::tabs::is_unseen) {
        return None;
    }
    let url = search.url(&words);
    is_tab_url(&url).then(|| Entry {
        label: search_label(&words, search),
        action: Action::Search,
        url,
        text: String::new(),
    })
}

/// What the search entry says: the engine, and the start of the words.
fn search_label(words: &str, search: &Search) -> String {
    let mut text: String = words.chars().take(MAX_SHOWN).collect();
    if words.chars().count() > MAX_SHOWN {
        text.truncate(text.trim_end().len());
        text.push('…');
    }
    let text = text.as_str();
    let label = match (search.engine, &search.custom) {
        (Engine::Google, _) => i18n::tf("page-menu.search-google", &[("text", text)]),
        (Engine::Bing, _) => i18n::tf("page-menu.search-bing", &[("text", text)]),
        (Engine::Custom, Some(custom)) => {
            i18n::tf("page-menu.search-custom", &[("text", text), ("name", custom.name())])
        }
        // (The added engine chosen and none there searches DuckDuckGo.)
        (Engine::DuckDuckGo | Engine::Custom, _) => i18n::tf("page-menu.search-duckduckgo", &[("text", text)]),
    };
    // A single `&` marks the letter after it as the entry's key.
    label.replace('&', "&&")
}

/// An entry was chosen in the menu of tab `id`, which is in the current
/// window.
pub fn on_choice(app: &mut App, id: TabId, entry: Entry) {
    let Entry { action, url, text, .. } = entry;
    let Some(container) = app.win().tabs.get(id).map(|t| t.container) else { return };
    if !is_tab_url(&url) {
        return;
    }
    match action {
        Action::Tab | Action::Image => {
            open(app, id, &url, false, container);
        }
        Action::Search => {
            // As for a window a page opens: only the page in front brings a
            // tab to the front.
            let front = app.win().tabs.active() == Some(id);
            if open(app, id, &url, front, container).is_some()
                && front
                && let Some(v) = app.active_view()
            {
                app.focus_view(v);
            }
        }
        Action::Split => {
            if let Some(new) = open(app, id, &url, false, container)
                && app.win().tabs.active() == Some(id)
            {
                app.split_with(new);
            }
        }
        Action::Read => crate::reading_list::add_link(app, &url, &text),
        Action::Window | Action::PrivateWindow => {
            let private = action == Action::PrivateWindow || app.win().private;
            if !app.request_window(NewWindow { private, url: Some(url), ..NewWindow::default() }) {
                log!("no new window for a link: as many as can be are open");
            }
        }
    }
}

/// A new tab opened from tab `from`'s page, in its container and group.
fn open(
    app: &mut App,
    from: TabId,
    url: &str,
    front: bool,
    container: Option<crate::containers::ContainerId>,
) -> Option<TabId> {
    app.open_tab_contained(url, Placement::OpenedBy(from), front, container)
        .inspect_err(|e| log!("no new tab from a page's menu: {e}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::CustomEngine;

    const PLACE: Place = Place { tab: 1, contained: false, private: false };

    fn search() -> Search {
        Search { engine: Engine::DuckDuckGo, custom: None }
    }

    fn actions(target: &Target, place: Place, pinned: bool) -> Vec<Action> {
        entries_with(target, place, pinned, &search()).into_iter().map(|e| e.action).collect()
    }

    fn link(url: &str) -> Target {
        Target { link: Some(url.to_string()), ..Target::default() }
    }

    fn selected(text: &str) -> Option<Entry> {
        search_entry(text, &search())
    }

    #[test]
    fn a_link_opens_where_its_tab_allows() {
        use Action::*;
        let a = link("https://example.com/");
        assert_eq!(actions(&a, PLACE, false), [Tab, Split, Window, PrivateWindow, Read]);
        assert_eq!(actions(&a, PLACE, true), [Tab, Window, PrivateWindow, Read]);
        assert_eq!(actions(&a, Place { private: true, ..PLACE }, false), [Tab, Split, Window, Read]);
        assert_eq!(actions(&a, Place { contained: true, ..PLACE }, false), [Tab, Split, PrivateWindow, Read]);
    }

    #[test]
    fn a_link_for_later_keeps_its_text_as_one_line() {
        let target = Target { link_text: Some(" Two\r\n\twords\u{202e} ".into()), ..link("https://example.com/") };
        let entries = entries_with(&target, PLACE, false, &search());
        let of = |action| entries.iter().find(|e| e.action == action).map(|e| e.text.as_str());
        assert_eq!((of(Action::Read), of(Action::Tab)), (Some("Two words"), Some("")));
    }

    #[test]
    fn only_web_addresses_are_offered() {
        for url in ["javascript:alert(1)", "file:///C:/x", "data:text/html,x", "mailto:a@b.c", "xb://ui/", ""] {
            assert!(actions(&link(url), PLACE, false).is_empty(), "{url}");
            let image = Target { image: Some(url.to_string()), ..Target::default() };
            assert!(actions(&image, PLACE, false).is_empty(), "{url}");
        }
        let long = format!("https://example.com/{}", "a".repeat(crate::url::MAX_URL_LEN));
        assert!(actions(&link(&long), PLACE, false).is_empty());
    }

    #[test]
    fn a_selection_is_searched_for_as_one_line() {
        let entry = selected("  two\r\n\twords ").unwrap();
        assert_eq!(entry.url, search().url("two words"));
        assert!(entry.label.contains("two words"), "{}", entry.label);
        // Neither a keyword nor an address is read in it.
        assert_eq!(selected("@g rust").unwrap().url, search().url("@g rust"));
        assert_eq!(selected("example.com").unwrap().url, search().url("example.com"));
    }

    #[test]
    fn nothing_to_search_for_gives_no_entry() {
        for text in ["", " \n\t", "\u{200B}", "\u{202E}"] {
            assert_eq!(selected(text), None, "{text:?}");
        }
        assert!(selected(&"a".repeat(MAX_SEARCH)).is_some());
        assert_eq!(selected(&"a".repeat(MAX_SEARCH + 1)), None);
    }

    #[test]
    fn the_label_is_short_and_shows_what_is_selected() {
        let long = selected(&"ş".repeat(MAX_SHOWN + 1)).unwrap().label;
        assert!(long.contains(&format!("{}…", "ş".repeat(MAX_SHOWN))), "{long}");
        // `&` would underline the next letter; an override would turn the text around.
        assert!(selected("a & b").unwrap().label.contains("a && b"));
        assert!(!selected("a\u{202E}b").unwrap().label.contains('\u{202E}'));
    }

    #[test]
    fn the_label_names_the_engine() {
        let custom = CustomEngine::new("Wiki", "https://example.com/?q=%s").ok();
        for (engine, name) in [
            (Engine::DuckDuckGo, "DuckDuckGo"),
            (Engine::Google, "Google"),
            (Engine::Bing, "Bing"),
            (Engine::Custom, "Wiki"),
        ] {
            let label = search_label("x", &Search { engine, custom: custom.clone() });
            assert!(label.contains(name), "{label}");
        }
        assert!(search_label("x", &Search { engine: Engine::Custom, custom: None }).contains("DuckDuckGo"));
    }

    #[test]
    fn a_tab_is_pinned_until_told_otherwise_or_closed() {
        let split = |id| {
            entries(&link("https://example.com/"), Place { tab: id, ..PLACE }).iter().any(|e| e.action == Action::Split)
        };
        note_pins([(7, true), (8, true), (9, false)].into_iter());
        assert_eq!([split(7), split(8), split(9)], [false, false, true]);
        note_pins([(7, false)].into_iter());
        forget_tab(8);
        assert_eq!([split(7), split(8)], [true, true]);
    }
}
