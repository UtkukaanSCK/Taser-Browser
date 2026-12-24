//! What the downloads list shows of each download (the page is
//! `ui/js/downloads.js`): its row, the state words, and what the row may be
//! asked to do. Pure: `downloads::Downloads` keeps the rows up to date from
//! WebView2's events, and `downloads::render` sends `View`s as JSON.
//!
//! What the server sends is untrusted: the file name and the host go through
//! `clean_name` (no control characters, no bidirectional marks that could
//! turn `x.pdf<RLO>exe` around, at most `MAX_NAME` characters) before they
//! are kept.

use crate::containers::ContainerId;
use serde::Serialize;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The longest name kept (characters).
pub const MAX_NAME: usize = 200;
/// The longest host shown (characters).
const MAX_HOST: usize = 100;
/// How long a download that has all its bytes may report nothing before the
/// list calls it held: the counts' own `STALL`, the one cue there is. A completed
/// download ends within a moment of its last byte; one that SmartScreen holds
/// does not end at all (the design note's "Probe 3"), and WebView2 does not say
/// why.
pub const HELD_AFTER: Duration = super::STALL;

/// Why a download stopped, in words the page has text for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Why {
    /// The user cancelled it.
    Cancelled,
    /// The disk: no room, no access, a name too long.
    Disk,
    /// The connection dropped or timed out.
    Network,
    /// The server refused it or sent something wrong.
    Server,
    /// The file was blocked as unsafe, or by policy.
    Blocked,
    /// Any other reason.
    Other,
}

/// Where one download stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowState {
    Running,
    Paused,
    Done,
    Failed(Why),
    /// Its tab closed: the download goes on or ended, and Taser hears no
    /// more of it (WebView2 stops telling when the webview goes).
    NotFollowed,
}

impl RowState {
    /// It runs or waits to be resumed, so it is not to be removed from the list.
    pub fn live(self) -> bool {
        matches!(self, Self::Running | Self::Paused)
    }
}

/// One download in the list.
#[derive(Clone, Debug)]
pub struct Row {
    /// Taser's number for it; never reused in a session. The page names a
    /// row by it, so a redraw between a draw and a click cannot move a click
    /// onto another download.
    pub id: u64,
    /// The tab (webview) it began in.
    pub view: u64,
    /// It began in a private window: the list of that window shows it, and no
    /// other (`Downloads::mark_private`).
    pub private: bool,
    /// The container it began in (`Downloads::mark_container`).
    pub container: Option<ContainerId>,
    /// The address, cut to `downloads::MAX_URI`.
    pub uri: String,
    /// The address was cut to `downloads::MAX_URI`: fetching it again would ask
    /// for another address (a signed one fails with a 403), so no retry.
    pub uri_cut: bool,
    pub name: String,
    pub path: Option<PathBuf>,
    pub received: i64,
    pub total: i64,
    pub state: RowState,
    /// WebView2's flyout was left shown for it (a program type, see
    /// `holds_flyout`): the decision about the file is made there.
    pub flyout: bool,
    /// WebView2 says the operation can be resumed (read when it stopped).
    pub can_resume: bool,
    /// The operation that stands for it now (0: none), for the controls.
    pub op: u64,
    /// The reason it stopped, once told and before the end is.
    pub why: Option<Why>,
    /// The last sign of life: its start, bytes, a pause or a resume.
    pub last: Instant,
}

impl Row {
    pub fn new(id: u64, view: u64, uri: String, op: u64, now: Instant) -> Self {
        Row {
            id,
            view,
            private: false,
            container: None,
            name: name_from_uri(&uri),
            uri,
            uri_cut: false,
            path: None,
            received: 0,
            total: 0,
            state: RowState::Running,
            flyout: false,
            can_resume: false,
            op,
            why: None,
            last: now,
        }
    }

    /// Running, with every byte of a size it knows, and quiet for
    /// `HELD_AFTER`: the state of a download WebView2 holds for a decision
    /// (SmartScreen) that fires no event. Never for a size of 0 or less (a
    /// download of unknown size reports 0).
    pub fn held(&self, now: Instant) -> bool {
        self.state == RowState::Running
            && self.total > 0
            && self.received >= self.total
            && now.saturating_duration_since(self.last) >= HELD_AFTER
    }

