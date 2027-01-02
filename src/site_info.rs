//! The site information panel: a click on the address box's connection mark
//! (the lock, "Not secure", a certificate error) opens it under the mark,
//! in the overlay. It names the site and its connection, lists the site's
//! permissions with Ask / Allow / Block for each, and deletes what the
//! site stored (its cookies and storage, nothing else).
//!
//! A permission chosen in a page's own prompt is kept in the profile, and
//! until now nothing in Taser could take one back; this is where it is
//! taken back. The panel is about the page's origin (`https://host[:port]`);
//! only http(s) pages have one. A host written with a trailing dot is an
//! origin of its own for cookies and storage, which the panel names and
//! deletes, but WebView2 keeps its permissions with those of the host without
//! the dot (`page_origin_of`, `origin_of`).
//!
//! The overlay page only draws what Rust sends (`xbSite.show`) and sends the
//! user's choices back (`si-*`), each acted on only while the panel is up.

use crate::app::{App, UserEvent};
use crate::commands::UiCommand;
use crate::i18n;
use crate::native;
use crate::overlay::{self, Mode};
use crate::top_rows::TopRows;
use serde::Serialize;

/// The panel's width and the heights its height is made of (logical px);
/// must match overlay.html (`#site`). The list scrolls if they are off.
const PANEL_W: f64 = 340.0;
const HEAD_H: f64 = 82.0;
const LIST_HEAD_H: f64 = 40.0;
const ROW_H: f64 = 36.0;
const FOOT_H: f64 = 116.0;
/// The overlay page's own 1px border, above and below.
const BORDER: f64 = 2.0;
const EDGE: f64 = 8.0;

/// A permission kind: its `COREWEBVIEW2_PERMISSION_KIND`, the key of its name
/// (`i18n`), and whether its default is to ask (all but autoplay, whose
/// default is the browser's rule).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kind {
    pub id: i32,
    pub name: &'static str,
    ask: bool,
}

const fn kind(id: i32, name: &'static str) -> Kind {
    Kind { id, name, ask: true }
}

/// `COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS`.
pub const NOTIFICATIONS: i32 = 4;

/// Offered for every site, in this order.
pub const KINDS: [Kind; 6] = [
    kind(3, "site.perm.location"),
    kind(2, "site.perm.camera"),
    kind(1, "site.perm.microphone"),
    kind(NOTIFICATIONS, "site.perm.notifications"),
    kind(6, "site.perm.clipboard"),
    Kind { id: 9, name: "site.perm.autoplay", ask: false },
];

/// Shown only for a site that has one of them set.
const OTHER_KINDS: [Kind; 6] = [
    kind(7, "site.perm.downloads"),
    kind(8, "site.perm.file-editing"),
    kind(10, "site.perm.local-fonts"),
    kind(11, "site.perm.midi"),
    kind(12, "site.perm.window-management"),
    kind(5, "site.perm.sensors"),
];

pub fn kind_of(id: i32) -> Option<Kind> {
    KINDS.iter().chain(OTHER_KINDS.iter()).copied().find(|k| k.id == id)
}

/// `COREWEBVIEW2_PERMISSION_STATE`: 0 the default (ask), 1 allow, 2 block.
pub const DEFAULT: i32 = 0;
pub const ALLOW: i32 = 1;
pub const BLOCK: i32 = 2;

/// The keys (`i18n`) of what the panel says about the connection, by the
/// indicator's state.
pub const CONN_SECURE: &str = "site.conn.secure";
pub const CONN_INSECURE: &str = "site.conn.insecure";
pub const CONN_CERT: &str = "site.conn.cert";
pub const CONN_CRASHED: &str = "site.conn.crashed";
pub const CONN_HUNG: &str = "site.conn.hung";

