//! Browsing history in `history.jsonl` and the address-bar suggestions drawn
//! from it.
//!
//! - One `{"u","t","ts"}` object per line (address, title, unix seconds),
//!   appended in whole lines; `"k"` marks a visit the user did not start
//!   (1: it does not count toward frequency) or a later title (2). Only
//!   http(s) addresses within 8 KiB, never the UI origin, without user name,
//!   password or `#fragment`; titles are cut to 512 characters.
//! - What is read back is untrusted: every line is checked again, bad lines
//!   and a torn last line are skipped, and only the last 16 MiB are read.
//!   A file that needed any of that is rewritten (atomically), so later
//!   appends never glue onto a torn line.
//! - At most 50,000 lines: more are compacted to the newest 40,000 (and at
//!   most 12 MiB), at load and at run time.
//! - New visits are buffered and appended every 2 s and at exit; deleting
//!   and clearing rewrite the file atomically. All file work happens on one
//!   background thread, started after startup (`preload`). Nothing on the UI
//!   thread waits for the load except the exit flush: until it is merged,
//!   suggestions and the list show what this run recorded, and deletions
//!   made meanwhile are applied to what the load brings (`merge`).
//! - Suggestions rank every source (history now, bookmarks later) through
//!   `rank`, by match kind, frequency and recency. The address bar's inline
//!   completion is taken from the same ranked rows (`completion`).

use crate::store::{self, Answer};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const FILE: &str = "history.jsonl";
/// Most lines kept; more are compacted to `COMPACT_TO`.
pub const MAX_ENTRIES: usize = 50_000;
pub const COMPACT_TO: usize = 40_000;
/// Only this much of the file's end is read; a larger file is compacted.
pub const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// A compacted file stays below this, whatever the entries' sizes.
const COMPACT_BYTES: usize = 12 * 1024 * 1024;
pub const MAX_TITLE: usize = 512;
const FLUSH_EVERY: Duration = Duration::from_secs(2);
/// How long until a file that could not be read is asked for again.
const RETRY_LOAD: Duration = Duration::from_secs(30);
/// Suggestions shown under the address bar.
pub const SUGGESTIONS: usize = 8;
/// Rows the history list shows at once.
pub const LIST_MAX: usize = 200;
/// Titles shorter queries are not matched against (one or two letters
/// match nearly every title).
const TITLE_QUERY_MIN: usize = 3;
/// A title that changes this long after the visit is not written (pages
/// that keep retitling themselves would grow the file); it still shows
/// until the next start.
const RETITLE_WINDOW: u64 = 30;
/// The same address again within this many seconds (an in-page `#anchor`,
/// a page reloading itself) is the same visit. The window runs from the
/// latest repeat, so a page reloading itself every few seconds stays one
/// visit however long it runs.
const REPEAT_WINDOW: u64 = 10;

/// What `History::import` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Imported {
    Added(usize),
    /// Everything was cleared in this run: nothing is brought back.
    Cleared,
    /// There are new addresses, and no room for them beside what is there.
    Full,
}

/// Kinds of line (`Visit::k`).
pub const VISIT_USER: u8 = 0;
pub const VISIT_AUTO: u8 = 1;
pub const VISIT_TITLE: u8 = 2;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Visit {
    pub u: String,
    #[serde(default)]
    pub t: String,
    pub ts: u64,
    /// `VISIT_USER` (omitted), `VISIT_AUTO` or `VISIT_TITLE`.
    #[serde(default, skip_serializing_if = "is_user")]
    pub k: u8,
}

fn is_user(k: &u8) -> bool {
    *k == VISIT_USER
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// A title as kept: no control characters, at most `MAX_TITLE` characters.
pub fn clean_title(title: &str) -> String {
    title.chars().filter(|c| !c.is_control()).take(MAX_TITLE).collect::<String>().trim().to_string()
}

/// Whether an address may be kept in history.
pub fn recordable(url: &str) -> bool {
    crate::url::is_tab_url(url) && !crate::ui::is_ui_url(url) && !url.chars().any(char::is_control)
}

/// An address as kept: without `#fragment` (a jump within the page is the
/// same page) and without `user:password@` (never written to disk).
pub fn normalize(url: &str) -> String {
    without_userinfo(url.split('#').next().unwrap_or(url))
}

/// An address without `user:password@` (never written to disk) and without
/// an empty trailing `#`; any other `#fragment` stays (bookmarks keep it).
pub fn without_userinfo(url: &str) -> String {
    let url = url.strip_suffix('#').unwrap_or(url);
    if let Some(i) = url.find("://") {
        let (scheme, rest) = url.split_at(i + 3);
        let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
        if let Some(at) = authority.rfind('@') {
            return format!("{scheme}{}", &rest[at + 1..]);
        }
    }
    url.to_string()
}

/// A visit within the limits, or None if it must not be kept.
fn clean(v: Visit, now: u64) -> Option<Visit> {
    let u = normalize(&v.u);
    (v.k <= VISIT_TITLE && recordable(&u)).then(|| Visit { t: clean_title(&v.t), ts: v.ts.min(now), u, k: v.k })
}

/// Text as every search compares it (history, bookmarks, open tabs):
/// `str::to_lowercase`, with the English and Turkish i's as one letter:
/// "I", "İ" (U+0130), "ı" (U+0131) and "i" all fold to "i". Plain
/// `to_lowercase` turns "İ" into "i" and a combining dot above (U+0307)
/// and keeps "ı", so "istanbul" would not find "İstanbul" and "ISTANBUL"
/// would not find "ıstanbul". Here "ı" becomes "i" and a combining dot
/// right after an "i" is dropped, which also folds a decomposed "İ" (an
/// "I" and a combining dot). Everything else is as `to_lowercase` has it,
/// final sigma included. The cost: "ı" and "i" no longer tell words apart
/// ("kır" also finds "kir"), which a search can live with.
pub fn search_fold(text: &str) -> String {
    // Most addresses and titles: no "İ", "ı" or combining dot to look for.
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let lower = text.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    for c in lower.chars() {
        match c {
            '\u{131}' => out.push('i'),
            '\u{307}' if out.ends_with('i') => {}
            _ => out.push(c),
        }
    }
    out
}

/// Folded address (`search_fold`) without scheme and `www.`: what typed
/// text matches. Typed text goes through it too.
pub fn url_key(url: &str) -> String {
    let lower = search_fold(url);
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")).unwrap_or(&lower);
    rest.strip_prefix("www.").unwrap_or(rest).to_string()
}

// ---------------------------------------------------------------- ranking

/// One thing a source can suggest. Address and title live as long as the
/// source (`'s`); the match keys only for the call (`'k`), so a source may
/// make them on the fly.
pub struct Candidate<'s, 'k> {
    pub url: &'s str,
    pub title: &'s str,
    /// `url_key(url)`.
    pub key: &'k str,
    /// `search_fold(title)`.
    pub tkey: &'k str,
    /// Last visit (unix seconds; 0 if never).
    pub last: u64,
    /// Visits the user started.
    pub count: u32,
    /// Source weight (history 1.0).
    pub weight: f32,
}

/// Something suggestions are drawn from (history; bookmarks in task 6).
pub trait SuggestSource {
    fn each<'s>(&'s self, f: &mut dyn FnMut(Candidate<'s, '_>));
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub u: String,
    pub t: String,
}

/// Match score of a candidate for a query key, 0 if it does not match.
/// Titles only count for queries of `TITLE_QUERY_MIN` characters or more.
fn match_score(q: &str, titles: bool, c: &Candidate<'_, '_>) -> f32 {
    if c.key.starts_with(q) {
        // Shorter remainders first: "exa" ranks example.com above example.com/a/b.
        let rest = (c.key.len() - q.len()) as f32;
        return 3.0 * (1.0 + 0.5 / (1.0 + rest / 16.0));
    }
    let mut title_sub = false;
    if titles {
        for (i, _) in c.tkey.match_indices(q) {
            if c.tkey[..i].chars().next_back().is_none_or(|p| !p.is_alphanumeric()) {
                return 2.0;
            }
            title_sub = true;
        }
    }
    if c.key.contains(q) {
        1.0
    } else if title_sub {
        0.8
    } else {
        0.0
    }
}

/// The best `limit` candidates of all sources for typed `text`, each
/// address once.
pub fn rank(text: &str, sources: &[&dyn SuggestSource], now: u64, limit: usize) -> Vec<Suggestion> {
    let q = url_key(text.trim());
    if q.is_empty() || limit == 0 {
        return Vec::new();
    }
    let titles = q.chars().count() >= TITLE_QUERY_MIN;
    let mut hits: Vec<(f32, &str, &str)> = Vec::new();
    for source in sources {
        source.each(&mut |c| {
            let m = match_score(&q, titles, &c);
            if m <= 0.0 {
                return;
            }
            let age_days = now.saturating_sub(c.last) as f32 / 86_400.0;
            let freq = 1.0 + (1.0 + c.count as f32).ln();
            let recency = 0.3 + 1.0 / (1.0 + age_days / 7.0);
            hits.push((m * freq * recency * c.weight, c.url, c.title));
        });
    }
    // Enough of the best that `limit` remain once an address found by
    // several sources is counted once.
    let keep = limit.saturating_mul(sources.len().max(1));
    let by_score = |a: &(f32, &str, &str), b: &(f32, &str, &str)| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1));
    if hits.len() > keep {
        hits.select_nth_unstable_by(keep - 1, by_score);
        hits.truncate(keep);
    }
    hits.sort_unstable_by(by_score);
    let mut out: Vec<Suggestion> = Vec::with_capacity(limit);
    for (_, url, title) in hits {
        if let Some(s) = out.iter_mut().find(|s| s.u == url) {
            if s.t.is_empty() {
                s.t = title.to_string();
            }
        } else if out.len() < limit {
            out.push(Suggestion { u: url.to_string(), t: title.to_string() });
        }
    }
    out
}

// ------------------------------------------------------ inline completion

/// Typed text longer than this (bytes) gets no inline completion.
const COMPLETE_TYPED_MAX: usize = 256;
/// A completion longer than this (characters) is not offered: the address
/// box would show text the user never saw coming.
const COMPLETE_REST_MAX: usize = 256;

/// `s` split after a leading `http://` or `https://` (any case): the scheme,
/// lowercase, and what follows.
fn web_scheme(s: &str) -> Option<(&'static str, &str)> {
    ["https://", "http://"].into_iter().find_map(|scheme| {
        let head = s.get(..scheme.len())?;
        head.eq_ignore_ascii_case(scheme).then(|| (scheme, &s[scheme.len()..]))
    })
}

/// Whether two characters are one letter to a search (`search_fold`).
fn same_letter(a: char, b: char) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(&b)
    } else {
        search_fold(a.encode_utf8(&mut [0; 4])) == search_fold(b.encode_utf8(&mut [0; 4]))
    }
}

/// What follows `prefix` in `text`, the two compared letter by letter without
/// regard to case; `None` if `text` does not start with it.
fn strip_prefix_folded<'t>(text: &'t str, prefix: &str) -> Option<&'t str> {
    let mut chars = text.chars();
    for p in prefix.chars() {
        if !same_letter(chars.next()?, p) {
            return None;
        }
    }
    Some(chars.as_str())
}

/// What the address box completes typed text with (`completion`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// What goes after the typed text, shown selected.
    pub rest: String,
    /// The address Enter opens for the typed text and `rest`: the one the
    /// completion came from, up to where the completion stops (the host's
    /// own scheme, `www.` and port; a host alone is opened at `/`). The text
    /// shown is not read again: `http://nas/` is not a search for "nas", and
    /// `http://192.168.0.1/` is not opened as `https`.
    pub open: String,
}

/// What the address box completes `typed` with, from the first of
/// `addresses`, best first, that starts with it once its scheme and a leading
/// `www.` are left out (as the typed text may leave them out).
///
/// - Only text that looks like the start of one address is completed: no
///   space or control character, no `?` or `#`, at most `COMPLETE_TYPED_MAX`
///   bytes. Only `http` and `https` addresses without a user name count.
/// - The host is compared without regard to case (the typed text keeps its
///   case); the path is compared exactly, as paths are case-sensitive.
/// - Typed text that is still in the host is completed to the end of the
///   host (and port): `yo` gives `utube.com`, not a page of the site the
///   user may not want. Once the typed text has a `/`, the rest of the path
///   follows, but never a `?` or `#` or what comes after: a query may hold
///   a token, and a completion is shown in the box and opened by Enter.
/// - Typed text with a scheme only matches an address of that scheme;
///   typed text with `www.` only one that has it.
/// - The best match decides: when it has nothing left to add (the user typed
///   all of it) there is no completion, not one from a worse match.
///
/// The text to show is `typed` (as typed) and `rest`.
pub fn completion<'a>(typed: &str, addresses: impl IntoIterator<Item = &'a str>) -> Option<Completion> {
    if typed.is_empty()
        || typed.len() > COMPLETE_TYPED_MAX
        || typed.chars().any(|c| c.is_whitespace() || c.is_control() || c == '?' || c == '#')
    {
        return None;
    }
    let (typed_scheme, typed_body) = web_scheme(typed).map_or((None, typed), |(s, b)| (Some(s), b));
    let (typed_host, typed_path) = typed_body.split_at(typed_body.find('/').unwrap_or(typed_body.len()));
    if typed_host.is_empty() {
        return None;
    }
    let with_www = typed_host.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("www."));
    for address in addresses {
        let Some((scheme, body)) = web_scheme(address) else { continue };
        if typed_scheme.is_some_and(|s| s != scheme) {
            continue;
        }
        let www = body.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("www."));
        let skip = if www && !with_www { 4 } else { 0 };
        let shown = &body[skip..];
        let (authority, after) = shown.split_at(shown.find(['/', '?', '#']).unwrap_or(shown.len()));
        if authority.contains('@') {
            continue;
        }
        // `rest`, and where in `shown` it ends.
        let (rest, end) = if typed_path.is_empty() {
            let Some(rest) = strip_prefix_folded(authority, typed_host) else { continue };
            (rest, authority.len())
        } else {
            if strip_prefix_folded(authority, typed_host) != Some("") {
                continue;
            }
            let Some(tail) = after.strip_prefix(typed_path) else { continue };
            let stop = tail.find(['?', '#']).unwrap_or(tail.len());
            (&tail[..stop], authority.len() + typed_path.len() + stop)
        };
        let fit = !rest.is_empty()
            && rest.chars().count() <= COMPLETE_REST_MAX
            && !rest.chars().any(|c| c.is_whitespace() || c.is_control());
        if !fit {
            return None;
        }
        let slash = if typed_path.is_empty() { "/" } else { "" };
        return Some(Completion { rest: rest.to_string(), open: format!("{scheme}{}{slash}", &body[..skip + end]) });
    }
    None
}

