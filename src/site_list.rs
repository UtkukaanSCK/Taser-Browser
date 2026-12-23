//! "Site permissions" in the settings tab: the sites that have a saved
//! permission (the profile's non-default settings, which the site panel reads
//! as well), what each is allowed or refused, and removing one site's
//! permissions or its data. WebView2 has no list of the sites that only keep
//! cookies or storage, so those are not here.
//!
//! The origins come from the profile: they are checked and bounded here, and
//! a command that names a site is obeyed only if the list has it. It is the
//! normal profile's list, never a private window's.

use crate::app::{App, UserEvent};
use crate::i18n;
use crate::native::{self, PermissionSetting};
use crate::site_info::{self, ALLOW, BLOCK, DEFAULT};
use crate::tabs::{Rest, TabId};
use crate::win::WinId;
use serde::Serialize;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// How many sites the page is given, the first by address.
const MAX_SITES: usize = 200;
/// A longer text is no origin (a scheme, a host name of at most 253
/// characters and a port).
const MAX_ORIGIN: usize = 300;
/// The key of the name of a kind the site panel has none for.
const OTHER_KIND: &str = "settings.sites.unnamed";

/// Whether `text` is a web origin as this list writes one
/// (`scheme://host[:port]`): what a command naming a site must be.
pub fn is_site(text: &str) -> bool {
    text.len() <= MAX_ORIGIN
        && !text.chars().any(|c| c.is_control() || c.is_whitespace())
        && site_info::origin_of(text).as_deref() == Some(text)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Perm {
    kind: i32,
    /// The key of the kind's name (`i18n`).
    name: &'static str,
    state: i32,
    /// The origin as the profile wrote it, which is what resets it.
    stored: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Site {
    origin: String,
    perms: Vec<Perm>,
}

/// The profile's settings by site, in the order of their addresses, and
/// whether there were more sites than are kept.
fn group(list: &[PermissionSetting]) -> (Vec<Site>, bool) {
    let mut by_origin: BTreeMap<String, Vec<Perm>> = BTreeMap::new();
    for (kind, stored, state) in list {
        if *state != ALLOW && *state != BLOCK {
            continue;
        }
        let Some(origin) = site_info::origin_of(stored).filter(|o| is_site(o)) else { continue };
        if stored.len() > MAX_ORIGIN {
            continue;
        }
        let perms = by_origin.entry(origin).or_default();
        if !perms.iter().any(|p| p.kind == *kind && p.stored == *stored) {
            let name = site_info::kind_of(*kind).map_or(OTHER_KIND, |k| k.name);
            perms.push(Perm { kind: *kind, name, state: *state, stored: stored.clone() });
        }
    }
    let more = by_origin.len() > MAX_SITES;
    let sites = by_origin
        .into_iter()
        .take(MAX_SITES)
        .map(|(origin, mut perms)| {
            perms.sort_by_key(|p| p.kind);
            Site { origin, perms }
        })
        .collect();
    (sites, more)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Load {
    #[default]
    NotAsked,
    Asked,
    Read,
    Failed,
}

/// The calls that put every saved permission of `origin` back to "ask":
/// each kind, with the origin as the profile wrote it.
fn to_reset(list: &[PermissionSetting], origin: &str) -> Vec<(i32, String)> {
    list.iter()
        .filter(|(_, stored, state)| *state != DEFAULT && site_info::origin_of(stored).as_deref() == Some(origin))
        .map(|(kind, stored, _)| (*kind, stored.clone()))
        .collect()
}

/// The origins whose data is `site`'s: the one listed, and any other way the
/// profile wrote it. `origin_of` drops a host's trailing dot, but to WebView2
/// `https://a.test.` keeps cookies and storage of its own.
fn data_origins(site: &Site) -> BTreeSet<String> {
    site.perms.iter().map(|p| p.stored.trim_end_matches('/').to_string()).chain([site.origin.clone()]).collect()
}

/// What the event loop is told of one or more calls to WebView2. It is sent
/// when the last holder lets go: after the last answer, or when WebView2
/// drops a handler it never ran (its webview closed), which leaves the value
/// it started with, a failure.
pub(crate) struct Reply<T: Default> {
    pub(crate) value: Cell<T>,
    send: Option<Box<dyn FnOnce(T)>>,
}

impl<T: Default> Reply<T> {
    pub(crate) fn new(send: impl FnOnce(T) + 'static) -> Rc<Self> {
        Rc::new(Self { value: Cell::default(), send: Some(Box::new(send)) })
    }
}

impl<T: Default> Drop for Reply<T> {
    fn drop(&mut self) {
        if let Some(send) = self.send.take() {
            send(self.value.take());
        }
    }
}

/// The list as last read, and what is under way. `settings::State` keeps it.
#[derive(Default)]
pub struct SiteList {
    sites: Vec<Site>,
    more: bool,
    load: Load,
    /// Of the list asked for last; an older answer is dropped.
    serial: u32,
    /// Calls to WebView2 not answered yet.
    pending: u32,
    /// A hidden page they went through when no web page was open, and the
    /// window it is in; dropped when the last answer is in.
    scratch: Option<(WinId, wry::WebView)>,
}

/// An answer from WebView2, sent back to the event loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    /// The profile's permission settings (`None`: unreadable).
    Listed { serial: u32, list: Option<Vec<PermissionSetting>> },
    /// The permission settings as they are now, to reset `origin`'s for tab
    /// `tab`.
    ToReset { tab: TabId, origin: String, list: Option<Vec<PermissionSetting>> },
    /// The settings tab `tab` had a site's permissions removed.
    Reset { tab: TabId, origin: String, ok: bool },
    /// It had a site's data deleted.
    Cleared { tab: TabId, origin: String, ok: bool },
}

/// What the settings page is told.
#[derive(Serialize)]
pub struct View<'a> {
    state: &'static str,
    /// There are more sites than the ones given.
    more: bool,
    sites: Vec<SiteView<'a>>,
}

#[derive(Serialize)]
struct SiteView<'a> {
    origin: &'a str,
    perms: Vec<PermView>,
}