/// The keys of the footer's messages.
pub const SAID_SAVED: &str = "site.said.saved";
pub const SAID_SAVE_FAILED: &str = "site.said.save-failed";
pub const SAID_LIST_FAILED: &str = "site.said.list-failed";
pub const SAID_CLEARING: &str = "site.said.clearing";
pub const SAID_CLEARED: &str = "site.said.cleared";
pub const SAID_CLEAR_FAILED: &str = "site.said.clear-failed";

/// Messages from the indicator and from the panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiteCmd {
    /// The mark was clicked; its left edge (CSS px of the UI webview).
    Open(u16),
    /// Permission `kind` of the panel's site set to `state`.
    Permission { kind: i32, state: i32 },
    /// Delete the panel's site's data (the panel asked first).
    Clear,
    /// Internal: the profile's permission settings (`None`: unreadable),
    /// asked for by open number `serial`. Never parsed.
    Listed { serial: u32, list: Option<Vec<native::PermissionSetting>> },
    /// Internal: a permission change finished. Never parsed.
    Set { serial: u32, kind: i32, state: i32, ok: bool },
    /// Internal: deleting the site's data finished. Never parsed.
    Cleared { serial: u32, ok: bool },
}

impl SiteCmd {
    pub const NAMES: &[&str] = &["site-info", "si-perm", "si-clear"];

    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        Some(match (name, arg) {
            ("site-info", Some(x)) => Self::Open(x.parse().ok()?),
            ("si-perm", Some(a)) => {
                let (k, s) = a.split_once(':')?;
                let (kind, state) = (k.parse::<i32>().ok()?, s.parse::<i32>().ok()?);
                kind_of(kind)?;
                if ![DEFAULT, ALLOW, BLOCK].contains(&state) {
                    return None;
                }
                Self::Permission { kind, state }
            }
            ("si-clear", None) => Self::Clear,
            _ => return None,
        })
    }
}

/// The panel's state, kept between its opening and its next one.
#[derive(Default)]
pub struct SiteInfo {
    /// The origin whose permissions the panel lists and sets (`origin_of`),
    /// open or opening.
    origin: String,
    /// The page's own origin (`page_origin_of`): the one it names and whose
    /// data it deletes.
    page: String,
    /// Left edge of the mark it hangs under.
    anchor: f64,
    /// Bumped on every opening; an answer for an earlier one is dropped.
    serial: u32,
    /// Asked to open, waiting for the permission list.
    opening: bool,
    /// The site's permissions that are not the default: (kind, state).
    perms: Vec<(i32, i32)>,
    status: &'static str,
    /// Result of the last deletion of a site's data.
    #[cfg(feature = "selftest")]
    pub cleared: Option<bool>,
}

impl SiteInfo {
    #[cfg(feature = "selftest")]
    pub fn origin(&self) -> &str {
        &self.origin
    }
}

/// The origin WebView2 keeps an http(s) page's permissions under:
/// `scheme://host`, with the port only when it is not the scheme's default,
/// and without the host's trailing dot. `None` for any other address.
pub fn origin_of(url: &str) -> Option<String> {
    origin_with(url, |host| host.trim_end_matches('.'))
}

/// The origin of an http(s) page as the browser keeps its cookies and storage:
/// `origin_of`, but with the host's trailing dot when the address has one.
pub fn page_origin_of(url: &str) -> Option<String> {
    origin_with(url, |host| host)
}

/// The origin of `url` with its host passed through `keep`.
fn origin_with(url: &str, keep: fn(&str) -> &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "https" => "443",
        "http" => "80",
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#', '\\']).next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let (host, port) = match host_port.find(']') {
        Some(end) if host_port.starts_with('[') => (&host_port[..=end], host_port[end + 1..].strip_prefix(':')),
        _ => match host_port.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (host_port, None),
        },
    };
    if host.trim_end_matches('.').is_empty() {
        return None;
    }
    let host = keep(host).to_ascii_lowercase();
    match port.filter(|p| !p.is_empty() && *p != default_port) {
        Some(p) if p.bytes().all(|b| b.is_ascii_digit()) => Some(format!("{scheme}://{host}:{p}")),
        Some(_) => None,
        None => Some(format!("{scheme}://{host}")),
    }
}