/// A web address's host (with its port), `www.` dropped: what counts as
/// one site.
pub(crate) fn site_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    host.strip_prefix("www.").unwrap_or(host)
}

/// Labels longer than three characters that, under a two-letter country code,
/// are a registry's own suffix (`police.uk`, `gouv.fr`): the site is one label
/// further left. Shorter ones (`co`, `com`, `me`, `tv`, `nhs`, `ed`...) need
/// no entry, `group_of` takes them as part of the suffix already.
const REGISTRY_LABELS: &[&str] =
    &["asso", "blog", "geek", "gouv", "govt", "info", "maori", "name", "police", "presse", "school"];

/// Hosting suffixes whose subdomains belong to different people: each
/// subdomain is a site of its own (`alice.github.io` is not `bob.github.io`).
const SHARED_SUFFIXES: &[&str] = &[
    "appspot.com",
    "atlassian.net",
    "azurewebsites.net",
    "bandcamp.com",
    "bitbucket.io",
    "carrd.co",
    "cloudfront.net",
    "duckdns.org",
    "fandom.com",
    "firebaseapp.com",
    "fly.dev",
    "gitbook.io",
    "github.dev",
    "github.io",
    "gitlab.io",
    "glitch.me",
    "herokuapp.com",
    "hf.space",
    "itch.io",
    "myshopify.com",
    "neocities.org",
    "netlify.app",
    "ngrok-free.app",
    "ngrok.io",
    "notion.site",
    "onrender.com",
    "pages.dev",
    "pythonanywhere.com",
    "readthedocs.io",
    "repl.co",
    "sharepoint.com",
    "streamlit.app",
    "substack.com",
    "surge.sh",
    "tumblr.com",
    "vercel.app",
    "web.app",
    "webflow.io",
    "weebly.com",
    "wixsite.com",
    "wordpress.com",
    "workers.dev",
    "zendesk.com",
];

/// Suffixes with names at several depths (`bucket.s3.eu-west-1.amazonaws.com`,
/// `acct.blob.core.windows.net`),
/// where no fixed number of labels is a site: the host stays whole.
const WHOLE_HOST_SUFFIXES: &[&str] = &["amazonaws.com", "windows.net"];

/// What the new tab page counts as one site: `site_of` with the host cut
/// to its registrable domain, so `accounts.youtube.com`, `m.youtube.com`
/// and `www.youtube.com` are `youtube.com`. The port stays (another port is
/// another site); an empty port is dropped, a trailing dot too.
///
/// It is not the public suffix list, only a rule that fails toward not
/// merging. The site is the last two labels, except three when:
/// - the last label is a two-letter country code and the one before it is
///   short (three characters or fewer, as `co.uk`, `me.uk`, `com.tr`, `tv.tr`)
///   or listed in `REGISTRY_LABELS`;
/// - the host ends in one of `SHARED_SUFFIXES` (`alice.github.io`), or in
///   `blogspot` under any suffix (`a.blogspot.com`, `a.blogspot.com.tr`: the
///   site is the label before `blogspot` with it and what follows).
///
/// Left whole: a host with an empty label, one whose last label starts with a
/// digit (an IPv4 address in any notation, as Chromium treats it), a bracketed
/// IPv6 address, a name with fewer than three labels (`localhost`, `a.com`),
/// and one under `WHOLE_HOST_SUFFIXES`. What can still merge two owners is a
/// hosting suffix that is not listed (`a.unlisted-host.com` with
/// `b.unlisted-host.com`) and a registry label of four or more characters that
/// is not in `REGISTRY_LABELS`.
pub(crate) fn group_of(url: &str) -> String {
    let site = site_of(url).to_ascii_lowercase();
    if site.starts_with('[') {
        return site;
    }
    let (host, port) = match site.rsplit_once(':') {
        None => (site.as_str(), ""),
        Some((host, "")) => (host, ""),
        Some((host, digits)) if digits.bytes().all(|b| b.is_ascii_digit()) => (host, &site[host.len()..]),
        Some(_) => return site,
    };
    let host = host.strip_suffix('.').unwrap_or(host);
    let labels: Vec<&str> = host.split('.').collect();
    let n = labels.len();
    let last = labels[n - 1];
    if n < 3 || labels.contains(&"") || last.starts_with(|c: char| c.is_ascii_digit()) {
        return format!("{host}{port}");
    }
    let under = |s: &&str| host.strip_suffix(*s).is_some_and(|rest| rest.ends_with('.'));
    let keep = if WHOLE_HOST_SUFFIXES.iter().any(under) {
        n
    } else if let Some(i) = labels.iter().rposition(|l| *l == "blogspot").filter(|i| i + 3 >= n) {
        n - i + 1
    } else if SHARED_SUFFIXES.iter().any(under)
        || (last.len() == 2 && (labels[n - 2].len() <= 3 || REGISTRY_LABELS.contains(&labels[n - 2])))
    {
        3
    } else {
        2
    };
    format!("{}{port}", labels[n.saturating_sub(keep)..].join("."))
}

// ---------------------------------------------------------------- index

/// One address with its latest title and visit statistics.
#[derive(Clone, Debug)]
struct Page {
    url: String,
    title: String,
    key: String,
    tkey: String,
    last: u64,
    /// Visits the user started (address bar, a picked suggestion, a click).
    count: u32,
}

#[derive(Default)]
struct Index {
    pages: Vec<Page>,
    map: HashMap<String, usize>,
}

impl Index {
    fn build(visits: &[Visit]) -> Self {
        let mut index = Index::default();
        for v in visits {
            index.add(v);
        }
        index
    }

    fn add(&mut self, v: &Visit) {
        let counted = u32::from(v.k == VISIT_USER);
        match self.map.get(&v.u) {
            Some(&i) => {
                let p = &mut self.pages[i];
                if v.k != VISIT_TITLE {
                    p.count = p.count.saturating_add(counted);
                    p.last = p.last.max(v.ts);
                }
                if !v.t.is_empty() {
                    p.title.clone_from(&v.t);
                    p.tkey = search_fold(&v.t);
                }
            }
            // A title for an address no longer kept (compacted away).
            None if v.k == VISIT_TITLE => {}
            None => {
                self.map.insert(v.u.clone(), self.pages.len());
                self.pages.push(Page {
                    url: v.u.clone(),
                    title: v.t.clone(),
                    key: url_key(&v.u),
                    tkey: search_fold(&v.t),
                    last: v.ts,
                    count: counted,
                });
            }
        }
    }
}

impl SuggestSource for Index {
    fn each<'s>(&'s self, f: &mut dyn FnMut(Candidate<'s, '_>)) {
        for p in &self.pages {
            f(Candidate {
                url: &p.url,
                title: &p.title,
                key: &p.key,
                tkey: &p.tkey,
                last: p.last,
                count: p.count,
                weight: 1.0,
            });
        }
    }
}

// ---------------------------------------------------------------- file

/// One line of the file.
fn line(v: &Visit) -> Vec<u8> {
    let mut out = serde_json::to_vec(v).unwrap_or_default();
    out.push(b'\n');
    out
}

fn encode(visits: &[Visit]) -> Vec<u8> {
    visits.iter().flat_map(line).collect()
}

/// The newest visits, at most `count` of them and `max_bytes` encoded.
fn compact(visits: &[Visit], count: usize, max_bytes: usize) -> Vec<Visit> {
    let mut bytes = 0;
    let mut start = visits.len();
    while start > 0 && visits.len() - start < count {
        let len = line(&visits[start - 1]).len();
        if bytes + len > max_bytes {
            break;
        }
        bytes += len;
        start -= 1;
    }
    visits[start..].to_vec()
}

/// One untrusted line, or None if it is not a visit we may keep.
fn parse_line(raw: &[u8], now: u64) -> Option<Visit> {
    if raw.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return None;
    }
    clean(serde_json::from_slice::<Visit>(raw).ok()?, now)
}

/// The file's last `limit` bytes; true if that is not the whole file.
fn read_tail(path: &Path, limit: u64) -> std::io::Result<(Vec<u8>, bool)> {
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let truncated = len > limit;
    if truncated {
        f.seek(SeekFrom::Start(len - limit))?;
    }
    let mut bytes = Vec::with_capacity(len.min(limit) as usize);
    f.take(limit).read_to_end(&mut bytes)?;
    Ok((bytes, truncated))
}

/// What a file holds, after the checks.
#[derive(Default)]
struct Parsed {
    visits: Vec<Visit>,
    /// Lines that were skipped (bad, empty, torn, or cut off by the limit).
    skipped: usize,
    /// More than kept: the file must be rewritten.
    dirty: bool,
}

fn parse(bytes: &[u8], truncated: bool, now: u64) -> Parsed {
    let mut p = Parsed { dirty: truncated, ..Parsed::default() };
    let mut body = bytes;
    if truncated {
        // The first line was cut by the read limit.
        match body.iter().position(|&b| b == b'\n') {
            Some(i) => body = &body[i + 1..],
            None => body = &[],
        }
        p.skipped += 1;
    }
    // After the last '\n' comes either nothing or a torn line.
    let end = body.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    if end < body.len() {
        p.skipped += 1;
        p.dirty = true;
    }
    // Only the newest MAX_ENTRIES are held while reading, whatever the
    // number of lines (a file of bare newlines costs no memory).
    let mut kept: VecDeque<Visit> = VecDeque::new();
    let mut over = false;
    if end > 0 {
        for raw in body[..end - 1].split(|&b| b == b'\n') {
            let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
            match parse_line(raw, now) {
                Some(v) => {
                    if kept.len() == MAX_ENTRIES {
                        kept.pop_front();
                        over = true;
                    }
                    kept.push_back(v);
                }
                None => {
                    p.skipped += 1;
                    p.dirty = true;
                }
            }
        }
    }
    p.visits = kept.into();
    // Over the cap, or a file past the read limit: down to the compact size.
    if over || truncated {
        p.visits = compact(&p.visits, COMPACT_TO, COMPACT_BYTES);
        p.dirty = true;
    }
    p
}

/// Loaded from disk, ready to merge on the UI thread.
#[derive(Default)]
struct Loaded {
    visits: Vec<Visit>,
    bytes: u64,
    skipped: usize,
    /// The file is there but could not be read (why): what it holds is not
    /// known.
    unread: Option<String>,
}

impl Loaded {
    fn unread(why: String) -> Self {
        Self { unread: Some(why), ..Self::default() }
    }
}

/// Reads and checks the file, rewriting it if it held anything not kept.
fn load(path: &Path, now: u64) -> Loaded {
    let (bytes, truncated) = match read_tail(path, MAX_FILE_BYTES) {
        Ok(read) => read,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded::default(),
        Err(e) => return Loaded::unread(e.to_string()),
    };
    let parsed = parse(&bytes, truncated, now);
    let mut size = bytes.len() as u64;
    if parsed.dirty {
        let out = encode(&parsed.visits);
        size = out.len() as u64;
        if parsed.skipped > 0 {
            log!("{}: skipped {} unreadable line(s)", path.display(), parsed.skipped);
        }
        if let Err(e) = store::write_atomic(path, &out, false) {
            log!("cannot rewrite {}: {e}", path.display());
        }
    }
    Loaded { visits: parsed.visits, bytes: size, skipped: parsed.skipped, unread: None }
}

/// Told whether a write reached the disk.
type Ack = Box<dyn FnOnce(bool) + Send>;

enum Io {
    Load(mpsc::Sender<Loaded>),
    Append(Vec<u8>),
    Rewrite(Vec<u8>, Option<Ack>),
    Flush(Answer),
}

/// Does one piece of file work; a failed write sets `failed`, so the next
/// write replaces the whole file instead of appending to a torn one. It also
/// sets `behind`, which only this function writes and which a `Flush` answers
/// from: only a whole rewrite that gets through clears it, never an append.
fn run_io(path: &Path, io: Io, failed: &AtomicBool, behind: &AtomicBool) {
    let rewrite = matches!(io, Io::Rewrite(..));
    let result = match io {
        Io::Load(done) => {
            let _ = done.send(load(path, now_secs()));
            Ok(())
        }
        Io::Append(bytes) => {
            std::fs::OpenOptions::new().create(true).append(true).open(path).and_then(|mut f| f.write_all(&bytes))
        }
        Io::Rewrite(bytes, ack) => {
            let written = store::write_atomic(path, &bytes, false);
            if let Some(ack) = ack {
                ack(written.is_ok());
            }
            written
        }
        Io::Flush(answer) => {
            answer.send(!behind.load(Ordering::Relaxed));
            Ok(())
        }
    };
    match result {
        Ok(()) if rewrite => behind.store(false, Ordering::Relaxed),
        Ok(()) => {}
        Err(e) => {
            failed.store(true, Ordering::Relaxed);
            behind.store(true, Ordering::Relaxed);
            log!("cannot write {}: {e}", path.display());
        }
    }
}

// ---------------------------------------------------------------- history

/// A row of the history list.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Entry {
    pub u: String,
    pub t: String,
    pub ts: u64,
}

type Waker = Box<dyn Fn() + Send>;

