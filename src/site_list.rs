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
use crate::tabs::TabId;
use serde::Serialize;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// How many sites the page is given, the first by address.
const MAX_SITES: usize = 200;
/// A longer text is no origin (a scheme, a host name of at most 253
/// characters and a port).
const MAX_ORIGIN: usize = 300;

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
        let Some(kind) = site_info::kind_of(*kind) else { continue };
        if *state != ALLOW && *state != BLOCK {
            continue;
        }
        let Some(origin) = site_info::origin_of(stored).filter(|o| is_site(o)) else { continue };
        if stored.len() > MAX_ORIGIN {
            continue;
        }
        let perms = by_origin.entry(origin).or_default();
        if !perms.iter().any(|p| p.kind == kind.id && p.stored == *stored) {
            perms.push(Perm { kind: kind.id, name: kind.name, state: *state, stored: stored.clone() });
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
    /// A hidden page they went through when no web page was open; dropped
    /// when the last answer is in.
    scratch: Option<wry::WebView>,
}

/// An answer from WebView2, sent back to the event loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    /// The profile's permission settings (`None`: unreadable).
    Listed { serial: u32, list: Option<Vec<PermissionSetting>> },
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

#[derive(Serialize)]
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
            .map(|s| SiteView {
                origin: &s.origin,
                perms: s.perms.iter().map(|p| PermView { name: i18n::t(p.name), allow: p.state == ALLOW }).collect(),
            })
            .collect();
        View { state, more: self.more, sites }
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

/// Runs `f` with a webview of the normal profile: an open page's, else a
/// hidden blank one. False (and `f` not run) if there is neither.
fn with_profile(app: &mut App, f: impl FnOnce(&wry::WebView)) -> bool {
    if app.content_view().is_none() && app.settings.sites.scratch.is_none() {
        app.settings.sites.scratch = crate::exit_clear::scratch_view(app);
    }
    let Some(view) = app.content_view().or(app.settings.sites.scratch.as_ref()) else { return false };
    f(view);
    true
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
    let proxy = app.proxy().clone();
    let asked = with_profile(app, |view| {
        native::site_permissions(view, move |list| {
            let _ = proxy.send_event(UserEvent::SiteList(Done::Listed { serial, list }));
        });
    });
    if asked {
        app.settings.sites.pending += 1;
    } else {
        app.settings.sites.load = Load::Failed;
        crate::settings::redraw(app);
    }
}

/// Removes every saved permission of `origin`, if the list has the site; tab
/// `tab` is told how it went.
pub fn reset(app: &mut App, tab: TabId, origin: &str) {
    let Some(site) = app.settings.sites.find(origin) else { return };
    let calls: Vec<(i32, String)> = site.perms.iter().map(|p| (p.kind, p.stored.clone())).collect();
    let origin = site.origin.clone();
    let proxy = app.proxy().clone();
    // Calls not answered, and whether every answer so far was yes.
    let left = Rc::new(Cell::new((calls.len(), true)));
    let started = with_profile(app, |view| {
        for (kind, stored) in calls {
            let (left, proxy, origin) = (left.clone(), proxy.clone(), origin.clone());
            native::set_site_permission(view, kind, &stored, DEFAULT, move |ok| {
                let (n, all) = left.get();
                left.set((n.saturating_sub(1), all && ok));
                if n == 1 {
                    let _ = proxy.send_event(UserEvent::SiteList(Done::Reset { tab, origin, ok: all && ok }));
                }
            });
        }
    });
    if started {
        app.settings.sites.pending += 1;
    } else {
        crate::settings::on_site(app, tab, "site-reset-failed", &origin);
    }
}

/// Deletes what `origin` stored (its cookies and storage), if the list has
/// the site; tab `tab` is told how it went. The page asked first.
pub fn clear(app: &mut App, tab: TabId, origin: &str) {
    let Some(origin) = app.settings.sites.find(origin).map(|s| s.origin.clone()) else { return };
    let proxy = app.proxy().clone();
    let (site, asked) = (origin.clone(), origin.clone());
    let started = with_profile(app, |view| {
        native::clear_site_data(view, &asked, move |ok| {
            let _ = proxy.send_event(UserEvent::SiteList(Done::Cleared { tab, origin: site, ok }));
        });
    });
    if started {
        app.settings.sites.pending += 1;
    } else {
        crate::settings::on_site(app, tab, "site-clear-failed", &origin);
    }
}

pub fn on_done(app: &mut App, done: Done) {
    app.settings.sites.pending = app.settings.sites.pending.saturating_sub(1);
    match done {
        Done::Listed { serial, list: answer } => {
            let list = &mut app.settings.sites;
            if serial == list.serial {
                list.load = if answer.is_some() { Load::Read } else { Load::Failed };
                (list.sites, list.more) = group(&answer.unwrap_or_default());
                crate::settings::redraw(app);
            }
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
            setting(99, "https://c.test/", ALLOW),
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