/// Whether two origins name the same site (WebView2 may write one with a
/// trailing slash).
fn same_origin(a: &str, b: &str) -> bool {
    a.trim_end_matches('/').eq_ignore_ascii_case(b.trim_end_matches('/'))
}

/// The non-default permissions of `origin` in `list`, as (kind, state).
pub fn perms_of(list: &[native::PermissionSetting], origin: &str) -> Vec<(i32, i32)> {
    let mut out: Vec<(i32, i32)> = Vec::new();
    for (kind, o, state) in list {
        if same_origin(o, origin)
            && *state != DEFAULT
            && kind_of(*kind).is_some()
            && !out.iter().any(|(k, _)| k == kind)
        {
            out.push((*kind, *state));
        }
    }
    out
}

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Row {
    pub kind: i32,
    pub name: &'static str,
    pub state: i32,
    /// The default option's label: "Ask", or "Default" for autoplay.
    pub default: &'static str,
}

/// The panel's rows: every kind of `KINDS`, then any other kind the site
/// has set.
pub fn rows(perms: &[(i32, i32)]) -> Vec<Row> {
    let state = |id| perms.iter().find(|(k, _)| *k == id).map_or(DEFAULT, |(_, s)| *s);
    let row = |k: &Kind| Row {
        kind: k.id,
        name: i18n::t(k.name),
        state: state(k.id),
        default: if k.ask { i18n::t("site.choice-ask") } else { i18n::t("site.choice-default") },
    };
    let mut out: Vec<Row> = KINDS.iter().map(row).collect();
    out.extend(OTHER_KINDS.iter().filter(|k| perms.iter().any(|(id, _)| *id == k.id)).map(row));
    out
}

#[derive(Serialize)]
struct View<'a> {
    host: &'a str,
    origin: &'a str,
    conn: &'static str,
    rows: Vec<Row>,
    status: &'static str,
}

/// Where the panel goes: under the strip, its left edge near the mark's.
fn panel_rect(size: tao::dpi::LogicalSize<f64>, left: f64, rows: usize, top: TopRows) -> wry::Rect {
    let w = PANEL_W.min((size.width - 2.0 * EDGE).max(1.0));
    let x = (left - 4.0).min(size.width - w - EDGE).max(0.0);
    let y = top.toolbar_bottom() + 2.0;
    let h = (BORDER + HEAD_H + LIST_HEAD_H + rows as f64 * ROW_H + FOOT_H).min((size.height - y - EDGE).max(1.0));
    overlay::rect(x, y, w, h)
}

/// The host of an origin, as the origin spells it (`url::host_of` drops a
/// trailing dot).
fn host_shown(origin: &str) -> &str {
    let rest = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    match rest.rsplit_once(':') {
        // Not a colon inside an IPv6 literal.
        Some((host, port)) if !port.ends_with(']') => host,
        _ => rest,
    }
}

/// The active tab's page origin, if it has one.
fn active_origin(app: &App) -> Option<String> {
    let id = app.win().tabs.active()?;
    page_origin_of(&app.win().tabs.get(id)?.url)
}

/// What the indicator shows for the active tab, as one sentence.
fn connection(app: &App) -> &'static str {
    use crate::policy::Security;
    let Some(t) = app.win().tabs.active().and_then(|id| app.win().tabs.get(id)) else { return "" };
    if app.policy.is_crashed(t.id) {
        return i18n::t(CONN_CRASHED);
    }
    if app.policy.is_hung(t.id) {
        return i18n::t(CONN_HUNG);
    }
    match app.policy.indicator(t.id, &t.url, &t.page_url) {
        Security::Secure => i18n::t(CONN_SECURE),
        Security::NotSecure => i18n::t(CONN_INSECURE),
        Security::CertError => i18n::t(CONN_CERT),
        Security::None => "",
    }
}