    /// When it would count as held, if it is on its way to that.
    pub fn held_due(&self, now: Instant) -> Option<Instant> {
        (self.state == RowState::Running && self.total > 0 && self.received >= self.total && !self.held(now))
            .then(|| self.last + HELD_AFTER)
    }

    /// The address can be fetched again: http or https only (a `blob:` or
    /// `data:` address is gone with its page).
    pub fn refetchable(&self) -> bool {
        !self.uri_cut && (self.uri.starts_with("https://") || self.uri.starts_with("http://"))
    }

    pub fn view(&self, now: Instant) -> View<'_> {
        let held = self.held(now);
        let state = match self.state {
            RowState::Running if held && self.flyout => "decide",
            RowState::Running if held => "held",
            RowState::Running => "running",
            RowState::Paused => "paused",
            RowState::Done => "done",
            RowState::Failed(_) => "failed",
            RowState::NotFollowed => "lost",
        };
        let why = match self.state {
            RowState::Failed(w) => Some(w),
            _ => None,
        };
        let running = self.state == RowState::Running;
        let ended = !self.state.live();
        View {
            id: self.id,
            name: &self.name,
            host: host_of(&self.uri),
            state,
            why,
            received: self.received.max(0),
            total: self.total.max(0),
            // A held download keeps only "Cancel" (and the flyout, where the
            // decision is made); pausing it means nothing.
            pause: running && !held,
            resume: self.state == RowState::Paused,
            cancel: self.state.live(),
            open: self.state == RowState::Done && self.path.is_some(),
            folder: self.state == RowState::Done && self.path.is_some(),
            retry: matches!(self.state, RowState::Failed(_)) && self.refetchable(),
            remove: ended,
            flyout: held && self.flyout,
        }
    }
}

/// What the page draws for one row. Rust decides which buttons there are
/// (`pause` .. `flyout`); the page only draws them.
#[derive(Debug, Serialize)]
pub struct View<'a> {
    pub id: u64,
    pub name: &'a str,
    pub host: String,
    /// `running`, `paused`, `done`, `failed`, `lost` (not followed), `held`
    /// (all bytes, no end) or `decide` (held, and the flyout has the
    /// decision).
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<Why>,
    pub received: i64,
    pub total: i64,
    pub pause: bool,
    pub resume: bool,
    pub cancel: bool,
    pub open: bool,
    pub folder: bool,
    pub retry: bool,
    pub remove: bool,
    pub flyout: bool,
}

/// How much of the end of a name that is too long is kept, so the extension
/// (what tells a program from a picture) stays in sight.
const NAME_TAIL: usize = 24;

/// A text from outside, as kept: no control characters, no bidirectional
/// marks, embeddings, overrides or isolates, no invisible separators, joiners
/// or filler characters (zero-width, invisible operators, Hangul fillers), at
/// most `MAX_NAME` characters (a longer one is elided in the middle with `…`,
/// the end kept), and no space at either end.
pub fn clean_name(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().filter(|&c| !is_unseen(c)).collect();
    bounded(&chars).trim().to_string()
}

/// The name offered to the Save dialog: a file may get it, so a character
/// `clean_name` takes out becomes `_` here. Taking it out could rebuild a name
/// WebView2 had made safe (`x.l<filler>nk` is no shortcut, `x.lnk` is). `%`
/// too (the dialog may expand `%NAME%`), and a device name gets `_` in front.
pub fn offered_name(raw: &str) -> String {
    let replaced: String = raw.chars().map(|c| if is_unseen(c) || c == '%' { '_' } else { c }).collect();
    // Only plain spaces go: Windows strips those from a file name itself.
    let name = replaced.trim_matches(' ');
    let prefix = if crate::crx::is_reserved_name(name) { "_" } else { "" };
    let chars: Vec<char> = prefix.chars().chain(name.chars()).collect();
    bounded(&chars)
}

/// A control character, or one that is not seen or reorders its neighbours.
pub(crate) fn is_unseen(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{206A}'..='\u{206F}'
                | '\u{061C}'
                | '\u{115F}'
                | '\u{3164}'
                | '\u{FEFF}'
                | '\u{FFA0}'
        )
}