#[derive(Default)]
pub struct History {
    /// None: kept in memory only (no data folder).
    path: Option<PathBuf>,
    /// The file thread; None before `preload`, or if no thread could start
    /// (then file work happens inline).
    tx: Option<mpsc::Sender<Io>>,
    loading: Option<mpsc::Receiver<Loaded>>,
    /// Called (on the file thread) once the load is ready to `poll`.
    waker: Option<Waker>,
    started: bool,
    loaded: bool,
    /// Set by `merge`, taken by `take_merged`.
    merged: bool,
    /// Bumped by every delete and clear.
    generation: u64,
    /// `generation` when the load started.
    load_generation: u64,
    /// `generation` of the last clear.
    cleared: Option<u64>,
    /// Addresses deleted before the load was merged, with their generation.
    deleted: Vec<(u64, String)>,
    /// Visits from this time on were cleared before the load was merged.
    cleared_since: Option<u64>,
    /// Addresses the user deleted in this run, which `import` must not bring
    /// back.
    gone: HashSet<String>,
    /// The earliest time the user cleared from in this run (`clear_since`):
    /// `import` brings nothing from then on.
    gone_since: Option<u64>,
    /// The last look at the file could not read it: it may hold visits this
    /// run does not know of. Nothing is written until a later look can
    /// (`loaded` stays false), except by a clear of everything.
    unread: bool,
    /// A write failed: the next one rewrites the whole file.
    write_failed: Arc<AtomicBool>,
    /// The file may not hold what it was last given (`run_io`).
    behind: Arc<AtomicBool>,
    /// Asked by `on_written` while a clear or delete waits for the load.
    awaiting: Vec<Answer>,
    /// Oldest first; `visits[pending..]` are not in the file yet.
    visits: Vec<Visit>,
    pending: usize,
    index: Index,
    /// The address last recorded and when it was last seen (repeats
    /// included): where the repeat window runs from.
    chain: Option<(String, u64)>,
    /// Bytes in the file (as far as this run wrote or read).
    file_bytes: u64,
    /// When the buffered visits are due to be appended.
    pub due: Option<Instant>,
    /// Lines skipped by the last load.
    pub skipped: usize,
}

impl History {
    /// History kept in `dir` (nothing is read until `preload`).
    pub fn new(dir: Option<&Path>) -> Self {
        Self { path: dir.map(|d| d.join(FILE)), ..Self::default() }
    }

    /// Called from the file thread once the load can be `poll`ed (set it
    /// before `preload`).
    pub fn on_loaded(&mut self, waker: impl Fn() + Send + 'static) {
        self.waker = Some(Box::new(waker));
    }

    #[cfg(feature = "selftest")]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Whether the file has been read (or there is none).
    #[cfg(test)]
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// Asks again for a file that could not be read (nothing if a look is
    /// under way). `load_generation` stays: what was deleted since the first
    /// look has to come out of this one too.
    fn retry_load(&mut self) {
        if !self.unread || self.loaded || self.loading.is_some() {
            return;
        }
        let Some(path) = &self.path else { return };
        let Some(tx) = &self.tx else {
            let loaded = load(path, now_secs());
            self.merge(loaded);
            return;
        };
        let (loaded_tx, loaded_rx) = mpsc::channel();
        // A dead file thread leaves it unread.
        if tx.send(Io::Load(loaded_tx)).is_ok() {
            self.loading = Some(loaded_rx);
        }
    }

    /// Starts loading the file in the background (once).
    pub fn preload(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        self.load_generation = self.generation;
        let Some(path) = self.path.clone() else {
            self.loaded = true;
            return;
        };
        let (loaded_tx, loaded_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel::<Io>();
        let thread_path = path.clone();
        let waker = self.waker.take();
        let failed = self.write_failed.clone();
        let behind = self.behind.clone();
        let spawned = std::thread::Builder::new().name("xb-history".into()).spawn(move || {
            let _ = loaded_tx.send(load(&thread_path, now_secs()));
            if let Some(wake) = &waker {
                wake();
            }
            while let Ok(io) = rx.recv() {
                let load = matches!(io, Io::Load(_));
                run_io(&thread_path, io, &failed, &behind);
                if let (true, Some(wake)) = (load, &waker) {
                    wake();
                }
            }
        });
        match spawned {
            Ok(_) => {
                self.tx = Some(tx);
                self.loading = Some(loaded_rx);
            }
            Err(e) => {
                log!("no history thread ({e}); working inline");
                let loaded = load(&path, now_secs());
                self.merge(loaded);
            }
        }
    }

    /// Takes the loaded file if it is ready (never waits).
    pub fn poll(&mut self) {
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(loaded) => {
                    self.loading = None;
                    self.merge(loaded);
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    // The thread died loading: what the file holds is not known.
                    self.loading = None;
                    self.merge(Loaded::unread("the file thread stopped".into()));
                }
            }
        }
    }

    /// True once after the load was merged (the list or suggestions shown
    /// meanwhile are out of date).
    pub fn take_merged(&mut self) -> bool {
        std::mem::take(&mut self.merged)
    }

    /// Waits at most `timeout` for the load (the exit flush, and tests).
    pub fn wait_loaded(&mut self, timeout: Duration) -> bool {
        self.preload();
        self.retry_load();
        if let Some(rx) = &self.loading {
            match rx.recv_timeout(timeout) {
                Ok(loaded) => {
                    self.loading = None;
                    self.merge(loaded);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.loading = None;
                    self.merge(Loaded::unread("the file thread stopped".into()));
                }
            }
        }
        self.loaded
    }

    /// Puts the file's visits before the ones this run recorded meanwhile,
    /// minus what was cleared or deleted since the first look at it. A file
    /// that could not be read is asked for again later.
    fn merge(&mut self, loaded: Loaded) {
        let since = self.load_generation;
        let cleared = self.cleared.is_some_and(|g| g > since);
        if let (Some(why), false) = (&loaded.unread, cleared) {
            // Said once, not at every look.
            if !std::mem::replace(&mut self.unread, true) {
                log!("cannot read {FILE}, asking again every {} s: {why}", RETRY_LOAD.as_secs());
            }
            self.due = Some(Instant::now() + RETRY_LOAD);
            // The file still has what was cleared: no.
            self.awaiting.clear();
            return;
        }
        self.loaded = true;
        self.merged = true;
        self.skipped = loaded.skipped;
        let cleared_since = self.cleared_since.take();
        if cleared {
            // Cleared meanwhile: that rewrite already replaced the file
            // (queued behind the load); the old visits stay gone.
            self.deleted.clear();
            self.answer_awaiting();
            return;
        }
        if std::mem::take(&mut self.unread) {
            log!("{FILE} can be read now");
            // What waited for the file can be written soon.
            self.due = Some(Instant::now() + FLUSH_EVERY);
        }
        let deleted: Vec<String> = self.deleted.drain(..).filter(|(g, _)| *g > since).map(|(_, u)| u).collect();
        let mut old = loaded.visits;
        let before = old.len();
        if !deleted.is_empty() {
            old.retain(|v| !deleted.contains(&v.u));
        }
        if let Some(start) = cleared_since {
            old.retain(|v| v.ts < start);
        }
        let removed = old.len() < before;
        let buffered = std::mem::replace(&mut self.visits, old);
        self.pending = self.visits.len();
        self.file_bytes = loaded.bytes;
        self.visits.extend(buffered);
        self.index = Index::build(&self.visits);
        if removed {
            // The file still has the deleted visits.
            self.rewrite();
        }
        self.answer_awaiting();
    }

    /// Asks the file for the answers that waited for the load, behind
    /// whatever the merge wrote.
    fn answer_awaiting(&mut self) {
        for answer in std::mem::take(&mut self.awaiting) {
            self.send(Io::Flush(answer));
        }
    }

    /// Gives `answer`, without waiting, whether what the file was to hold so
    /// far (a clear included) is on disk.
    pub fn on_written(&mut self, answer: Answer) {
        self.poll();
        if !self.loaded && (self.cleared_since.is_some() || !self.deleted.is_empty()) {
            // Nothing is written for these until the load is merged. A file
            // that cannot be read keeps them: the answer, dropped, says no.
            if !self.unread {
                self.awaiting.push(answer);
            }
            return;
        }
        self.send(Io::Flush(answer));
    }

    fn send(&self, io: Io) {
        let io = match &self.tx {
            Some(tx) => match tx.send(io) {
                Ok(()) => return,
                Err(mpsc::SendError(io)) => io,
            },
            None => io,
        };
        if let Some(path) = &self.path {
            run_io(path, io, &self.write_failed, &self.behind);
            return;
        }
        match io {
            Io::Flush(answer) => answer.send(true),
            Io::Rewrite(_, Some(ack)) => ack(false),
            Io::Rewrite(_, None) | Io::Load(_) | Io::Append(_) => {}
        }
    }

    fn push(&mut self, v: Visit) {
        self.index.add(&v);
        self.visits.push(v);
        self.due.get_or_insert_with(|| Instant::now() + FLUSH_EVERY);
    }

    /// Records a finished visit (ignored unless it is a web address). Only
    /// visits the user started (`user`) count toward frequency; the others
    /// refresh the time and title.
    pub fn record(&mut self, url: &str, title: &str, user: bool) {
        self.record_at(url, title, user, now_secs());
    }

    /// A visit the user made at `ts`.
    #[cfg(feature = "selftest")]
    pub fn record_dated(&mut self, url: &str, title: &str, ts: u64) {
        self.record_at(url, title, true, ts);
    }

    fn record_at(&mut self, url: &str, title: &str, user: bool, now: u64) {
        let k = if user { VISIT_USER } else { VISIT_AUTO };
        let Some(v) = clean(Visit { u: url.to_string(), t: title.to_string(), ts: now, k }, now) else { return };
        // Twenty clicks down a table of contents are one visit, not twenty
        // (unless the earlier one did not count and this one does). The
        // window runs from the latest repeat, so a chain of them is one.
        let seen = |last: &Visit| match &self.chain {
            Some((u, ts)) if *u == last.u => last.ts.max(*ts),
            _ => last.ts,
        };
        let repeat = self.visits.iter().rev().find(|x| x.k != VISIT_TITLE).is_some_and(|last| {
            last.u == v.u && now.saturating_sub(seen(last)) < REPEAT_WINDOW && (k != VISIT_USER || last.k == VISIT_USER)
        });
        self.chain = Some((v.u.clone(), now));
        if repeat {
            // Still the newest visit to it: the list shows when it was last seen.
            if let Some(&i) = self.index.map.get(&v.u) {
                let page = &mut self.index.pages[i];
                page.last = page.last.max(now);
            }
            self.retitle(&v.u, &v.t);
            return;
        }
        self.push(v);
    }

    /// A page's title arrived (or changed) after its visit was recorded.
    pub fn retitle(&mut self, url: &str, title: &str) {
        let title = clean_title(title);
        let url = normalize(url);
        if title.is_empty() {
            return;
        }
        let Some(&i) = self.index.map.get(&url) else { return };
        let page = &mut self.index.pages[i];
        if page.title == title {
            return;
        }
        page.tkey = search_fold(&title);
        page.title.clone_from(&title);
        let last = page.last;
        // The newest buffered line for this address takes the title...
        if let Some(v) = self.visits[self.pending..].iter_mut().rev().find(|v| v.u == url) {
            v.t = title;
            return;
        }
        // ...else (already written) a title line, shortly after the visit.
        if now_secs().saturating_sub(last) <= RETITLE_WINDOW {
            self.push(Visit { u: url, t: title, ts: last, k: VISIT_TITLE });
        }
    }

    pub fn flush_if_due(&mut self, now: Instant) {
        self.poll();
        if self.due.is_some_and(|due| due <= now) {
            self.write_pending();
        }
    }

    /// Appends the buffered visits (or compacts, past the cap; or rewrites
    /// the whole file after a failed write).
    fn write_pending(&mut self) {
        if !self.loaded {
            // Never append before the file was checked (a torn last line).
            self.preload();
            self.retry_load();
            if !self.loaded {
                self.due = Some(Instant::now() + if self.unread { RETRY_LOAD } else { FLUSH_EVERY });
            }
            return;
        }
        self.due = None;
        if self.write_failed.swap(false, Ordering::Relaxed) {
            if self.visits.len() > MAX_ENTRIES {
                self.visits = compact(&self.visits, COMPACT_TO, COMPACT_BYTES);
                self.index = Index::build(&self.visits);
            }
            self.rewrite();
            return;
        }
        if self.pending >= self.visits.len() {
            return;
        }
        let bytes = encode(&self.visits[self.pending..]);
        if self.visits.len() > MAX_ENTRIES || self.file_bytes + bytes.len() as u64 > MAX_FILE_BYTES {
            self.visits = compact(&self.visits, COMPACT_TO, COMPACT_BYTES);
            self.index = Index::build(&self.visits);
            self.rewrite();
            return;
        }
        self.file_bytes += bytes.len() as u64;
        self.pending = self.visits.len();
        self.send(Io::Append(bytes));
    }

    /// Writes every visit to the file, replacing it atomically.
    fn rewrite(&mut self) {
        self.rewrite_then(None);
    }

    fn rewrite_then(&mut self, ack: Option<Ack>) {
        let bytes = encode(&self.visits);
        self.file_bytes = bytes.len() as u64;
        self.pending = self.visits.len();
        self.due = None;
        self.send(Io::Rewrite(bytes, ack));
    }

    /// Adds visits brought over from another browser (`import`) and says how
    /// that went. Only addresses history does not have are taken, so doing it
    /// twice adds nothing; the newest first, as many as fit beside what is
    /// there without pushing any of it out. They are put in by their time.
    /// What the user deleted or cleared in this run is not brought back, and
    /// after a clear of everything nothing is. `Err` gives them back: the file
    /// is not read yet, so what it holds is not known. Else `written` is told
    /// whether the file holds what was added (at once when nothing was).
    pub fn import(
        &mut self,
        mut visits: Vec<Visit>,
        written: impl FnOnce(bool) + Send + 'static,
    ) -> Result<Imported, Vec<Visit>> {
        self.poll();
        if !self.loaded {
            return Err(visits);
        }
        if self.cleared.is_some() {
            written(true);
            return Ok(Imported::Cleared);
        }
        let now = now_secs();
        let room = COMPACT_TO.saturating_sub(self.visits.len());
        let unwritten = encode(&self.visits[self.pending..]).len();
        let mut bytes = COMPACT_BYTES.saturating_sub(unwritten.saturating_add(self.file_bytes as usize));
        let mut seen = HashSet::new();
        let mut new = Vec::new();
        let mut full = false;
        visits.sort_by_key(|v| std::cmp::Reverse(v.ts));
        for v in visits {
            let Some(v) = clean(v, now) else { continue };
            if self.gone.contains(&v.u) || self.gone_since.is_some_and(|since| v.ts >= since) {
                continue;
            }
            if self.index.map.contains_key(&v.u) || !seen.insert(v.u.clone()) {
                continue;
            }
            let len = line(&v).len();
            if new.len() >= room || len > bytes {
                full = true;
                break;
            }
            bytes -= len;
            new.push(v);
        }
        let added = new.len();
        if added == 0 {
            written(true);
            return Ok(if full { Imported::Full } else { Imported::Added(0) });
        }
        new.reverse(); // oldest first, as `visits` is
        let mut new = new.into_iter().peekable();
        let mut merged = Vec::with_capacity(self.visits.len() + added);
        for old in std::mem::take(&mut self.visits) {
            while let Some(v) = new.next_if(|v| v.ts < old.ts) {
                merged.push(v);
            }
            merged.push(old);
        }
        merged.extend(new);
        self.visits = merged;
        self.index = Index::build(&self.visits);
        // Lists and suggestions that are open lack them.
        self.merged = true;
        self.rewrite_then(Some(Box::new(written)));
        Ok(Imported::Added(added))
    }

    /// Forgets that this run cleared everything: an earlier suite's clear must
    /// not decide what the self-test's import steps find.
    #[cfg(feature = "selftest")]
    pub fn forget_clear(&mut self) {
        self.cleared = None;
        self.gone.clear();
        self.gone_since = None;
    }

    /// Whether the last look at the file could not read it.
    pub fn is_unreadable(&self) -> bool {
        self.unread && !self.loaded
    }

    /// Writes what is buffered and waits (at most `timeout`, the load
    /// included) until it is on disk. False on timeout, if the file cannot be
    /// read, or if a write failed and no rewrite has replaced the file since.
    /// With nothing to write it never starts (or waits for) the load.
    pub fn flush_now(&mut self, timeout: Duration) -> bool {
        let start = Instant::now();
        self.poll();
        if !self.loaded {
            let unwritten =
                self.pending < self.visits.len() || !self.deleted.is_empty() || self.cleared_since.is_some();
            if unwritten {
                if !self.wait_loaded(timeout) {
                    return false;
                }
            } else if self.cleared.is_none() {
                // Nothing recorded, deleted or cleared: nothing to write.
                return true;
            }
            // Else only the clear's rewrite is queued (behind the load).
        }
        if self.loaded {
            self.write_pending();
        }
        let (done_tx, done_rx) = mpsc::channel();
        self.send(Io::Flush(Answer::new(move |ok| {
            // The waiter may have given up.
            let _ = done_tx.send(ok);
        })));
        done_rx.recv_timeout(timeout.saturating_sub(start.elapsed())) == Ok(true)
    }

    /// Removes every visit to `url` (never waits for the load: the file's
    /// visits to it are dropped when it is merged). False if it is not in
    /// what is known so far.
    pub fn delete_url(&mut self, url: &str) -> bool {
        let url = normalize(url);
        self.preload();
        self.generation += 1;
        self.gone.insert(url.clone());
        // The rows, not the index: a title line whose visit was compacted away
        // is not in the index, and dropping it moves `pending` too.
        let known = self.visits.iter().any(|v| v.u == url);
        // Before the load nothing was written yet (`pending` is 0).
        self.visits.retain(|v| v.u != url);
        if !self.loaded {
            self.index = Index::build(&self.visits);
            self.deleted.push((self.generation, url));
            return true;
        }
        if !known {
            return false;
        }
        self.index = Index::build(&self.visits);
        self.rewrite();
        true
    }

    /// Removes all history (never waits for the load: the empty file is
    /// written behind it, and what it brings is dropped).
    pub fn clear(&mut self) {
        self.preload();
        self.generation += 1;
        self.cleared = Some(self.generation);
        self.deleted.clear();
        self.cleared_since = None;
        // The whole file is replaced, whatever it held.
        if std::mem::take(&mut self.unread) && self.loading.is_none() {
            self.loaded = true;
        }
        self.visits.clear();
        self.index = Index::default();
        self.rewrite();
    }

    /// Removes the visits from `start` (seconds since the epoch) on. Never
    /// waits for the load: the file's visits from then on are dropped when it
    /// is merged. False if the file could not be read so far: what it has of
    /// that time goes once it can be, if that is before the app quits. A visit
    /// the file dates in the future counts as made when the file was read
    /// (`clean`).
    pub fn clear_since(&mut self, start: u64) -> bool {
        self.preload();
        self.generation += 1;
        self.gone_since = Some(self.gone_since.map_or(start, |since| since.min(start)));
        // The page last seen may be recorded again at once.
        self.chain = None;
        let before = self.visits.len();
        self.visits.retain(|v| v.ts < start);
        let removed = self.visits.len() < before;
        // Also when no visit went: a repeat and a new title change only the
        // index (`record_at`, `retitle`), and may be of the cleared time.
        self.index = Index::build(&self.visits);
        if !self.loaded {
            // Nothing was written yet (`pending` is 0).
            self.cleared_since = Some(self.cleared_since.map_or(start, |s| s.min(start)));
            return !self.unread;
        }
        if self.write_failed.swap(false, Ordering::Relaxed) || removed {
            // After a failed write the file may still have what an earlier
            // clear took.
            self.rewrite();
        }
        true
    }

    /// Visits kept (buffered ones included).
    #[cfg(test)]
    pub fn visit_count(&self) -> usize {
        self.visits.len()
    }

    /// Addresses kept.
    #[cfg(any(test, feature = "selftest"))]
    pub fn pages(&self) -> usize {
        self.index.pages.len()
    }

    /// Suggestions for typed text, best first, from what is loaded so far.
    #[cfg(test)]
    pub fn suggest(&self, text: &str) -> Vec<Suggestion> {
        rank(text, &[&self.index], now_secs(), SUGGESTIONS)
    }

    /// The most visited sites, for the new tab page: the addresses the user
    /// went to most often (then most recently), one per site (`group_of`:
    /// the registrable domain, so its subdomains share a tile), best first.
    /// A site keeps its place by its most visited address, but its tile opens
    /// the site's own host (`youtube.com` or `www.youtube.com`) when that was
    /// visited at all, so a tile never opens a sign-in subdomain; otherwise
    /// the most visited address.
    pub fn top_sites(&self, limit: usize) -> Vec<Suggestion> {
        let mut pages: Vec<&Page> =
            self.index.pages.iter().filter(|p| p.url.starts_with("https://") || p.url.starts_with("http://")).collect();
        pages.sort_by(|a, b| b.count.cmp(&a.count).then(b.last.cmp(&a.last)));
        // Per tile: its site, whether its address is the site's own host.
        let mut sites: Vec<(String, bool)> = Vec::new();
        let mut out: Vec<Suggestion> = Vec::new();
        for p in pages {
            if out.len() >= limit && sites.iter().all(|(_, own)| *own) {
                break;
            }
            let site = group_of(&p.url);
            let own = site_of(&p.url).eq_ignore_ascii_case(&site);
            match sites.iter().position(|(s, _)| *s == site) {
                None if out.len() < limit => {
                    sites.push((site, own));
                    out.push(Suggestion { u: p.url.clone(), t: p.title.clone() });
                }
                Some(i) if own && !sites[i].1 => {
                    sites[i].1 = true;
                    out[i] = Suggestion { u: p.url.clone(), t: p.title.clone() };
                }
                _ => {}
            }
        }
        out
    }

    /// `suggest` with one more source (the bookmarks) ranked alongside.
    pub fn suggest_with(&self, text: &str, extra: &dyn SuggestSource) -> Vec<Suggestion> {
        rank(text, &[&self.index, extra], now_secs(), SUGGESTIONS)
    }

    /// The history list: one row per address, newest first, those matching
    /// `filter` (all when empty), at most `LIST_MAX`; and how many matched.
    /// From what is loaded so far.
    pub fn list(&self, filter: &str) -> (Vec<Entry>, usize) {
        let q = url_key(filter.trim());
        let mut rows: Vec<&Page> =
            self.index.pages.iter().filter(|p| q.is_empty() || p.key.contains(&q) || p.tkey.contains(&q)).collect();
        let total = rows.len();
        rows.sort_unstable_by(|a, b| b.last.cmp(&a.last).then_with(|| a.url.cmp(&b.url)));
        rows.truncate(LIST_MAX);
        (rows.into_iter().map(|p| Entry { u: p.url.clone(), t: p.title.clone(), ts: p.last }).collect(), total)
    }

    /// The file as a fresh run would load it (after `flush_now`).
    #[cfg(any(test, feature = "selftest"))]
    pub fn reload(&self) -> Vec<Visit> {
        self.path.as_deref().map(|p| load(p, now_secs()).visits).unwrap_or_default()
    }
}