/// The mark: opens the panel for the active tab's site, or closes it.
fn open(app: &mut App, left: f64) {
    if app.win().overlay.mode == Mode::SiteInfo {
        overlay::close(app);
        app.focus_after_switch();
        return;
    }
    let Some(page) = active_origin(app) else { return };
    let Some(origin) = origin_of(&page) else { return };
    let s = &mut app.win_mut().site;
    s.serial = s.serial.wrapping_add(1);
    s.origin = origin;
    s.page = page;
    s.anchor = left;
    s.opening = true;
    s.perms.clear();
    s.status = "";
    let serial = s.serial;
    let proxy = app.proxy().clone();
    let win = app.win_id();
    let done = move |list| {
        let _ = proxy.send_event(UserEvent::Ui(win, UiCommand::Site(SiteCmd::Listed { serial, list })));
    };
    match app.window_view() {
        Some(v) => native::site_permissions(v, done),
        None => done(None),
    }
}

/// Draws the panel; `keep`: an update of the panel already up.
fn render(app: &mut App, keep: bool) {
    let view = View {
        host: host_shown(&app.win().site.page),
        origin: &app.win().site.page,
        conn: connection(app),
        rows: rows(&app.win().site.perms),
        status: app.win().site.status,
    };
    let n = view.rows.len();
    let Ok(json) = serde_json::to_string(&view) else { return };
    if !keep {
        crate::popup::close(app, false);
        overlay::hand_over_from_strip(app, Some(overlay::Opener::Site));
        if app.win().fullscreen.on() {
            crate::page_tools::leave_fullscreen(app);
        }
    }
    let bounds = panel_rect(overlay::win_size(app), app.win().site.anchor, n, app.top_rows());
    overlay::show(app, Mode::SiteInfo, format!("xbSite.show({json},{keep})"), bounds);
    if !keep && app.win().overlay.mode == Mode::SiteInfo {
        let _ = app.win().ui.evaluate_script("xbSecurity.expanded(true)");
    }
}