/// At most `MAX_NAME` characters: a longer one is elided in the middle.
fn bounded(chars: &[char]) -> String {
    if chars.len() > MAX_NAME {
        let head = MAX_NAME - NAME_TAIL - 1;
        chars[..head].iter().chain(&['\u{2026}']).chain(&chars[chars.len() - NAME_TAIL..]).collect()
    } else {
        chars.iter().collect()
    }
}

/// The file name at the end of `path`, cleaned. None when there is none.
pub fn name_from_path(path: &std::path::Path) -> Option<String> {
    let name = clean_name(&path.file_name()?.to_string_lossy());
    (!name.is_empty()).then_some(name)
}

/// A name from an address, for the moment before WebView2 says where the file
/// goes: the last part of the path, without the query. Empty addresses and
/// ones that end in `/` give the host.
fn name_from_uri(uri: &str) -> String {
    let rest = uri.split_once("://").map_or(uri, |(_, r)| r);
    let path = rest.split(['?', '#']).next().unwrap_or("");
    let last = path.rsplit('/').next().unwrap_or("");
    let name = if last.is_empty() || !path.contains('/') { host_of(uri) } else { last.to_string() };
    clean_name(&name)
}

/// Whether two addresses are the same page for a tab opened by "Try again":
/// scheme and host in lower case, no `user:password@`, no default port, no
/// fragment, and an empty path is `/`. (The tab's address and the one the
/// download carries can differ in these without being another page.)
pub fn same_address(a: &str, b: &str) -> bool {
    fn norm(url: &str) -> String {
        let url = url.split('#').next().unwrap_or("");
        let url = crate::history::without_userinfo(url);
        let Some((scheme, rest)) = url.split_once("://") else { return url };
        let scheme = scheme.to_ascii_lowercase();
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        let mut authority = authority.trim_end_matches('.').to_ascii_lowercase();
        let default = match scheme.as_str() {
            "http" => ":80",
            "https" => ":443",
            _ => "",
        };
        if !default.is_empty() && authority.ends_with(default) {
            authority.truncate(authority.len() - default.len());
        }
        let tail = if tail.is_empty() || tail.starts_with('?') { format!("/{tail}") } else { tail.to_string() };
        format!("{scheme}://{authority}{tail}")
    }
    norm(a) == norm(b)
}

/// The host of an address, cleaned and cut, for the second line of a row.
fn host_of(uri: &str) -> String {
    let host = crate::url::host_of(uri).unwrap_or_default();
    clean_name(&host).chars().take(MAX_HOST).collect()
}