#[derive(PartialEq, Serialize)]
struct PermView {
    name: &'static str,
    allow: bool,
}

impl SiteList {
    pub fn view(&self, private: bool) -> View<'_> {
        if private {
            return View { state: "private", more: false, sites: Vec::new() };
        }
        let state = match self.load {
            Load::NotAsked => "",
            Load::Asked => "loading",
            Load::Read => "read",
            Load::Failed => "failed",
        };
        let sites = self
            .sites
            .iter()
            .map(|s| {
                let mut perms = Vec::new();
                for p in &s.perms {
                    let perm = PermView { name: i18n::t(p.name), allow: p.state == ALLOW };
                    // Two kinds with no name of their own read the same.
                    if !perms.contains(&perm) {
                        perms.push(perm);
                    }
                }
                SiteView { origin: &s.origin, perms }
            })
            .collect();
        View { state, more: self.more, sites }
    }

    /// Takes the list WebView2 answered with (`None`: unreadable, which is
    /// not an empty list).
    fn take(&mut self, answer: Option<Vec<PermissionSetting>>) {
        self.load = if answer.is_some() { Load::Read } else { Load::Failed };
        (self.sites, self.more) = group(&answer.unwrap_or_default());
    }

    /// Window `id` is closing: a hidden page made in it goes with it, and
    /// what it had not answered is then told as failed (`Reply`).
    pub fn window_closed(&mut self, id: WinId) {
        self.scratch.take_if(|(win, _)| *win == id);
    }

    fn find(&self, origin: &str) -> Option<&Site> {
        self.sites.iter().find(|s| s.origin == origin)
    }

    /// The sites listed, once the list is read.
    #[cfg(feature = "selftest")]
    pub fn listed(&self) -> Option<Vec<&str>> {
        (self.load == Load::Read && self.pending == 0).then(|| self.sites.iter().map(|s| s.origin.as_str()).collect())
    }
}

/// Of `pages`, each with whether it sleeps, the one to call the profile
/// through: the first that runs, else the first, which is then to be woken.
fn pick_page<T>(pages: impl IntoIterator<Item = (T, bool)>) -> Option<(T, bool)> {
    pages.into_iter().min_by_key(|&(_, asleep)| asleep)
}