/// Loads `path` the way startup does: the visits kept and the lines skipped.
#[cfg(any(test, feature = "selftest"))]
pub fn load_file(path: &Path) -> (Vec<Visit>, usize) {
    let loaded = load(path, now_secs());
    (loaded.visits, loaded.skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::temp_dir;

    fn visit(u: &str, t: &str, ts: u64) -> Visit {
        Visit { u: u.into(), t: t.into(), ts, k: VISIT_USER }
    }

    fn urls(s: &[Suggestion]) -> Vec<&str> {
        s.iter().map(|s| s.u.as_str()).collect()
    }

    #[test]
    fn top_sites_are_the_most_visited_one_per_site() {
        let link = |u: &str, ts| Visit { u: u.into(), t: String::new(), ts, k: VISIT_AUTO };
        let h = History {
            index: Index::build(&[
                visit("https://a.com/", "A", 10),
                visit("https://www.a.com/x", "A x", 11),
                visit("https://www.a.com/x", "A x", 12),
                visit("https://b.org/", "B", 20),
                visit("https://b.org/", "B", 21),
                visit("https://b.org/", "B", 22),
                visit("http://c.net:8080/", "C", 30),
                link("https://d.dev/", 40),
                visit("https://e.io/", "E", 5),
            ]),
            ..History::default()
        };
        // Most user visits first, then the latest; www.a.com is a.com.
        assert_eq!(
            urls(&h.top_sites(10)),
            ["https://b.org/", "https://www.a.com/x", "http://c.net:8080/", "https://e.io/", "https://d.dev/"]
        );
        assert_eq!(urls(&h.top_sites(2)), ["https://b.org/", "https://www.a.com/x"]);
        assert!(h.top_sites(0).is_empty());
        assert_eq!(site_of("https://user@www.x.com:8443/a?b#c"), "x.com:8443");
    }

    #[test]
    fn subdomains_of_one_site_share_a_tile() {
        let h = History {
            index: Index::build(&[
                visit("https://www.youtube.com/watch?v=1", "YouTube", 10),
                visit("https://www.youtube.com/watch?v=1", "YouTube", 11),
                visit("https://accounts.youtube.com/signin", "YouTube", 12),
                visit("https://m.youtube.com/", "YouTube", 13),
                visit("https://shop.example.co.uk/", "Shop", 20),
                visit("https://www.example.co.uk/", "Example", 21),
                visit("https://other.co.uk/", "Other", 22),
                visit("https://alice.github.io/", "Alice", 30),
                visit("https://bob.github.io/", "Bob", 31),
                visit("http://localhost:3000/", "Dev", 40),
                visit("http://localhost:8080/", "Dev 2", 41),
                visit("http://192.168.1.2/", "Router", 50),
                visit("http://192.168.1.3/", "Printer", 51),
            ]),
            ..History::default()
        };
        // The most visited address of a site is its tile.
        assert_eq!(
            urls(&h.top_sites(20)),
            [
                "https://www.youtube.com/watch?v=1",
                "http://192.168.1.3/",
                "http://192.168.1.2/",
                "http://localhost:8080/",
                "http://localhost:3000/",
                "https://bob.github.io/",
                "https://alice.github.io/",
                "https://other.co.uk/",
                "https://www.example.co.uk/",
            ]
        );
    }

    #[test]
    fn group_of_is_the_registrable_domain() {
        for (url, want) in [
            ("https://www.youtube.com/", "youtube.com"),
            ("https://accounts.youtube.com/a?b#c", "youtube.com"),
            ("https://a.b.c.example.org:8443/", "example.org:8443"),
            ("https://user@Mail.Example.COM/", "example.com"),
            ("https://example.com./", "example.com"),
            ("https://example.com/", "example.com"),
            ("https://x.example.co.uk/", "example.co.uk"),
            ("https://example.co.uk/", "example.co.uk"),
            ("https://co.uk/", "co.uk"),
            ("https://a.b.sirket.com.tr/", "sirket.com.tr"),
            ("https://sirket.com.tr/", "sirket.com.tr"),
            ("https://x.y.alice.github.io/", "alice.github.io"),
            ("https://github.io/", "github.io"),
            ("https://evilgithub.io/", "evilgithub.io"),
            ("http://localhost:3000/", "localhost:3000"),
            ("http://127.0.0.1:8080/", "127.0.0.1:8080"),
            ("http://10.0.0.1/", "10.0.0.1"),
            ("http://[::1]:8080/", "[::1]:8080"),
            ("http://intranet/", "intranet"),
            ("", ""),
        ] {
            assert_eq!(group_of(url), want, "{url}");
        }
    }

    #[test]
    fn group_of_keeps_odd_hosts_whole() {
        for (url, want) in [
            ("http://[::1]/", "[::1]"),
            ("http://[::1]:8080/x", "[::1]:8080"),
            ("https://example.com:/", "example.com"),
            ("https://example.com.:443/", "example.com:443"),
            ("https://a.b.example.com:x/", "a.b.example.com:x"),
            ("https://a..example.com/", "a..example.com"),
            ("https://.example.com/", ".example.com"),
            ("http://0x7f.0.0.1/", "0x7f.0.0.1"),
            ("http://a.1.2.3.4/", "a.1.2.3.4"),
            ("http://1.2.3.4:80/", "1.2.3.4:80"),
            ("https://a.b.c.4x/", "a.b.c.4x"),
            ("https://a.b.c.example.com/", "example.com"),
        ] {
            assert_eq!(group_of(url), want, "{url}");
        }
    }

    #[test]
    fn group_of_does_not_merge_owners_under_a_suffix() {
        for (url, want) in [
            // Punycode names are ordinary labels.
            ("https://www.xn--e1afmkfd.xn--p1ai/", "xn--e1afmkfd.xn--p1ai"),
            ("https://a.b.xn--e1afmkfd.xn--p1ai/", "xn--e1afmkfd.xn--p1ai"),
            ("https://mail.xn--bcher-kva.de/", "xn--bcher-kva.de"),
            // A short label under a country code is part of the suffix, listed or not.
            ("https://alice.me.uk/", "alice.me.uk"),
            ("https://x.alice.me.uk/", "alice.me.uk"),
            ("https://a.b.tv.tr/", "b.tv.tr"),
            ("https://x.y.ed.jp/", "y.ed.jp"),
            ("https://x.nhs.uk/", "x.nhs.uk"),
            ("https://x.y.police.uk/", "y.police.uk"),
            ("https://shop.example.de/", "example.de"),
            // Hosting suffixes, listed.
            ("https://x.a.myshopify.com/", "a.myshopify.com"),
            ("https://b.myshopify.com/", "b.myshopify.com"),
            ("https://a.s3.amazonaws.com/", "a.s3.amazonaws.com"),
            ("https://b.s3.eu-west-1.amazonaws.com/", "b.s3.eu-west-1.amazonaws.com"),
            ("https://x.a.blogspot.com/", "a.blogspot.com"),
            ("https://a.blogspot.com.tr/", "a.blogspot.com.tr"),
            ("https://x.a.blogspot.com.tr/", "a.blogspot.com.tr"),
            ("https://a.blogspot.de/", "a.blogspot.de"),
            ("https://blogspot.com.tr/", "blogspot.com.tr"),
            ("https://x.a.readthedocs.io/", "a.readthedocs.io"),
        ] {
            assert_eq!(group_of(url), want, "{url}");
        }
        assert_ne!(group_of("https://a.me.uk/"), group_of("https://b.me.uk/"));
        assert_ne!(group_of("https://a.blogspot.com.tr/"), group_of("https://b.blogspot.com.tr/"));
    }

    #[test]
    fn group_of_keeps_more_tenants_and_registries_apart() {
        for (url, want) in [
            ("https://x.acme.atlassian.net/", "acme.atlassian.net"),
            ("https://acme.sharepoint.com/", "acme.sharepoint.com"),
            ("https://x.acme.zendesk.com/", "acme.zendesk.com"),
            ("https://x.band.bandcamp.com/", "band.bandcamp.com"),
            ("https://x.news.substack.com/", "news.substack.com"),
            ("https://x.page.notion.site/", "page.notion.site"),
            ("https://x.me.carrd.co/", "me.carrd.co"),
            ("https://x.wiki.fandom.com/", "wiki.fandom.com"),
            ("https://x.user-app.hf.space/", "user-app.hf.space"),
            ("https://x.app.streamlit.app/", "app.streamlit.app"),
            ("https://x.abc.github.dev/", "abc.github.dev"),
            ("https://x.p.pages.dev/", "p.pages.dev"),
            ("https://x.p.workers.dev/", "p.workers.dev"),
            ("https://x.p.web.app/", "p.web.app"),
            ("https://x.p.firebaseapp.com/", "p.firebaseapp.com"),
            ("https://x.p.onrender.com/", "p.onrender.com"),
            ("https://x.p.fly.dev/", "p.fly.dev"),
            ("https://x.p.cloudfront.net/", "p.cloudfront.net"),
            ("https://x.p.azurewebsites.net/", "p.azurewebsites.net"),
            // Names under windows.net have no fixed depth: they stay whole.
            ("https://acct.blob.core.windows.net/", "acct.blob.core.windows.net"),
            ("https://acct.core.windows.net/", "acct.core.windows.net"),
            ("https://a.b.blog.br/", "b.blog.br"),
            ("https://a.b.geek.nz/", "b.geek.nz"),
        ] {
            assert_eq!(group_of(url), want, "{url}");
        }
    }

    #[test]
    fn group_of_merges_an_unlisted_suffix_as_documented() {
        // The documented limit: a hosting suffix that is not on the list, and
        // a registry label of four or more characters that is not either, are
        // taken for an ordinary site and merge their owners.
        assert_eq!(group_of("https://alice.unlisted-host.com/"), "unlisted-host.com");
        assert_eq!(group_of("https://bob.unlisted-host.com/"), "unlisted-host.com");
        assert_eq!(group_of("https://a.b.nonesuch.uk/"), "nonesuch.uk");
        assert_eq!(group_of("https://c.d.nonesuch.uk/"), "nonesuch.uk");
    }

    #[test]
    fn a_tile_opens_the_sites_own_host_when_it_was_visited() {
        let h = History {
            index: Index::build(&[
                visit("https://accounts.youtube.com/signin", "Sign in", 10),
                visit("https://accounts.youtube.com/signin", "Sign in", 11),
                visit("https://accounts.youtube.com/signin", "Sign in", 12),
                visit("https://youtube.com/", "YouTube", 13),
                visit("https://m.youtube.com/", "YouTube m", 14),
                visit("https://shop.example.co.uk/", "Shop", 20),
                visit("https://shop.example.co.uk/", "Shop", 21),
                visit("https://b.org/", "B", 30),
                visit("https://b.org/", "B", 31),
                visit("https://sub.d.com/", "Sub", 40),
                visit("https://sub.d.com/", "Sub", 41),
                visit("https://sub.d.com/", "Sub", 42),
                visit("https://sub.d.com/", "Sub", 43),
                visit("https://sub.d.com/", "Sub", 44),
                visit("https://www.d.com/", "D", 50),
                visit("https://www.d.com/", "D", 51),
                visit("https://d.com/", "D bare", 52),
            ]),
            ..History::default()
        };
        // Sites keep their place by their best address; the tile is the most
        // visited of the site's own host (www.d.com), else the best address.
        assert_eq!(
            urls(&h.top_sites(10)),
            ["https://www.d.com/", "https://youtube.com/", "https://b.org/", "https://shop.example.co.uk/"]
        );
        // The own host is found even after the list is full.
        assert_eq!(urls(&h.top_sites(2)), ["https://www.d.com/", "https://youtube.com/"]);
        assert_eq!(h.top_sites(2)[1].t, "YouTube");
    }

    #[test]
    fn imported_visits_fill_in_by_time_and_only_once() {
        let (dir, mut h) = loading("import", &[visit("https://have.example/", "Mine", 1_000)]);
        assert!(h.wait_loaded(Duration::from_secs(5)));
        let new = vec![
            visit("https://new.example/", "Newest", 2_000),
            visit("https://have.example/", "Theirs", 3_000),
            visit("https://old.example/#part", "Oldest", 500),
            visit("https://old.example/", "The same again", 400),
            visit("file:///C:/secret", "Not a web page", 600),
        ];
        assert_eq!(h.import(new.clone(), |_| {}), Ok(Imported::Added(2)));
        let (list, total) = h.list("");
        assert_eq!(total, 3);
        let got: Vec<_> = list.iter().map(|e| (e.u.as_str(), e.t.as_str())).collect();
        assert_eq!(
            got,
            [("https://new.example/", "Newest"), ("https://have.example/", "Mine"), ("https://old.example/", "Oldest")],
            "newest first; what was there is left alone"
        );
        assert_eq!(h.import(new, |_| {}), Ok(Imported::Added(0)), "twice adds nothing");
        assert!(h.flush_now(Duration::from_secs(5)));
        let (kept, _) = load_file(&dir.join(FILE));
        assert_eq!(kept.iter().map(|v| v.ts).collect::<Vec<_>>(), [500, 1_000, 2_000], "in time order on disk");
        h.clear();
        assert_eq!(h.import(vec![visit("https://late.example/", "", 10)], |_| {}), Ok(Imported::Cleared));
        // The clear's rewrite is done with the folder before it goes.
        assert!(h.flush_now(Duration::from_secs(5)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_import_says_whether_it_reached_the_file() {
        let (dir, mut h) = loading("import-written", &[visit("https://have.example/", "", 1_000)]);
        assert!(h.wait_loaded(Duration::from_secs(5)));
        let ask = |h: &mut History, url: &str| {
            let (tx, rx) = mpsc::channel();
            let got = h.import(vec![visit(url, "", 500)], move |ok| {
                let _ = tx.send(ok);
            });
            (got, rx.recv_timeout(Duration::from_secs(10)))
        };
        // A folder where the temp file goes makes the write fail.
        let block = dir.join(format!("{FILE}.tmp"));
        std::fs::create_dir(&block).unwrap();
        assert_eq!(ask(&mut h, "https://lost.example/"), (Ok(Imported::Added(1)), Ok(false)));
        std::fs::remove_dir(&block).unwrap();
        assert_eq!(ask(&mut h, "https://kept.example/"), (Ok(Imported::Added(1)), Ok(true)));
        assert_eq!(ask(&mut h, "https://kept.example/"), (Ok(Imported::Added(0)), Ok(true)), "nothing to write");
        assert!(h.flush_now(Duration::from_secs(5)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_was_deleted_or_cleared_is_not_imported() {
        let (dir, mut h) = loading("import-gone", &[visit("https://have.example/", "", 100)]);
        assert!(h.wait_loaded(Duration::from_secs(5)));
        // One address deleted (whether history had it or not), then the time
        // from 5,000 on cleared, and a later clear of less.
        h.delete_url("https://deleted.example/#part");
        h.clear_since(5_000);
        h.clear_since(9_000);
        let new = vec![
            visit("https://deleted.example/", "", 200),
            visit("https://recent.example/", "", 5_000),
            visit("https://kept.example/", "", 4_999),
        ];
        assert_eq!(h.import(new, |_| {}), Ok(Imported::Added(1)));
        let (list, _) = h.list("");
        let got: Vec<_> = list.iter().map(|e| e.u.as_str()).collect();
        assert_eq!(got, ["https://kept.example/", "https://have.example/"]);
        assert!(h.flush_now(Duration::from_secs(5)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_full_history_says_it_took_nothing() {
        let have = vec![visit("https://have.example/", "", 100)];
        let index = Index::build(&have);
        let mut h =
            History { loaded: true, visits: have, index, file_bytes: COMPACT_BYTES as u64, ..History::default() };
        assert_eq!(
            h.import(vec![visit("https://have.example/", "", 1)], |_| {}),
            Ok(Imported::Added(0)),
            "nothing new"
        );
        assert_eq!(h.import(vec![visit("https://new.example/", "", 1)], |_| {}), Ok(Imported::Full));
    }

    #[test]
    fn nothing_is_imported_before_the_file_is_read() {
        let dir = std::env::temp_dir().join(format!("taser-history-import-early-{}", std::process::id()));
        let mut h = History::new(Some(&dir));
        let visits = vec![visit("https://a.example/", "", 1)];
        assert_eq!(h.import(visits.clone(), |_| {}), Err(visits), "given back to try later");
    }

    #[test]
    fn only_web_addresses_are_recorded() {
        let mut h = History::new(None);
        h.preload();
        for bad in [
            "http://xb.ui/index.html",
            "https://xb.ui/x",
            "xb://ui/index.html",
            "about:blank",
            "file:///C:/a.txt",
            "javascript:alert(1)",
            "mailto:a@b.c",
            "data:text/html,x",
            "https://a.com/\nx",
        ] {
            h.record(bad, "t", true);
        }
        h.record(&format!("https://a.com/{}", "x".repeat(9000)), "too long", true);
        assert_eq!(h.visit_count(), 0);
        h.record("https://example.com/", &format!("Ti\u{7}tle{}", "y".repeat(600)), true);
        assert_eq!(h.visit_count(), 1);
        assert_eq!(h.visits[0].t.chars().count(), MAX_TITLE);
        assert!(h.visits[0].t.starts_with("Titley"));
    }

    #[test]
    fn visits_survive_a_reload_and_retitle_applies_to_buffered_ones() {
        let dir = temp_dir("history-reload");
        let mut h = History::new(Some(&dir));
        h.preload();
        h.record("https://example.com/", "", true);
        h.retitle("https://example.com/", "Example Domain");
        h.record("https://rust-lang.org/", "Rust", true);
        assert!(h.flush_now(Duration::from_secs(5)));
        let back = h.reload();
        assert_eq!(back.len(), 2);
        assert_eq!((back[0].u.as_str(), back[0].t.as_str()), ("https://example.com/", "Example Domain"));
        // Appends add lines; a fresh History reads them all.
        h.record("https://example.com/", "Example Domain", true);
        assert!(h.flush_now(Duration::from_secs(5)));
        let mut fresh = History::new(Some(&dir));
        fresh.preload();
        assert!(fresh.wait_loaded(Duration::from_secs(5)));
        let (list, total) = fresh.list("");
        assert_eq!(total, 2);
        assert_eq!(list[0].u, "https://example.com/");
        assert_eq!(fresh.visit_count(), 3);
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert_eq!(text.lines().count(), 3);
        assert!(text.lines().all(|l| l.starts_with(r#"{"u":"#)), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_and_torn_lines_are_skipped_and_the_file_rewritten() {
        let dir = temp_dir("history-bad");
        let file = dir.join(FILE);
        let good = |u: &str| String::from_utf8(line(&visit(u, "T", 100))).unwrap();
        let content = [
            good("https://a.com/"),
            "not json\n".into(),
            "[\"https://b.com/\",\"t\",1]\n".into(),
            r#"{"u":"http://xb.ui/index.html","t":"ui","ts":1}"#.to_string() + "\n",
            r#"{"u":"javascript:x","ts":1}"#.to_string() + "\n",
            r#"{"u":"https://c.com/","ts":"soon"}"#.to_string() + "\n",
            "\n".into(),
            "\u{feff}\u{0}\n".into(),
            good("https://d.com/"),
            r#"{"u":"https://e.com/","t":"no ts"}"#.to_string() + "\n",
            r#"{"u":"https://f.com/","t":"future","ts":99999999999}"#.to_string() + "\n",
            r#"{"u":"https://g.com/","t":"unknown kind","ts":1,"k":7}"#.to_string() + "\n",
            r#"{"u":"https://torn.com/","t":"#.to_string(),
        ]
        .concat();
        std::fs::write(&file, content).unwrap();
        let (visits, skipped) = load_file(&file);
        assert_eq!(urls_of(&visits), ["https://a.com/", "https://d.com/", "https://f.com/"]);
        assert!(visits[2].ts <= now_secs(), "future time clamped");
        assert_eq!(skipped, 10);
        // Rewritten: only the good lines, each ending with a newline.
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.lines().count(), 3);
        assert!(text.ends_with('\n'));
        assert_eq!(load_file(&file).1, 0, "clean after the rewrite");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn urls_of(v: &[Visit]) -> Vec<&str> {
        v.iter().map(|v| v.u.as_str()).collect()
    }

    #[test]
    fn compaction_at_the_cap() {
        let dir = temp_dir("history-cap");
        let file = dir.join(FILE);
        let visits: Vec<Visit> =
            (0..MAX_ENTRIES + 10).map(|i| visit(&format!("https://s{}.com/{i}", i % 300), "", i as u64)).collect();
        std::fs::write(&file, encode(&visits)).unwrap();
        // At load: over the cap, compacted to the newest COMPACT_TO.
        let mut h = History::new(Some(&dir));
        h.preload();
        assert!(h.wait_loaded(Duration::from_secs(10)));
        assert_eq!(h.visit_count(), COMPACT_TO);
        assert_eq!(h.visits.last().unwrap().ts, (MAX_ENTRIES + 9) as u64);
        assert_eq!(h.visits[0].ts, (MAX_ENTRIES + 10 - COMPACT_TO) as u64);
        assert!(h.flush_now(Duration::from_secs(10)));
        assert_eq!(std::fs::read_to_string(&file).unwrap().lines().count(), COMPACT_TO);

        // At run time: past the cap, the next flush compacts too.
        for i in 0..(MAX_ENTRIES - COMPACT_TO + 1) {
            h.record(&format!("https://new.com/{i}"), "", true);
        }
        assert_eq!(h.visit_count(), MAX_ENTRIES + 1);
        assert!(h.flush_now(Duration::from_secs(10)));
        assert_eq!(h.visit_count(), COMPACT_TO);
        assert_eq!(load_file(&file).0.len(), COMPACT_TO);
        assert!(h.visits.last().unwrap().u.starts_with("https://new.com/"));

        // The byte cap holds whatever the entries' sizes.
        let big: Vec<Visit> =
            (0..3000).map(|i| visit(&format!("https://b.com/{i}/{}", "p".repeat(8000)), "", 1)).collect();
        let kept = compact(&big, COMPACT_TO, COMPACT_BYTES);
        assert!(encode(&kept).len() <= COMPACT_BYTES && kept.len() < big.len());
        assert_eq!(kept.last(), big.last());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_last_16_mib_are_read() {
        let dir = temp_dir("history-tail");
        let file = dir.join(FILE);
        let pad = visit(&format!("https://pad.com/{}", "p".repeat(8000)), "", 1);
        let n = (MAX_FILE_BYTES as usize / line(&pad).len()) + 50;
        let mut visits = vec![pad; n];
        visits.push(visit("https://last.com/", "Last", 2));
        std::fs::write(&file, encode(&visits)).unwrap();
        assert!(std::fs::metadata(&file).unwrap().len() > MAX_FILE_BYTES);
        let (back, skipped) = load_file(&file);
        assert_eq!(back.last().unwrap().u, "https://last.com/");
        assert_eq!(skipped, 1, "the line cut by the limit");
        assert!(std::fs::metadata(&file).unwrap().len() <= COMPACT_BYTES as u64 + 9000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_one_and_clear_rewrite_the_file() {
        let dir = temp_dir("history-delete");
        let mut h = History::new(Some(&dir));
        h.preload();
        h.record("https://a.com/", "A", true);
        h.record("https://b.com/", "B", true);
        h.record("https://a.com/", "A", true);
        assert!(h.flush_now(Duration::from_secs(5)));
        assert!(h.delete_url("https://a.com/"));
        assert!(!h.delete_url("https://a.com/"));
        assert!(h.flush_now(Duration::from_secs(5)));
        assert_eq!(urls_of(&h.reload()), ["https://b.com/"]);
        assert!(h.suggest("a.com").is_empty());
        h.clear();
        assert!(h.flush_now(Duration::from_secs(5)));
        assert!(h.reload().is_empty());
        assert_eq!((h.visit_count(), h.pages()), (0, 0));
        assert!(!dir.join(format!("{FILE}.tmp")).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ranking_prefers_prefix_frequency_and_recency() {
        let now = 1_000_000_000;
        let day = 86_400;
        let mut h = History::new(None);
        h.preload();
        let mut add = |u: &str, t: &str, ts: u64| h.index.add(&visit(u, t, ts));
        add("https://example.com/", "Example Domain", now - day);
        add("https://www.example.org/long/path/here", "Other", now - day);
        add("https://news.site/example", "Example news", now - day);
        add("https://site.com/about", "An exampleish page", now - day);
        add("https://rust-lang.org/", "Rust", now - 300 * day);
        for _ in 0..5 {
            add("https://rustup.rs/", "Rustup", now - day);
        }
        let s = rank("exa", &[&h.index], now, 8);
        assert_eq!(
            urls(&s),
            [
                "https://example.com/",
                "https://www.example.org/long/path/here",
                "https://news.site/example",
                "https://site.com/about"
            ]
        );
        // Scheme and www. typed or not: the same matches.
        assert_eq!(urls(&rank("https://www.exa", &[&h.index], now, 8))[0], "https://example.com/");
        // Frequent and recent beats rare and old.
        assert_eq!(urls(&rank("rust", &[&h.index], now, 8)), ["https://rustup.rs/", "https://rust-lang.org/"]);
        assert!(rank("   ", &[&h.index], now, 8).is_empty());
        assert!(rank("zzz", &[&h.index], now, 8).is_empty());
        assert_eq!(rank("e", &[&h.index], now, 2).len(), 2);
    }

    struct Fixed(Vec<(String, String)>);
    impl SuggestSource for Fixed {
        fn each<'s>(&'s self, f: &mut dyn FnMut(Candidate<'s, '_>)) {
            for (u, t) in &self.0 {
                let (key, tkey) = (url_key(u), search_fold(t));
                f(Candidate { url: u, title: t, key: &key, tkey: &tkey, last: 0, count: 0, weight: 3.0 });
            }
        }
    }

    #[test]
    fn a_second_source_is_merged_without_duplicates() {
        let now = 1_000_000_000;
        let mut h = History::new(None);
        h.preload();
        h.index.add(&visit("https://example.com/", "Example", now));
        h.index.add(&visit("https://example.net/", "Net", now));
        let marks =
            Fixed(vec![("https://example.com/".into(), "Mark".into()), ("https://exam.org/".into(), "".into())]);
        let s = rank("exam", &[&h.index, &marks], now, 8);
        assert_eq!(s.len(), 3);
        assert_eq!(s.iter().filter(|s| s.u == "https://example.com/").count(), 1);
    }

    #[test]
    fn ranking_50000_entries_is_fast() {
        let now = 1_000_000_000;
        let visits: Vec<Visit> = (0..MAX_ENTRIES)
            .map(|i| {
                visit(
                    &format!("https://site{}.example.com/path/{i}?q={}", i % 5000, i * 7),
                    &format!("Page {i} about topic{} and more words", i % 97),
                    now - (i as u64 % 1000) * 3600,
                )
            })
            .collect();
        let index = Index::build(&visits);
        assert_eq!(index.pages.len(), MAX_ENTRIES);
        let mut worst = Duration::ZERO;
        for q in ["s", "site12", "topic4", "example.com/path/4999", "nomatch", "p"] {
            let start = Instant::now();
            let s = rank(q, &[&index], now, SUGGESTIONS);
            worst = worst.max(start.elapsed());
            assert!(s.len() <= SUGGESTIONS);
        }
        println!("rank over {MAX_ENTRIES} entries: worst {:.2} ms", worst.as_secs_f64() * 1000.0);
        assert!(worst < Duration::from_millis(if cfg!(debug_assertions) { 1500 } else { 100 }), "{worst:?}");
    }
    /// A history file holding `visits`, and a History on it whose load has
    /// finished on its thread but is not merged yet.
    fn loading(name: &str, visits: &[Visit]) -> (PathBuf, History) {
        let dir = temp_dir(name);
        std::fs::write(dir.join(FILE), encode(visits)).unwrap();
        let mut h = History::new(Some(&dir));
        let (tx, rx) = mpsc::channel();
        h.on_loaded(move || {
            let _ = tx.send(());
        });
        h.preload();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!h.is_loaded(), "nothing merged before poll");
        (dir, h)
    }

    #[test]
    fn clearing_during_the_load_keeps_old_visits_gone() {
        let (dir, mut h) =
            loading("history-clear-load", &[visit("https://a.com/", "A", 1), visit("https://b.com/", "B", 2)]);
        h.record("https://before.com/", "", true);
        h.clear();
        h.record("https://c.com/", "C", true);
        assert!(h.wait_loaded(Duration::from_secs(5)));
        assert!(h.take_merged() && !h.take_merged());
        assert_eq!(urls_of(&h.visits), ["https://c.com/"]);
        assert_eq!(h.pages(), 1);
        assert!(h.flush_now(Duration::from_secs(5)));
        assert_eq!(urls_of(&h.reload()), ["https://c.com/"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clearing_a_time_range_keeps_what_is_older() {
        let dir = temp_dir("history-clear-range");
        let mut h = History::new(Some(&dir));
        h.preload();
        assert!(h.wait_loaded(Duration::from_secs(5)));
        let old = [visit("https://a.com/", "A", 100), visit("https://b.com/", "B", 200)];
        let new = [visit("https://a.com/", "A", 300), visit("https://c.com/", "C", 400)];
        h.visits = old.iter().chain(&new).cloned().collect();
        h.index = Index::build(&h.visits);
        h.rewrite();
        h.clear_since(500);
        assert_eq!(h.visit_count(), 4, "nothing that new");
        h.clear_since(300);
        assert_eq!(urls_of(&h.visits), ["https://a.com/", "https://b.com/"]);
        assert_eq!(h.pages(), 2);
        assert!(h.suggest("c.com").is_empty());
        assert!(h.flush_now(Duration::from_secs(5)));
        assert_eq!(urls_of(&h.reload()), ["https://a.com/", "https://b.com/"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_can_be_recorded_right_after_its_range_was_cleared() {
        let mut h = History::new(None);
        h.preload();
        h.record("https://a.com/", "A", true);
        h.clear_since(now_secs() - 60);
        assert_eq!(h.visit_count(), 0);
        h.record("https://a.com/", "A", true);
        assert_eq!(h.visit_count(), 1);
    }

    #[test]
    fn clearing_a_range_forgets_a_later_title_and_time() {
        let now = now_secs();
        let mut h = History::new(None);
        h.preload();
        h.record_at("https://a.com/", "Old title", true, now - 7200);
        h.pending = h.visits.len();
        // Too late for a line of its own: only the list has the new title.
        h.retitle("https://a.com/", "New title");
        assert_eq!(h.list("").0[0].t, "New title");
        h.clear_since(now - 3600);
        assert_eq!(h.list("").0[0].t, "Old title");
        assert_eq!(h.list("new title").1, 0);

        // A page that keeps reloading itself is one visit, last seen now.
        let mut h = History::new(None);
        h.preload();
        let first = now - 7200;
        let step = REPEAT_WINDOW - 1;
        let mut at = first;
        while at <= now {
            h.record_at("https://a.com/", "A", true, at);
            at += step;
        }
        assert_eq!(h.visit_count(), 1);
        assert!(h.list("").0[0].ts > now - 3600);
        h.clear_since(now - 3600);
        assert_eq!(h.list("").0[0].ts, first);
    }

    #[test]
    fn a_second_range_clear_retries_a_failed_write() {
        let (dir, mut h) = loading("history-range-retry", &[visit("https://a.com/", "A", 100)]);
        assert!(h.wait_loaded(Duration::from_secs(5)));
        // The first clear took b.com from memory, but its write failed.
        std::fs::write(h.path.as_ref().unwrap(), encode(&[visit("https://b.com/", "B", 300)])).unwrap();
        h.write_failed.store(true, Ordering::Relaxed);
        assert!(h.clear_since(200));
        assert!(h.flush_now(Duration::from_secs(5)));
        assert_eq!(urls_of(&h.reload()), ["https://a.com/"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder where the temporary file goes: every rewrite fails and the
    /// file stays as it was. Returns it, to take it away again.
    fn block_rewrites(h: &History) -> PathBuf {
        let tmp = store::sibling(h.path.as_ref().unwrap(), ".tmp");
        std::fs::create_dir(&tmp).unwrap();
        tmp
    }

    /// Asks `on_written` and gives the channel its answer comes on.
    fn ask_written(h: &mut History) -> mpsc::Receiver<bool> {
        let (tx, rx) = mpsc::channel();
        h.on_written(Answer::new(move |ok| tx.send(ok).unwrap()));
        rx
    }

    #[test]
    fn a_failed_clear_is_not_on_disk_until_a_rewrite_gets_through() {
        let (dir, mut h) = loading("history-clear-fails", &[visit("https://a.com/", "A", 100)]);
        assert!(h.wait_loaded(Duration::from_secs(5)));
        let tmp = block_rewrites(&h);
        h.clear();
        assert_eq!(ask_written(&mut h).recv_timeout(Duration::from_secs(5)), Ok(false));
        assert!(!h.flush_now(Duration::from_secs(5)));
        assert_eq!(urls_of(&h.reload()), ["https://a.com/"], "the old history is still on disk");
        std::fs::remove_dir(tmp).unwrap();
        assert!(h.flush_now(Duration::from_secs(5)));
        assert!(h.reload().is_empty());
        assert_eq!(ask_written(&mut h).recv_timeout(Duration::from_secs(5)), Ok(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_append_does_not_hide_a_failed_clear() {
        let dir = temp_dir("history-append-after-fail");
        let path = dir.join(FILE);
        std::fs::write(&path, encode(&[visit("https://a.com/", "A", 100)])).unwrap();
        let (failed, behind) = (AtomicBool::new(false), AtomicBool::new(false));
        let io = |io| run_io(&path, io, &failed, &behind);
        let written = || {
            let (tx, rx) = mpsc::channel();
            io(Io::Flush(Answer::new(move |ok| tx.send(ok).unwrap())));
            rx.recv().unwrap()
        };
        let tmp = store::sibling(&path, ".tmp");
        std::fs::create_dir(&tmp).unwrap();
        io(Io::Rewrite(Vec::new(), None));
        io(Io::Append(encode(&[visit("https://b.com/", "B", 200)])));
        assert!(!written());
        std::fs::remove_dir(&tmp).unwrap();
        io(Io::Rewrite(Vec::new(), None));
        assert!(written());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_range_clear_before_the_load_answers_after_its_rewrite() {
        let visits = [visit("https://a.com/", "A", 100), visit("https://b.com/", "B", 300)];
        for blocked in [false, true] {
            let (dir, mut h) = loading(&format!("history-clear-early-{blocked}"), &visits);
            if blocked {
                block_rewrites(&h);
            }
            h.clear_since(200);
            let answer = ask_written(&mut h);
            assert!(h.wait_loaded(Duration::from_secs(5)));
            assert_eq!(answer.recv_timeout(Duration::from_secs(5)), Ok(!blocked));
            let kept: &[&str] = if blocked { &["https://a.com/", "https://b.com/"] } else { &["https://a.com/"] };
            assert_eq!(urls_of(&h.reload()), kept);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_range_clear_of_an_unread_file_is_not_on_disk() {
        let (dir, mut h) = unread("history-unread-answer");
        h.clear_since(200);
        assert_eq!(ask_written(&mut h).recv_timeout(Duration::from_secs(5)), Ok(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A history whose first look at the file failed (a folder is in its
    /// place, which cannot be read as a file).
    fn unread(name: &str) -> (PathBuf, History) {
        let dir = temp_dir(name);
        std::fs::create_dir_all(dir.join(FILE)).unwrap();
        let mut h = History::new(Some(&dir));
        assert!(!h.wait_loaded(Duration::from_secs(5)));
        assert!(h.unread && h.due.is_some());
        (dir, h)
    }

    /// The file becomes readable, with `visits`.
    fn readable(h: &History, visits: &[Visit]) {
        let path = h.path.as_ref().unwrap();
        std::fs::remove_dir(path).unwrap();
        std::fs::write(path, encode(visits)).unwrap();
    }

    #[test]
    fn an_unread_file_is_read_later_and_never_replaced() {
        let (dir, mut h) = unread("history-unread-later");
        h.record("https://new.com/", "New", true);
        // Nothing is written while it cannot be read.
        assert!(!h.flush_now(Duration::from_secs(5)));
        assert!(!h.write_failed.load(Ordering::Relaxed));
        readable(&h, &[visit("https://old.com/", "Old", 100), visit("https://gone.com/", "Gone", 200)]);
        assert!(h.delete_url("https://gone.com/"));
        // The timer asks again.
        h.due = Some(Instant::now());
        h.flush_if_due(Instant::now());
        assert!(h.wait_loaded(Duration::from_secs(5)));
        assert!(!h.unread);
        assert!(h.flush_now(Duration::from_secs(5)));
        assert_eq!(urls_of(&h.reload()), ["https://old.com/", "https://new.com/"]);
        assert_eq!(urls_of(&h.visits), ["https://old.com/", "https://new.com/"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_range_clear_of_an_unread_file_says_so_and_is_done_later() {
        let (dir, mut h) = unread("history-range-unread");
        h.record("https://new.com/", "New", true);
        assert!(!h.clear_since(200));
        assert!(h.visits.is_empty());
        readable(&h, &[visit("https://old.com/", "Old", 100), visit("https://a.com/", "A", 300)]);
        assert!(h.flush_now(Duration::from_secs(5)));
        assert_eq!(urls_of(&h.reload()), ["https://old.com/"]);
        assert!(h.clear_since(50));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clearing_everything_replaces_an_unread_file() {
        let (dir, mut h) = unread("history-clear-unread");
        readable(&h, &[visit("https://old.com/", "Old", 100)]);
        h.clear();
        h.record("https://new.com/", "New", true);
        assert!(h.flush_now(Duration::from_secs(5)));
        assert_eq!(urls_of(&h.reload()), ["https://new.com/"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_a_leftover_title_line_keeps_the_written_count_right() {
        let title = Visit { k: VISIT_TITLE, ..visit("https://gone.com/", "Gone", 100) };
        let (dir, mut h) = loading("history-title-line", &[title, visit("https://a.com/", "A", 300)]);
        assert!(h.wait_loaded(Duration::from_secs(5)));
        assert_eq!(h.pending, 2);
        assert!(h.delete_url("https://gone.com/"));
        assert_eq!(h.pending, 1);
        assert!(h.clear_since(200));
        assert!(h.flush_now(Duration::from_secs(5)));
        assert!(h.reload().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_known_as_such() {
        let dir = temp_dir("history-unread");
        // A folder in the file's place cannot be read as a file.
        std::fs::create_dir_all(dir.join(FILE)).unwrap();
        assert!(load(&dir.join(FILE), 1).unread.is_some());
        assert!(load(&dir.join("missing"), 1).unread.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clearing_a_range_during_the_load_reaches_the_files_visits() {
        let file =
            [visit("https://a.com/", "A", 100), visit("https://b.com/", "B", 200), visit("https://c.com/", "C", 300)];
        let (dir, mut h) = loading("history-range-load", &file);
        h.record("https://before.com/", "", true);
        h.clear_since(200);
        // A shorter range afterwards does not bring the first one back.
        h.clear_since(300);
        h.record("https://after.com/", "", true);
        assert_eq!(urls_of(&h.visits), ["https://after.com/"]);
        h.poll();
        assert!(h.is_loaded());
        assert_eq!(urls_of(&h.visits), ["https://a.com/", "https://after.com/"]);
        assert!(h.flush_now(Duration::from_secs(5)));
        assert_eq!(urls_of(&h.reload()), ["https://a.com/", "https://after.com/"]);
        let _ = std::fs::remove_dir_all(&dir);

        // Closing right after the clear, before the load was merged.
        let (dir, mut h) = loading("history-range-exit", &file);
        h.clear_since(200);
        assert!(h.flush_now(Duration::from_secs(5)));
        assert_eq!(urls_of(&h.reload()), ["https://a.com/"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_during_the_load_drops_the_files_visits_too() {
        let (dir, mut h) = loading(
            "history-delete-load",
            &[visit("https://a.com/", "A", 1), visit("https://b.com/", "B", 2), visit("https://a.com/", "A", 3)],
        );
        h.record("https://a.com/", "A", true);
        assert!(h.delete_url("https://a.com/"));
        assert!(h.suggest("a.com").is_empty(), "gone from what is shown at once");
        // Visited again after the delete: that visit stays.
        h.record("https://d.com/", "D", true);
        h.record("https://a.com/#top", "A again", true);
        h.poll();
        assert!(h.is_loaded());
        assert_eq!(urls_of(&h.visits), ["https://b.com/", "https://d.com/", "https://a.com/"]);
        assert!(h.flush_now(Duration::from_secs(5)));
        assert_eq!(urls_of(&h.reload()), ["https://b.com/", "https://d.com/", "https://a.com/"]);
        assert_eq!(h.reload()[2].t, "A again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn suggest_and_list_never_wait_for_the_load() {
        let (dir, mut h) = loading("history-nowait", &[visit("https://old.com/", "Old", 1)]);
        h.record("https://new.com/", "New", true);
        let start = Instant::now();
        assert!(h.suggest("old").is_empty());
        assert_eq!(urls(&h.suggest("new")), ["https://new.com/"]);
        assert_eq!(h.list("").1, 1);
        assert!(start.elapsed() < Duration::from_millis(500));
        h.poll();
        assert_eq!(urls(&h.suggest("old")), ["https://old.com/"]);
        assert_eq!(h.list("").1, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_visits_the_user_started_count() {
        let now = now_secs();
        let mut h = History::new(None);
        h.preload();
        // Spaced out, so none is a repeat of the one before.
        let at = |i: u64| now - 20_000 + i * REPEAT_WINDOW;
        for i in 0..1000 {
            h.record_at("https://aaa.com/", "Ads", false, at(i));
        }
        for i in 0..10 {
            h.record_at("https://aab.com/", "Mine", true, at(1000 + i));
        }
        assert_eq!(urls(&rank("aa", &[&h.index], now, 8)), ["https://aab.com/", "https://aaa.com/"]);
        let page = |u: &str| h.index.pages[h.index.map[u]].count;
        assert_eq!((page("https://aaa.com/"), page("https://aab.com/")), (0, 10));
        // Written with their kind; read back the same.
        let auto = String::from_utf8(line(&h.visits[0])).unwrap();
        let user = String::from_utf8(line(&h.visits[1000])).unwrap();
        assert!(auto.contains(r#""k":1"#) && !user.contains(r#""k""#), "{auto}{user}");
        let back = Index::build(&parse(&encode(&h.visits), false, now).visits);
        assert_eq!(back.pages[back.map["https://aaa.com/"]].count, 0);
        assert_eq!(back.pages[back.map["https://aab.com/"]].count, 10);
    }

    #[test]
    fn titles_match_only_from_three_characters() {
        let now = 1_000_000_000;
        let index = Index::build(&[visit("https://zzz.com/", "Example", now)]);
        assert!(rank("ex", &[&index], now, 8).is_empty());
        assert_eq!(urls(&rank("exa", &[&index], now, 8)), ["https://zzz.com/"]);
        assert_eq!(urls(&rank("zz", &[&index], now, 8)), ["https://zzz.com/"], "addresses still match");
    }

    #[test]
    fn the_fold_makes_every_i_one_letter() {
        assert_eq!(search_fold("İstanbul"), "istanbul");
        assert_eq!(search_fold("ISTANBUL"), "istanbul");
        assert_eq!(search_fold("ıstanbul"), "istanbul");
        assert_eq!(search_fold("Iı İi"), "ii ii");
        // A decomposed "İ" (I and a combining dot) folds as the composed one.
        assert_eq!(search_fold("I\u{307}stanbul"), "istanbul");
        assert_eq!(search_fold("i\u{307}"), "i");
        // A combining dot anywhere else is kept.
        assert_eq!(search_fold("a\u{307}"), "a\u{307}");
        // Everything else is as `to_lowercase` has it.
        for text in ["Example Domain", "ÉCOLE Ünïcode ŞĞÇÖ", "Straße", "ΣΑΣ", "日本語", "", "MIXED case 123"]
        {
            let plain: String = text.chars().map(|c| if matches!(c, 'I' | 'i') { 'i' } else { c }).collect();
            assert_eq!(search_fold(text), plain.to_lowercase(), "{text:?}");
        }
    }

    #[test]
    fn a_dotted_or_dotless_i_matches_any_i() {
        let now = 1_000_000_000;
        let index = Index::build(&[
            visit("https://a.example/", "İstanbul hava durumu", now),
            visit("https://b.example/", "ıstanbul", now),
            visit("https://c.example/", "Example Domain", now),
        ]);
        let found = |q| {
            let mut u = urls(&rank(q, &[&index], now, 8)).into_iter().map(String::from).collect::<Vec<_>>();
            u.sort();
            u
        };
        assert_eq!(found("istanbul"), ["https://a.example/", "https://b.example/"]);
        assert_eq!(found("ISTANBUL"), ["https://a.example/", "https://b.example/"]);
        assert_eq!(found("İstanbul"), ["https://a.example/", "https://b.example/"]);
        assert_eq!(found("hava"), ["https://a.example/"]);
        // English as before.
        assert_eq!(found("domain"), ["https://c.example/"]);
        assert_eq!(found("EXAMPLE DOM"), ["https://c.example/"]);
        // The history list folds the same way.
        let h = History { index, ..History::default() };
        let (rows, total) = h.list("ISTANBUL");
        assert_eq!(total, 2);
        assert!(rows.iter().all(|r| r.u != "https://c.example/"));
    }

    #[test]
    fn a_title_changed_later_is_folded_too() {
        let now = 1_000_000_000;
        let found =
            |h: &History, q| urls(&rank(q, &[&h.index], now, 8)).into_iter().map(String::from).collect::<Vec<_>>();
        let mut h = History {
            index: Index::build(&[
                visit("https://a.example/", "Loading", now),
                visit("https://b.example/", "Loading", now),
                visit("https://c.example/", "Loading", now),
            ]),
            ..History::default()
        };
        assert!(found(&h, "istanbul").is_empty());
        // A later visit to the same address, and a title line, from the file.
        h.index.add(&visit("https://a.example/", "İstanbul", now));
        h.index.add(&Visit { k: VISIT_TITLE, ..visit("https://b.example/", "ıSTANBUL", now) });
        // A title the page reports after its visit was recorded.
        h.retitle("https://c.example/", "İstanbul hava durumu");
        let mut all = found(&h, "istanbul");
        all.sort();
        assert_eq!(all, ["https://a.example/", "https://b.example/", "https://c.example/"]);
        assert_eq!(found(&h, "hava"), ["https://c.example/"]);
        assert!(found(&h, "loading").is_empty(), "the old titles are gone");
    }

    #[test]
    fn ascii_takes_the_short_way_to_the_same_fold() {
        for text in ["Example Domain", "HTTPS://WWW.Example.COM/Index?Q=1", "", "MIXED case 123 !@#"] {
            assert_eq!(search_fold(text), text.to_lowercase(), "{text:?}");
        }
    }

    #[test]
    fn a_file_of_bare_newlines_is_cheap() {
        let dir = temp_dir("history-newlines");
        let file = dir.join(FILE);
        std::fs::write(&file, vec![b'\n'; MAX_FILE_BYTES as usize]).unwrap();
        let start = Instant::now();
        let (visits, skipped) = load_file(&file);
        let took = start.elapsed();
        assert!(visits.is_empty());
        assert_eq!(skipped, MAX_FILE_BYTES as usize);
        assert_eq!(std::fs::metadata(&file).unwrap().len(), 0, "rewritten empty");
        assert!(took < Duration::from_secs(if cfg!(debug_assertions) { 10 } else { 2 }), "{took:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_title_after_the_flush_survives_a_reload() {
        let dir = temp_dir("history-retitle");
        let mut h = History::new(Some(&dir));
        h.preload();
        h.record("https://example.com/", "Loading…", true);
        assert!(h.flush_now(Duration::from_secs(5)));
        h.retitle("https://example.com/#section", "Example Domain");
        assert!(h.due.is_some());
        // A second change before the next flush rides in the same line.
        h.retitle("https://example.com/", "Example Domain!");
        assert!(h.flush_now(Duration::from_secs(5)));
        let back = h.reload();
        assert_eq!(back.len(), 2);
        assert_eq!(back[1].k, VISIT_TITLE);
        let mut fresh = History::new(Some(&dir));
        fresh.preload();
        assert!(fresh.wait_loaded(Duration::from_secs(5)));
        let (list, _) = fresh.list("");
        assert_eq!(list[0].t, "Example Domain!");
        assert_eq!(fresh.index.pages[0].count, 1, "a title is not a visit");
        // A title for an address that is no longer kept is ignored.
        let index = Index::build(&[Visit { k: VISIT_TITLE, ..visit("https://gone.com/", "T", 1) }]);
        assert!(index.pages.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_same_address_moments_later_is_one_visit() {
        let t = now_secs() - 1000;
        let mut h = History::new(None);
        h.preload();
        let count = |h: &History| h.index.pages[h.index.map["https://a.com/doc"]].count;
        h.record_at("https://a.com/doc", "Doc", true, t);
        h.record_at("https://a.com/doc#two", "Doc", true, t + 1);
        h.record_at("https://a.com/doc", "Doc, reloaded", false, t + 2);
        assert_eq!((h.visit_count(), count(&h)), (1, 1), "anchor click and self-reload are the same visit");
        assert_eq!(h.list("").0[0].t, "Doc, reloaded", "but the newer title is kept");
        h.record_at("https://a.com/doc", "Doc", true, t + 2 + REPEAT_WINDOW);
        assert_eq!((h.visit_count(), count(&h)), (2, 2), "after the window (from the latest repeat) it is a new visit");
        h.record_at("https://b.com/", "B", false, t + REPEAT_WINDOW + 3);
        h.record_at("https://b.com/", "B", true, t + REPEAT_WINDOW + 4);
        assert_eq!(h.visit_count(), 4, "a visit that counts is never folded into one that did not");
    }

    #[test]
    fn with_nothing_to_write_the_exit_flush_reads_nothing() {
        let dir = temp_dir("history-exit-idle");
        let mut h = History::new(Some(&dir));
        assert!(h.flush_now(Duration::from_secs(2)), "never loaded, nothing recorded: all written");
        assert!(!h.started && !dir.join(FILE).exists(), "and no load started for it");
        // A visit recorded before the load still waits for it.
        h.record("https://a.com/", "A", true);
        assert!(h.flush_now(Duration::from_secs(5)));
        assert_eq!(urls_of(&h.reload()), ["https://a.com/"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_reloading_itself_for_minutes_is_one_visit() {
        let t = now_secs() - 1000;
        let mut h = History::new(None);
        h.preload();
        let page = |h: &History| h.index.pages[h.index.map["https://a.com/live"]].clone();
        h.record_at("https://a.com/live", "Live", true, t);
        // Every 9 s for three minutes: each within the window of the one before.
        for i in 1..=20 {
            h.record_at("https://a.com/live", "Live", false, t + i * (REPEAT_WINDOW - 1));
        }
        assert_eq!((h.visit_count(), page(&h).count), (1, 1));
        assert_eq!(page(&h).last, t + 20 * (REPEAT_WINDOW - 1), "shown as seen last at the latest repeat");
        // Opened again by the user right after the chain: still the same visit.
        h.record_at("https://a.com/live", "Live", true, t + 20 * (REPEAT_WINDOW - 1) + 2);
        assert_eq!((h.visit_count(), page(&h).count), (1, 1));
        // A pause longer than the window ends the chain.
        h.record_at("https://a.com/live", "Live", true, t + 20 * (REPEAT_WINDOW - 1) + 2 + REPEAT_WINDOW);
        assert_eq!((h.visit_count(), page(&h).count), (2, 2));
    }

    #[test]
    fn fragments_and_user_info_are_not_kept() {
        assert_eq!(normalize("https://user:pw@example.com/a?q=1#frag"), "https://example.com/a?q=1");
        assert_eq!(normalize("https://example.com/p@x?m=a@b"), "https://example.com/p@x?m=a@b");
        assert_eq!(normalize("http://a@b@host.com"), "http://host.com");
        assert_eq!(normalize("https://example.com/#"), "https://example.com/");
        assert_eq!(without_userinfo("https://user:pw@example.com/app#/inbox"), "https://example.com/app#/inbox");
        assert_eq!(
            without_userinfo("https://example.com#x@evil"),
            "https://example.com#x@evil",
            "an @ in the fragment is no userinfo"
        );
        assert_eq!(without_userinfo("https://example.com/#"), "https://example.com/");
        let mut h = History::new(None);
        h.preload();
        h.record("https://user:secret@example.com/doc", "Doc", true);
        h.record("https://example.com/doc#part-2", "Doc", true);
        h.record("https://xb.ui@evil.com/", "", true);
        h.record("https://u@xb.ui/index.html", "", true);
        // The #part-2 click right after is the same visit.
        assert_eq!(urls_of(&h.visits), ["https://example.com/doc", "https://evil.com/"]);
        assert_eq!(h.pages(), 2);
        assert!(h.visits.iter().all(|v| !v.u.contains("secret")));
    }

    #[test]
    fn after_a_failed_write_the_whole_file_is_rewritten() {
        let dir = temp_dir("history-failed");
        let file = dir.join(FILE);
        let mut h = History::new(Some(&dir));
        h.preload();
        h.record("https://a.com/", "A", true);
        assert!(h.flush_now(Duration::from_secs(5)));
        // What a failed append can leave behind.
        std::fs::OpenOptions::new().append(true).open(&file).unwrap().write_all(br#"{"u":"https://b"#).unwrap();
        h.write_failed.store(true, Ordering::Relaxed);
        h.record("https://c.com/", "C", true);
        assert!(h.flush_now(Duration::from_secs(5)));
        let (visits, skipped) = load_file(&file);
        assert_eq!((urls_of(&visits), skipped), (vec!["https://a.com/", "https://c.com/"], 0));
        assert!(!h.write_failed.load(Ordering::Relaxed));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ------------------------------------------------ inline completion

    fn done(typed: &str, addresses: &[&str]) -> Option<String> {
        completion(typed, addresses.iter().copied()).map(|c| c.rest)
    }

    /// The address Enter opens for the completion.
    fn opens(typed: &str, addresses: &[&str]) -> Option<String> {
        completion(typed, addresses.iter().copied()).map(|c| c.open)
    }

    #[test]
    fn a_completion_is_what_follows_the_typed_text_in_the_host() {
        assert_eq!(done("yo", &["https://www.youtube.com/watch?v=1"]).as_deref(), Some("utube.com"));
        assert_eq!(done("you", &["https://youtube.com/"]).as_deref(), Some("tube.com"));
        // The host's end, a port with it, not the page.
        assert_eq!(done("local", &["http://localhost:3000/app"]).as_deref(), Some("host:3000"));
        assert_eq!(done("192.1", &["http://192.168.0.1/admin"]).as_deref(), Some("68.0.1"));
        // Typed up to the host's end: nothing to add.
        assert_eq!(done("youtube.com", &["https://youtube.com/watch"]), None);
    }

    #[test]
    fn the_scheme_and_a_leading_www_are_left_out_of_the_comparison() {
        for address in
            ["https://example.com/", "http://example.com/", "HTTPS://example.com/", "https://www.example.com/"]
        {
            assert_eq!(done("exam", &[address]).as_deref(), Some("ple.com"), "{address}");
        }
        assert_eq!(done("exam", &["HTTP://WWW.Example.COM/"]).as_deref(), Some("ple.COM"));
        // Typed www. only matches an address that has it.
        assert_eq!(done("www.ex", &["https://www.example.com/"]).as_deref(), Some("ample.com"));
        assert_eq!(done("www.ex", &["https://example.com/"]), None);
        // A typed scheme only matches that scheme.
        assert_eq!(done("https://ex", &["http://example.com/", "https://example.org/"]).as_deref(), Some("ample.org"));
        assert_eq!(done("http://", &["http://example.com/"]), None);
        assert_eq!(done("https://", &["https://example.com/"]), None);
    }

    #[test]
    fn case_is_ignored_and_the_typed_case_is_the_users() {
        assert_eq!(done("EXA", &["https://example.com/"]).as_deref(), Some("mple.com"));
        assert_eq!(done("exa", &["https://EXAMPLE.com/"]).as_deref(), Some("MPLE.com"));
        // The English and Turkish i are one letter, as in every search.
        assert_eq!(done("istan", &["https://İstanbul.example/"]).as_deref(), Some("bul.example"));
    }

    #[test]
    fn once_the_typed_text_has_a_slash_the_path_is_completed() {
        let a = ["https://example.com/docs/guide?x=1"];
        assert_eq!(done("example.com/d", &a).as_deref(), Some("ocs/guide"));
        assert_eq!(done("example.com/docs/g", &a).as_deref(), Some("uide"));
        assert_eq!(done("example.com/x", &a), None);
        // The path is nothing but what was typed, and it is case-sensitive.
        assert_eq!(done("example.com/Do", &["https://example.com/docs"]), None);
        assert_eq!(done("EXAMPLE.com/do", &["https://example.com/docs"]).as_deref(), Some("cs"));
        assert_eq!(
            done("example.com/do", &["https://example.com/Docs", "https://example.com/docs"]).as_deref(),
            Some("cs")
        );
    }

    #[test]
    fn a_completion_never_reaches_a_query_or_a_fragment() {
        let a = ["https://example.com/cb?code=SECRET&state=1", "https://example.com/page#frag"];
        // Up to the `?`, not past it.
        assert_eq!(done("example.com/c", &a[..1]).as_deref(), Some("b"));
        assert_eq!(opens("example.com/c", &a[..1]).as_deref(), Some("https://example.com/cb"));
        assert_eq!(done("example.com/p", &a[1..]).as_deref(), Some("age"));
        // The whole path typed: nothing to add, and no query painted in.
        assert_eq!(done("example.com/cb", &a[..1]), None);
        assert_eq!(done("example.com/page", &a[1..]), None);
        // Text that holds a `?` or `#` is not completed.
        for typed in ["example.com/cb?", "example.com/cb?co", "example.com/page#", "example.com?x", "example.com#x"] {
            assert_eq!(done(typed, &a), None, "{typed}");
        }
        // Not through the host either.
        assert_eq!(done("example.c", &["https://example.com?token=1"]).as_deref(), Some("om"));
    }

    #[test]
    fn enter_opens_the_address_the_completion_came_from() {
        // An http-only host that is not a web search, and not opened as https.
        assert_eq!(opens("na", &["http://nas/"]).as_deref(), Some("http://nas/"));
        assert_eq!(opens("192.1", &["http://192.168.0.1/admin"]).as_deref(), Some("http://192.168.0.1/"));
        assert_eq!(opens("local", &["http://localhost:3000/app"]).as_deref(), Some("http://localhost:3000/"));
        // A site that only answers with the www. in front keeps it.
        assert_eq!(opens("exam", &["https://www.example.com/docs"]).as_deref(), Some("https://www.example.com/"));
        // The scheme is the entry's, in lower case; the host as the entry has it.
        assert_eq!(opens("exa", &["HTTP://Example.COM/x"]).as_deref(), Some("http://Example.COM/"));
        // A path completion opens the address up to where it stops.
        assert_eq!(
            opens("www.example.com/d", &["https://www.example.com/docs/guide?x=1"]).as_deref(),
            Some("https://www.example.com/docs/guide")
        );
        assert_eq!(opens("example.com", &["https://example.com/"]), None);
    }

    #[test]
    fn the_first_address_that_starts_with_the_text_decides() {
        let a = ["https://other.com/", "https://example.com/", "https://examples.org/"];
        assert_eq!(done("exa", &a).as_deref(), Some("mple.com"));
        // The best match has nothing to add: no completion from a worse one.
        assert_eq!(done("example.com", &["https://example.com/", "https://example.community/"]), None);
        assert_eq!(done("exa", &[]), None);
    }

    #[test]
    fn text_that_is_not_the_start_of_an_address_gets_no_completion() {
        let a = ["https://example.com/", "https://example.com/a%20b"];
        for typed in ["", " ", "exa mple", "exa ", " exa", "exa\tmple", "exa\nmple", "exa\u{7f}"] {
            assert_eq!(done(typed, &a), None, "{typed:?}");
        }
        assert_eq!(done(&"e".repeat(COMPLETE_TYPED_MAX + 1), &a), None);
        // Not a web address.
        assert_eq!(done("abo", &["about:blank", "xb://ui/index.html"]), None);
        assert_eq!(done("ftp", &["ftp://example.com/"]), None);
    }

    #[test]
    fn an_address_with_a_user_name_is_never_completed() {
        assert_eq!(done("user", &["https://user:secret@example.com/"]), None);
        assert_eq!(done("exa", &["https://user@example.com/", "https://example.org/"]).as_deref(), Some("mple.org"));
        // An @ after the host is part of the path.
        assert_eq!(done("example.com/@", &["https://example.com/@me"]).as_deref(), Some("me"));
    }

    #[test]
    fn a_completion_that_is_too_long_or_has_a_space_is_not_offered() {
        let fits = format!("https://example.com/{}", "a".repeat(COMPLETE_REST_MAX));
        assert_eq!(done("example.com/", &[&fits]).map(|r| r.len()), Some(COMPLETE_REST_MAX));
        let long = format!("https://example.com/{}", "a".repeat(COMPLETE_REST_MAX + 1));
        assert_eq!(done("example.com/", &[&long]), None);
        assert_eq!(done("example.com/a", &["https://example.com/a b"]), None);
        assert_eq!(done("example.com/a", &["https://example.com/a\u{7}"]), None);
    }

    #[test]
    fn multibyte_text_is_cut_on_a_character() {
        assert_eq!(done("bü", &["https://bücher.example/"]).as_deref(), Some("cher.example"));
        assert_eq!(done("büc", &["https://bü"]), None);
        assert_eq!(done("日本", &["https://日本語.example/"]).as_deref(), Some("語.example"));
        assert_eq!(done("é", &["https://e.example/"]), None);
    }
}