/// The types whose files WebView2 may hold for a decision, by extension
/// (lower case, sorted): what Windows and SmartScreen treat as able to run, and
/// then some. WebView2 holds an unknown or flagged `.exe`, `.msi` or `.dll`
/// until the user decides in its flyout (design note, "Probe 3"), and a hidden
/// download cannot be decided, so for these the flyout stays.
///
/// Source: Chromium's `download_file_types.asciipb`
/// (components/safe_browsing/content/resources/download_file_types), version_id
/// 70, read 2026-12-13: every extension that has a Windows (or all-platform)
/// setting other than NOT_DANGEROUS (ALLOW_ON_USER_GESTURE or DANGEROUS), plus
/// `appinstaller`, which the file does not list. The wide list is deliberate: a
/// type that is not held but is listed only shows the flyout, one that is held
/// and not listed leaves a row stuck. Types the file calls NOT_DANGEROUS (iso,
/// vhd, vhdx, zip, rar) are not here; probe 3 saw PE bytes named `.zip` pass.
const PROGRAM_EXTENSIONS: &[&str] = &[
    "accda",
    "accdb",
    "accde",
    "accdr",
    "ad",
    "ade",
    "adp",
    "app",
    "appinstaller",
    "application",
    "appref-ms",
    "appx",
    "appxbundle",
    "asp",
    "asx",
    "bas",
    "bash",
    "bat",
    "bgi",
    "cer",
    "cfg",
    "chi",
    "chm",
    "class",
    "cmd",
    "com",
    "cpi",
    "cpl",
    "crt",
    "crx",
    "csh",
    "der",
    "diagcab",
    "diagcfg",
    "diagpkg",
    "dll",
    "drv",
    "efi",
    "eml",
    "exe",
    "fon",
    "fxp",
    "gadget",
    "grp",
    "hlp",
    "hta",
    "htt",
    "img",
    "inf",
    "ini",
    "ins",
    "inx",
    "iqy",
    "isp",
    "isu",
    "jar",
    "jnlp",
    "job",
    "js",
    "jse",
    "ksh",
    "library-ms",
    "lnk",
    "local",
    "mad",
    "maf",
    "mag",
    "mam",
    "manifest",
    "maq",
    "mar",
    "mas",
    "mat",
    "mau",
    "mav",
    "maw",
    "mda",
    "mdb",
    "mde",
    "mdt",
    "mdw",
    "mdz",
    "mht",
    "mhtml",
    "mmc",
    "mof",
    "msc",
    "msg",
    "msh",
    "msh1",
    "msh1xml",
    "msh2",
    "msh2xml",
    "mshxml",
    "msi",
    "msix",
    "msixbundle",
    "msp",
    "mst",
    "ocx",
    "ops",
    "oxt",
    "paf",
    "partial",
    "pcd",
    "pif",
    "pl",
    "plg",
    "prf",
    "prg",
    "ps1",
    "ps1xml",
    "ps2",
    "ps2xml",
    "psc1",
    "psc2",
    "psm1",
    "pst",
    "py",
    "pyc",
    "pyd",
    "pyo",
    "pyw",
    "pyz",
    "pyzw",
    "rb",
    "reg",
    "rels",
    "rgs",
    "scf",
    "scr",
    "sct",
    "search-ms",
    "settingcontent-ms",
    "sh",
    "shar",
    "shb",
    "shs",
    "slk",
    "spl",
    "swf",
    "sys",
    "tcsh",
    "u3p",
    "url",
    "vb",
    "vbe",
    "vbs",
    "vbscript",
    "vdx",
    "vsd",
    "vsdm",
    "vsdx",
    "vsmacros",
    "vss",
    "vssm",
    "vssx",
    "vst",
    "vstm",
    "vstx",
    "vsw",
    "vsx",
    "vtx",
    "website",
    "ws",
    "wsc",
    "wsf",
    "wsh",
    "xbap",
    "xll",
    "xml",
    "xnk",
    "xrm-ms",
    "xsd",
    "xsl",
];