/// A web page of the normal profile (not a container's) to make profile calls
/// through, not asleep:
/// when all of them sleep one is woken, as a suspended page is not to be
/// relied on to answer. One that runs is woken too: its time to sleep starts
/// over, so it does not fall asleep before the answer. None when no web page
/// is open.
fn running_page(app: &mut App) -> Option<&wry::WebView> {
    let pages = app.wins.iter().filter(|(_, w)| !w.private).flat_map(|(win, w)| {
        w.page_views().filter_map(move |&(tab, _)| {
            let t = w.tabs.get(tab).filter(|t| t.container.is_none())?;
            Some(((win, tab), t.rest == Rest::Asleep))
        })
    });
    let ((win, tab), _) = pick_page(pages)?;
    let (_, w) = app.wins.iter_mut().find(|(i, _)| *i == win)?;
    let (_, view) = w.views.iter().find(|(v, _)| *v == tab)?;
    crate::sleep::wake(w.tabs.get_mut(tab)?, view);
    Some(view)
}

/// Runs `call` with a webview of the normal profile: an open page's
/// (`running_page`), else a hidden blank one. What `call`'s answers leave in
/// the `Reply` comes back as `done` makes it; with no webview `call` is dropped
/// unrun, so a failure does.
fn ask<T: Default + 'static>(
    app: &mut App,
    done: impl FnOnce(T) -> Done + 'static,
    call: impl FnOnce(&wry::WebView, Rc<Reply<T>>),
) {
    app.settings.sites.pending += 1;
    let proxy = app.proxy().clone();
    let reply = Reply::new(move |value| {
        let _ = proxy.send_event(UserEvent::SiteList(done(value)));
    });
    if let Some(view) = running_page(app) {
        call(view, reply);
        return;
    }
    if app.settings.sites.scratch.is_none() {
        let win = app.win_id();
        app.settings.sites.scratch = crate::exit_clear::scratch_view(app).map(|view| (win, view));
    }
    if let Some((_, view)) = &app.settings.sites.scratch {
        call(view, reply);
    }
}

/// Asks WebView2 for the profile's permission settings.
fn ask_list(app: &mut App, done: impl FnOnce(Option<Vec<PermissionSetting>>) -> Done + 'static) {
    ask(app, done, |view, reply| native::site_permissions(view, move |list| reply.value.set(list)));
}

/// Reads the list again; the settings pages are drawn when it comes.
pub fn refresh(app: &mut App) {
    let list = &mut app.settings.sites;
    list.serial = list.serial.wrapping_add(1);
    // Rows already read stay up meanwhile.
    if list.load != Load::Read {
        list.load = Load::Asked;
    }
    let serial = list.serial;
    ask_list(app, move |list| Done::Listed { serial, list });
}

/// Removes every saved permission of `origin`, if the list has the site; tab
/// `tab` is told how it went.
pub fn reset(app: &mut App, tab: TabId, origin: &str) {
    let Some(origin) = app.settings.sites.find(origin).map(|s| s.origin.clone()) else { return };
    // What the profile holds now, not what the page was drawn from: a
    // permission given since goes too.
    ask_list(app, move |list| Done::ToReset { tab, origin, list });
}

fn reset_listed(app: &mut App, tab: TabId, origin: String, list: &[PermissionSetting]) {
    let calls = to_reset(list, &origin);
    let wanted = calls.len();
    let done = move |yes: usize| Done::Reset { tab, origin, ok: yes == wanted };
    ask(app, done, |view, reply| {
        for (kind, stored) in calls {
            let reply = reply.clone();
            native::set_site_permission(view, kind, &stored, DEFAULT, move |ok| {
                reply.value.set(reply.value.get() + usize::from(ok));
            });
        }
    });
}