pub fn on_command(app: &mut App, cmd: SiteCmd) {
    match cmd {
        SiteCmd::Open(left) => open(app, f64::from(left)),
        SiteCmd::Listed { serial, list } => {
            let s = &app.win().site;
            let up = app.win().overlay.mode == Mode::SiteInfo;
            if serial != s.serial || !(s.opening || up) {
                return;
            }
            // Opened for a page that is no longer the one shown: not now.
            if s.opening && active_origin(app).as_deref() != Some(s.page.as_str()) {
                app.win_mut().site.opening = false;
                return;
            }
            let s = &mut app.win_mut().site;
            match list {
                Some(list) => s.perms = perms_of(&list, &s.origin),
                None => s.status = i18n::t(SAID_LIST_FAILED),
            }
            let keep = !s.opening;
            s.opening = false;
            render(app, keep);
        }
        SiteCmd::Permission { kind, state } => {
            if app.win().overlay.mode != Mode::SiteInfo {
                return;
            }
            let (serial, origin) = (app.win().site.serial, app.win().site.origin.clone());
            // A site that may notify from now on is not left asleep.
            if kind == NOTIFICATIONS && state == ALLOW {
                crate::sleep::wake_site(app, &origin);
            }
            let proxy = app.proxy().clone();
            let win = app.win_id();
            let done = move |ok| {
                let _ = proxy.send_event(UserEvent::Ui(win, UiCommand::Site(SiteCmd::Set { serial, kind, state, ok })));
            };
            match app.window_view() {
                Some(v) => native::set_site_permission(v, kind, &origin, state, done),
                None => done(false),
            }
        }
        SiteCmd::Set { serial, kind, state, ok } => {
            if serial != app.win().site.serial {
                return;
            }
            let s = &mut app.win_mut().site;
            if ok {
                s.perms.retain(|(k, _)| *k != kind);
                if state != DEFAULT {
                    s.perms.push((kind, state));
                }
                s.status = i18n::t(SAID_SAVED);
            } else {
                s.status = i18n::t(SAID_SAVE_FAILED);
            }
            // Redrawn either way: a failed choice goes back to what it was.
            if app.win().overlay.mode == Mode::SiteInfo {
                render(app, true);
            }
        }
        SiteCmd::Clear => {
            if app.win().overlay.mode != Mode::SiteInfo {
                return;
            }
            let (serial, page) = (app.win().site.serial, app.win().site.page.clone());
            app.win_mut().site.status = i18n::t(SAID_CLEARING);
            render(app, true);
            let proxy = app.proxy().clone();
            let win = app.win_id();
            let done = move |ok| {
                let _ = proxy.send_event(UserEvent::Ui(win, UiCommand::Site(SiteCmd::Cleared { serial, ok })));
            };
            match app.window_view() {
                Some(v) => native::clear_site_data(v, &page, done),
                None => done(false),
            }
        }
        SiteCmd::Cleared { serial, ok } => {
            #[cfg(feature = "selftest")]
            {
                app.win_mut().site.cleared = Some(ok);
            }
            if serial != app.win().site.serial {
                return;
            }
            app.win_mut().site.status = i18n::t(if ok { SAID_CLEARED } else { SAID_CLEAR_FAILED });
            if app.win().overlay.mode == Mode::SiteInfo {
                render(app, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_are_scheme_host_and_a_port_other_than_the_default() {
        assert_eq!(origin_of("https://Example.COM/a?b#c").as_deref(), Some("https://example.com"));
        assert_eq!(origin_of("https://example.com:443/").as_deref(), Some("https://example.com"));
        assert_eq!(origin_of("http://example.com:80").as_deref(), Some("http://example.com"));
        assert_eq!(origin_of("http://127.0.0.1:8080/x").as_deref(), Some("http://127.0.0.1:8080"));
        assert_eq!(origin_of("https://user:pw@example.com./").as_deref(), Some("https://example.com"));
        assert_eq!(origin_of("https://[::1]:8443/").as_deref(), Some("https://[::1]:8443"));
        assert_eq!(origin_of("HTTPS://example.com").as_deref(), Some("https://example.com"));
        for bad in [
            "about:blank",
            "file:///C:/x",
            "chrome-extension://abcdefghijklmnopabcdefghijklmnop/p.html",
            "javascript:alert(1)",
            "xb://ui/",
            "https:///x",
            "https://example.com:12a/",
        ] {
            assert_eq!(origin_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_trailing_dot_is_the_pages_but_not_its_permissions() {
        for (url, page, permissions) in [
            ("https://Example.com./a", "https://example.com.", "https://example.com"),
            ("http://u@example.com.:8080/", "http://example.com.:8080", "http://example.com:8080"),
            ("https://example.com.:443", "https://example.com.", "https://example.com"),
            ("https://example.com/", "https://example.com", "https://example.com"),
        ] {
            assert_eq!(page_origin_of(url).as_deref(), Some(page), "{url}");
            assert_eq!(origin_of(url).as_deref(), Some(permissions), "{url}");
            // What is opened from a page's origin gives the same permissions.
            assert_eq!(origin_of(page).as_deref(), Some(permissions), "{url}");
        }
        assert_eq!(page_origin_of("https://./"), None);
        for (origin, host) in [
            ("https://example.com.", "example.com."),
            ("http://example.com.:8080", "example.com."),
            ("http://127.0.0.1:8080", "127.0.0.1"),
            ("https://[::1]", "[::1]"),
            ("https://[::1]:8443", "[::1]"),
        ] {
            assert_eq!(host_shown(origin), host, "{origin}");
        }
    }

    #[test]
    fn only_the_sites_own_known_settings_are_listed() {
        let list = vec![
            (3, "https://example.com".to_string(), BLOCK),
            (2, "https://example.com/".to_string(), ALLOW),
            (4, "https://other.example".to_string(), BLOCK),
            (1, "https://example.com:8443".to_string(), BLOCK),
            (99, "https://example.com".to_string(), BLOCK),
            (6, "https://example.com".to_string(), DEFAULT),
            (12, "https://EXAMPLE.com".to_string(), ALLOW),
        ];
        assert_eq!(perms_of(&list, "https://example.com"), vec![(3, BLOCK), (2, ALLOW), (12, ALLOW)]);
    }

    #[test]
    fn every_text_has_its_key() {
        let keys = [CONN_SECURE, CONN_INSECURE, CONN_CERT, CONN_CRASHED, CONN_HUNG];
        let said = [SAID_SAVED, SAID_SAVE_FAILED, SAID_LIST_FAILED, SAID_CLEARING, SAID_CLEARED, SAID_CLEAR_FAILED];
        let names = KINDS.iter().chain(OTHER_KINDS.iter()).map(|k| k.name);
        for key in keys.into_iter().chain(said).chain(names) {
            assert_ne!(i18n::t(key), key, "{key} is in no table");
        }
    }

    #[test]
    fn rows_offer_the_common_kinds_and_any_other_the_site_set() {
        let r = rows(&[(3, BLOCK), (12, ALLOW)]);
        let names: Vec<_> = r.iter().map(|r| r.name).collect();
        assert_eq!(
            names,
            ["Location", "Camera", "Microphone", "Notifications", "Clipboard", "Autoplay", "Window management"]
        );
        assert_eq!((r[0].kind, r[0].state, r[0].default), (3, BLOCK, "Ask"));
        assert_eq!((r[1].state, r[5].default), (DEFAULT, "Default"));
        assert_eq!((r[6].kind, r[6].state), (12, ALLOW));
        assert_eq!(rows(&[]).len(), KINDS.len());
    }

    #[test]
    fn parses_panel_messages() {
        let p = SiteCmd::parse;
        assert_eq!(p("site-info", Some("212")), Some(SiteCmd::Open(212)));
        assert_eq!(p("si-perm", Some("3:2")), Some(SiteCmd::Permission { kind: 3, state: BLOCK }));
        assert_eq!(p("si-perm", Some("12:0")), Some(SiteCmd::Permission { kind: 12, state: DEFAULT }));
        assert_eq!(p("si-clear", None), Some(SiteCmd::Clear));
        for (n, a) in [
            ("site-info", None),
            ("site-info", Some("-1")),
            ("site-info", Some("70000")),
            ("si-perm", Some("3:3")),
            ("si-perm", Some("3:-1")),
            ("si-perm", Some("0:1")),
            ("si-perm", Some("99:1")),
            ("si-perm", Some("3")),
            ("si-perm", None),
            ("si-clear", Some("https://example.com")),
        ] {
            assert_eq!(p(n, a), None, "{n} {a:?}");
        }
    }

    #[test]
    fn panel_hangs_under_the_mark_inside_the_window() {
        let parts = |r: wry::Rect| {
            let (p, s) = (r.position.to_logical::<f64>(1.0), r.size.to_logical::<f64>(1.0));
            (p.x, p.y, s.width, s.height)
        };
        let size = tao::dpi::LogicalSize::new(1200.0, 800.0);
        let y = TopRows::NORMAL.toolbar_bottom() + 2.0;
        let h = BORDER + HEAD_H + LIST_HEAD_H + 6.0 * ROW_H + FOOT_H;
        assert_eq!(parts(panel_rect(size, 212.0, 6, TopRows::NORMAL)), (208.0, y, PANEL_W, h));
        // Never past the right edge, never taller than the room under the strip.
        assert_eq!(parts(panel_rect(size, 1100.0, 6, TopRows::NORMAL)).0, 1200.0 - PANEL_W - EDGE);
        let small = tao::dpi::LogicalSize::new(300.0, 240.0);
        assert_eq!(
            parts(panel_rect(small, 100.0, 6, TopRows::NORMAL)),
            (EDGE, y, 300.0 - 2.0 * EDGE, 240.0 - y - EDGE)
        );
    }
}