/// Whether WebView2's flyout stays shown for a download (its `Handled` stays
/// false): the last extension of the file name WebView2 proposes (a path's last
/// part, trailing dots and spaces ignored as Windows does) is a program,
/// installer, library or script type. Never the content type: probe 3 saw
/// that a file is held for what it is, not for what the server calls it. A
/// name that cannot be read keeps the flyout too: the way to be wrong that
/// costs nothing.
pub fn holds_flyout(name: Option<&str>) -> bool {
    let Some(name) = name else { return true };
    let name = name.trim_end_matches(['.', ' ']);
    let Some((_, ext)) = name.rsplit_once('.') else { return false };
    let ext = ext.to_ascii_lowercase();
    PROGRAM_EXTENSIONS.binary_search(&ext.as_str()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(state: RowState) -> Row {
        let mut r = Row::new(1, 1, "https://example.com/files/a.bin?x=1".into(), 1, Instant::now());
        r.state = state;
        r
    }

    #[test]
    fn a_name_loses_what_could_turn_it_around() {
        assert_eq!(clean_name("x.pdf\u{202E}exe"), "x.pdfexe");
        assert_eq!(clean_name("\u{200B}a\u{2066}b\u{2069}\n"), "ab");
        assert_eq!(clean_name("  report.txt  "), "report.txt");
        assert_eq!(clean_name(&"a".repeat(MAX_NAME + 50)).chars().count(), MAX_NAME);
    }

    #[test]
    fn a_name_loses_every_invisible_character_and_filler() {
        for c in
            ['\u{2061}', '\u{2062}', '\u{2063}', '\u{2064}', '\u{206A}', '\u{206F}', '\u{115F}', '\u{3164}', '\u{FFA0}']
        {
            assert_eq!(clean_name(&format!("a{c}b.exe")), "ab.exe", "{c:?}");
        }
        assert_eq!(clean_name("\u{3164}\u{FFA0}"), "", "a name of nothing but fillers is nothing");
    }

    #[test]
    fn a_long_name_is_elided_in_the_middle_and_keeps_its_extension() {
        let long = format!("{}.pdf.exe", "report".repeat(60));
        let got = clean_name(&long);
        assert_eq!(got.chars().count(), MAX_NAME);
        assert!(got.ends_with(".pdf.exe") && got.starts_with("reportreport") && got.contains('\u{2026}'), "{got}");
        // One that fits is left alone, one char over is elided.
        let fits = "b".repeat(MAX_NAME - 4) + ".exe";
        assert_eq!(clean_name(&fits), fits);
        let over = "b".repeat(MAX_NAME - 3) + ".exe";
        assert!(clean_name(&over).ends_with(".exe") && clean_name(&over).chars().count() == MAX_NAME);
        // Only what is hidden is not counted.
        assert_eq!(clean_name(&format!("{}x{}", "\u{200B}".repeat(500), "y".repeat(10))), "xyyyyyyyyyy");
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "Windows folders: drive letters and UNC paths")]
    fn a_name_comes_from_the_path_or_the_address() {
        assert_eq!(name_from_path(std::path::Path::new(r"C:\dl\a b.zip")).as_deref(), Some("a b.zip"));
        assert_eq!(name_from_path(std::path::Path::new("")), None);
        assert_eq!(row(RowState::Running).name, "a.bin", "the query is not part of it");
        assert_eq!(name_from_uri("https://example.com/"), "example.com");
        assert_eq!(name_from_uri("https://example.com"), "example.com");
        assert_eq!(name_from_uri("blob:https://example.com/3b9a"), "3b9a");
    }

    #[test]
    fn a_retry_tab_on_the_same_address_is_found_though_it_is_written_differently() {
        let uri = "https://example.com/files/a.bin?x=1";
        assert!(same_address(uri, uri));
        assert!(same_address("HTTPS://Example.COM:443/files/a.bin?x=1#top", uri));
        assert!(same_address("https://user:pw@example.com/files/a.bin?x=1", uri));
        assert!(same_address("http://example.com", "http://example.com/"));
        assert!(same_address("http://example.com?q=1", "http://example.com/?q=1"));
        assert!(!same_address("https://example.com/files/b.bin?x=1", uri), "another path");
        assert!(!same_address("https://example.com/files/a.bin?x=2", uri), "another query");
        assert!(!same_address("http://example.com/files/a.bin?x=1", uri), "another scheme");
        assert!(!same_address("https://example.com:8443/files/a.bin?x=1", uri), "another port");
        assert!(!same_address("https://login.example.com/", uri));
    }

    #[test]
    fn the_program_table_is_sorted_lower_case_and_wide() {
        assert!(PROGRAM_EXTENSIONS.windows(2).all(|w| w[0] < w[1]), "sorted, no twice (binary search)");
        assert!(PROGRAM_EXTENSIONS.iter().all(|e| !e.is_empty() && *e == e.to_ascii_lowercase() && !e.contains('.')));
        for e in ["exe", "dll", "msi", "bat", "ps1", "js", "lnk", "appinstaller", "msixbundle", "scr", "hta"] {
            assert!(PROGRAM_EXTENSIONS.contains(&e), "{e}");
        }
        for e in ["iso", "vhd", "vhdx", "zip", "txt", "pdf"] {
            assert!(!PROGRAM_EXTENSIONS.contains(&e), "{e}");
        }
    }

    #[test]
    fn programs_keep_the_flyout_and_the_rest_do_not() {
        for name in ["setup.exe", "A.MSI", "x.dll", "run.bat", "run.cmd", "s.ps1", "m.vbs", "j.js", "p.msix", "a.appx"]
        {
            assert!(holds_flyout(Some(name)), "{name}");
        }
        for name in ["notes.txt", "photo.jpg", "a.zip", "doc.pdf", "archive", "x.exe.txt", "x.exe-notes"] {
            assert!(!holds_flyout(Some(name)), "{name}");
        }
        assert!(holds_flyout(Some("setup.exe.")), "trailing dots do not hide it");
        assert!(holds_flyout(Some("setup.exe  ")), "nor trailing spaces");
        assert!(!holds_flyout(Some("blob")), "the content type is never read");
        assert!(holds_flyout(None), "no name: the flyout stays");
    }

    #[test]
    fn a_download_with_all_its_bytes_and_no_end_is_held_after_a_while() {
        let t0 = Instant::now();
        let mut r = row(RowState::Running);
        r.total = 100;
        r.received = 100;
        r.last = t0;
        assert!(!r.held(t0 + HELD_AFTER - Duration::from_millis(1)));
        assert!(r.held(t0 + HELD_AFTER));
        assert_eq!(r.held_due(t0), Some(t0 + HELD_AFTER));
        assert_eq!(r.held_due(t0 + HELD_AFTER), None, "already held");
        r.received = 99;
        assert!(!r.held(t0 + HELD_AFTER * 5), "a slow download is not held");
        r.received = 100;
        r.total = 0;
        assert!(!r.held(t0 + HELD_AFTER * 5), "an unknown size is never all received");
        r.total = 100;
        r.state = RowState::Paused;
        assert!(!r.held(t0 + HELD_AFTER * 5) && r.held_due(t0).is_none());
    }

    #[test]
    fn a_held_download_offers_cancel_only_and_the_flyout_where_it_has_the_decision() {
        let t0 = Instant::now();
        let mut r = row(RowState::Running);
        r.total = 10;
        r.received = 10;
        r.last = t0;
        let held = r.view(t0 + HELD_AFTER);
        assert_eq!(held.state, "held");
        assert!(
            (held.cancel, held.pause, held.resume, held.open, held.remove, held.flyout)
                == (true, false, false, false, false, false)
        );
        r.flyout = true;
        let decide = r.view(t0 + HELD_AFTER);
        assert_eq!((decide.state, decide.flyout, decide.cancel, decide.pause), ("decide", true, true, false));
    }

    #[test]
    fn each_state_offers_its_own_buttons() {
        let now = Instant::now();
        let r = row(RowState::Running);
        let running = r.view(now);
        assert_eq!((running.pause, running.cancel, running.remove, running.open), (true, true, false, false));
        let r = row(RowState::Paused);
        let paused = r.view(now);
        assert_eq!((paused.resume, paused.cancel, paused.pause, paused.remove), (true, true, false, false));
        let mut done = row(RowState::Done);
        assert!(!done.view(now).open, "no path, nothing to open");
        done.path = Some(PathBuf::from(r"C:\dl\a.bin"));
        let done = done.view(now);
        assert_eq!((done.open, done.folder, done.remove, done.cancel, done.retry), (true, true, true, false, false));
        let r = row(RowState::Failed(Why::Network));
        let failed = r.view(now);
        assert_eq!((failed.retry, failed.remove, failed.cancel, failed.open), (true, true, false, false));
        assert_eq!(failed.why, Some(Why::Network));
        let r = row(RowState::NotFollowed);
        let lost = r.view(now);
        assert_eq!((lost.state, lost.remove, lost.cancel, lost.pause, lost.retry), ("lost", true, false, false, false));
    }

    #[test]
    fn only_a_web_address_can_be_fetched_again() {
        let mut r = row(RowState::Failed(Why::Server));
        assert!(r.retry_ok());
        r.uri = "blob:https://example.com/3b9a".into();
        assert!(!r.retry_ok());
        r.uri = "data:text/plain,hi".into();
        assert!(!r.retry_ok());
    }

    impl Row {
        fn retry_ok(&self) -> bool {
            self.view(Instant::now()).retry
        }
    }

    #[test]
    fn the_view_is_the_json_the_page_reads() {
        let mut r = row(RowState::Failed(Why::Disk));
        r.received = 5;
        r.total = 10;
        let json = serde_json::to_string(&r.view(Instant::now())).unwrap();
        assert!(json.contains(r#""state":"failed","why":"disk","received":5,"total":10"#), "{json}");
        assert!(json.contains(r#""host":"example.com""#), "{json}");
        let done = serde_json::to_string(&row(RowState::Done).view(Instant::now())).unwrap();
        assert!(!done.contains("why"), "no reason for a download that did not fail: {done}");
    }
}