/// Deletes what `origin` stored (its cookies and storage), if the list has
/// the site; tab `tab` is told how it went. The page asked first.
pub fn clear(app: &mut App, tab: TabId, origin: &str) {
    let Some(site) = app.settings.sites.find(origin) else { return };
    let (origin, origins) = (site.origin.clone(), data_origins(site));
    let wanted = origins.len();
    let done = move |yes: usize| Done::Cleared { tab, origin, ok: yes == wanted };
    ask(app, done, |view, reply| {
        for origin in origins {
            let reply = reply.clone();
            native::clear_site_data(view, &origin, move |ok| reply.value.set(reply.value.get() + usize::from(ok)));
        }
    });
}

pub fn on_done(app: &mut App, done: Done) {
    app.settings.sites.pending = app.settings.sites.pending.saturating_sub(1);
    match done {
        Done::Listed { serial, list } => {
            if serial == app.settings.sites.serial {
                app.settings.sites.take(list);
                crate::settings::redraw(app);
            }
        }
        Done::ToReset { tab, origin, list: Some(list) } => reset_listed(app, tab, origin, &list),
        Done::ToReset { tab, origin, list: None } => {
            crate::settings::on_site(app, tab, "site-reset-failed", &origin);
        }
        Done::Reset { tab, origin, ok } => {
            crate::settings::on_site(app, tab, if ok { "site-reset" } else { "site-reset-failed" }, &origin);
            refresh(app);
        }
        Done::Cleared { tab, origin, ok } => {
            crate::settings::on_site(app, tab, if ok { "site-cleared" } else { "site-clear-failed" }, &origin);
        }
    }
    if app.settings.sites.pending == 0 {
        app.settings.sites.scratch = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(kind: i32, origin: &str, state: i32) -> PermissionSetting {
        (kind, origin.to_string(), state)
    }

    #[test]
    fn a_site_is_named_by_its_origin_alone() {
        for good in ["https://example.com", "http://127.0.0.1:8080", "https://[::1]:444", "https://xn--e1afmkfd.test"] {
            assert!(is_site(good), "{good}");
        }
        let long = format!("https://{}.test", "a".repeat(MAX_ORIGIN));
        for bad in [
            "",
            "example.com",
            "https://example.com/",
            "https://Example.com",
            "https://example.com:443",
            "https://example.com/path",
            "https://user@example.com",
            "file:///c:/x",
            "chrome-extension://abc",
            "https://a b.test",
            "https://a\u{7}.test",
            long.as_str(),
        ] {
            assert!(!is_site(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_settings_are_grouped_by_site_and_the_rest_is_left_out() {
        let (sites, more) = group(&[
            setting(4, "https://b.test/", BLOCK),
            setting(2, "https://a.test/", ALLOW),
            setting(1, "https://a.test/", BLOCK),
            setting(2, "https://a.test/", ALLOW),
            setting(3, "https://c.test/", DEFAULT),
            setting(99, "https://c.test/", DEFAULT),
            setting(3, "chrome-extension://abc/", ALLOW),
            setting(3, "about:blank", ALLOW),
            setting(3, "https://d d.test/", ALLOW),
        ]);
        assert!(!more);
        let origins: Vec<&str> = sites.iter().map(|s| s.origin.as_str()).collect();
        assert_eq!(origins, ["https://a.test", "https://b.test"]);
        let a: Vec<(i32, i32)> = sites[0].perms.iter().map(|p| (p.kind, p.state)).collect();
        assert_eq!(a, [(1, BLOCK), (2, ALLOW)]);
        assert_eq!(sites[0].perms[0].stored, "https://a.test/");
    }

    #[test]
    fn the_list_is_capped_and_says_so() {
        let many: Vec<PermissionSetting> =
            (0..=MAX_SITES).map(|i| setting(2, &format!("https://s{i:04}.test/"), ALLOW)).collect();
        let (sites, more) = group(&many);
        assert_eq!((sites.len(), more), (MAX_SITES, true));
        assert_eq!(sites[0].origin, "https://s0000.test");
        let (sites, more) = group(&many[..MAX_SITES]);
        assert_eq!((sites.len(), more), (MAX_SITES, false));
    }

    #[test]
    fn a_kind_without_a_name_is_shown_once_under_a_general_one() {
        let (sites, _) = group(&[
            setting(98, "https://a.test/", ALLOW),
            setting(99, "https://a.test/", ALLOW),
            setting(2, "https://a.test/", BLOCK),
        ]);
        assert_eq!(sites[0].perms.iter().filter(|p| p.name == OTHER_KIND).count(), 2);
        let list = SiteList { sites, load: Load::Read, ..SiteList::default() };
        let perms = &serde_json::to_value(list.view(false)).unwrap()["sites"][0]["perms"];
        assert_eq!(perms.as_array().map(Vec::len), Some(2));
        assert_eq!(perms[1], serde_json::json!({ "name": i18n::t("settings.sites.unnamed"), "allow": true }));
    }

    #[test]
    fn a_reset_takes_every_kind_and_spelling_of_the_one_site() {
        let list = [
            setting(2, "https://a.test/", ALLOW),
            setting(99, "https://a.test/", BLOCK),
            setting(1, "https://a.test./", BLOCK),
            setting(3, "https://a.test/", DEFAULT),
            setting(2, "http://a.test/", ALLOW),
            setting(2, "https://b.test/", ALLOW),
        ];
        let calls = to_reset(&list, "https://a.test");
        let calls: Vec<(i32, &str)> = calls.iter().map(|(k, s)| (*k, s.as_str())).collect();
        assert_eq!(calls, [(2, "https://a.test/"), (99, "https://a.test/"), (1, "https://a.test./")]);
    }

    #[test]
    fn a_trailing_dot_origin_has_its_data_deleted_too() {
        let (sites, _) = group(&[setting(2, "https://a.test./", ALLOW)]);
        assert_eq!(sites[0].origin, "https://a.test");
        assert_eq!(data_origins(&sites[0]).into_iter().collect::<Vec<_>>(), ["https://a.test", "https://a.test."]);
        let (sites, _) = group(&[setting(2, "https://a.test/", ALLOW)]);
        assert_eq!(data_origins(&sites[0]).into_iter().collect::<Vec<_>>(), ["https://a.test"]);
    }

    #[test]
    fn a_list_that_could_not_be_read_is_not_an_empty_one() {
        let mut list = SiteList::default();
        list.take(None);
        assert_eq!(serde_json::to_value(list.view(false)).unwrap()["state"], "failed");
        list.take(Some(Vec::new()));
        assert_eq!(serde_json::to_value(list.view(false)).unwrap()["state"], "read");
    }

    #[test]
    fn a_running_page_is_picked_before_a_sleeping_one() {
        assert_eq!(pick_page([(1, true), (2, false), (3, false)]), Some((2, false)));
        assert_eq!(pick_page([(1, true), (2, true)]), Some((1, true)), "all asleep: the first, to be woken");
        assert_eq!(pick_page::<u8>([]), None);
    }

    #[test]
    fn a_reply_is_sent_once_and_fails_if_it_is_never_answered() {
        let sent = Rc::new(Cell::new((0, 9)));
        let send = |sent: &Rc<Cell<(u32, usize)>>| {
            let sent = sent.clone();
            move |value| sent.set((sent.get().0 + 1, value))
        };
        let reply = Reply::new(send(&sent));
        let other = reply.clone();
        drop(reply);
        assert_eq!(sent.get(), (0, 9), "a holder is left");
        drop(other);
        assert_eq!(sent.get(), (1, 0));
        let reply = Reply::new(send(&sent));
        reply.value.set(2);
        drop(reply);
        assert_eq!(sent.get(), (2, 2));
    }

    #[test]
    fn a_private_window_is_given_no_sites() {
        let (sites, _) = group(&[setting(2, "https://a.test/", ALLOW)]);
        let list = SiteList { sites, load: Load::Read, ..SiteList::default() };
        let json = |private| serde_json::to_value(list.view(private)).unwrap();
        assert_eq!(json(true), serde_json::json!({ "state": "private", "more": false, "sites": [] }));
        assert_eq!(json(false)["sites"][0]["origin"], "https://a.test");
        assert_eq!(json(false)["sites"][0]["perms"][0]["allow"], true);
        assert_eq!(serde_json::to_value(SiteList::default().view(false)).unwrap()["state"], "");
    }
}
