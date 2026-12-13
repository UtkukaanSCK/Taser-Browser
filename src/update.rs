//! The daily check for a newer Taser (`settings.json` `updates`, on by
//! default; `update.json` keeps what it found).
//!
//! - One request, to GitHub's "latest release" API for the repository's
//!   number (`RELEASES_URL`, not its name), at most once a day: on the
//!   update timer's tick (`webstore::start_update_timer`, every minute)
//!   once a day has passed since the last check started (its
//!   time is saved then, whatever comes of it). Turning the switch on does
//!   not check at once; the next tick does if one is due. An answer that
//!   arrives after the switch was turned off is dropped.
//! - The request goes through `net::get` with its own limits: 1 MiB, 60 s,
//!   and `api.github.com` on port 443 as the only host, redirects included.
//!   No cookie, no credentials, User-Agent `Taser`.
//! - From the answer only the tag (`v` + `x.y.z`, each part 1 to 5 digits
//!   without a leading zero),
//!   `draft` and `prerelease` (both must be false), the release notes, the
//!   release's page (`html_url`) and the addresses of exactly two files
//!   (`browser_download_url` of `SHA256SUMS.txt` and of the Setup of the
//!   architecture this Taser was built for, `download::SETUP`:
//!   `taser-setup.exe` for x64, `taser-setup-arm64.exe` for ARM64) are
//!   read. The page must be exactly
//!   `https://github.com/<owner>/<repo>/releases/tag/v<version>` and each
//!   file exactly `…/<owner>/<repo>/releases/download/v<version>/<file>`,
//!   with the same owner and repository (`Repo`) and the answer's version;
//!   otherwise an answer with a newer version is not used (these are read
//!   only then). Only `<owner>/<repo>` is kept: the
//!   download and the "Release page" button build their addresses from it,
//!   so they follow the repository the number names, whatever it is called
//!   now. A version newer than this build's is kept with its notes and its
//!   repository (`Release`); otherwise nothing is.
//! - A failure (network, status, an answer that does not read as above) is
//!   logged by its kind, never with the address, and leaves what was known.
//! - The self-test build never asks: its ticks come from the self-test.
//!
//! The update page and the update itself are in `page`; the download and
//! its checks in `download`.

pub mod download;
pub mod page;

use crate::app::{App, UserEvent};
use crate::settings::lenient_default;
use crate::store::{self, Store, Stored};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The one address asked. It names the repository by its number on GitHub
/// (`gh api repos/UtkukaanSCK/Taser-Browser --jq .id`), not by owner and
/// name: those can be given up and taken by someone else, a number is never
/// reused, so a squatter of the old names cannot become the source of "the
/// latest release".
pub const RELEASES_URL: &str = "https://api.github.com/repositories/1455381198/releases/latest";
/// The only host the check may reach, redirects included.
pub const API_HOSTS: &[&str] = &["api.github.com"];
/// Largest answer read.
const MAX_ANSWER: usize = 1 << 20;
/// The whole request, redirects included.
const DEADLINE: Duration = Duration::from_secs(60);
/// Release notes kept, in characters.
pub const MAX_NOTES: usize = 16_384;
/// And in UTF-8 bytes, so `update.json` stays under its `MAX_BYTES` with
/// notes of four-byte characters too.
const MAX_NOTES_BYTES: usize = 32 * 1024;
/// Time between checks, in seconds.
const DAY: u64 = 24 * 60 * 60;
/// Where a release's page and files are, before `<owner>/<repo>`.
const GITHUB: &str = "https://github.com/";
/// GitHub's longest account name.
const MAX_OWNER: usize = 39;
/// GitHub's longest repository name.
const MAX_REPO: usize = 100;

/// A release version, `x.y.z`: three numbers of 1 to 5 ASCII digits with
/// no leading zero (`0` itself is fine), and nothing else (no `v`, no
/// suffix). So a version and its text map one to one, and the tag built
/// from it is the tag GitHub named. Ordered by number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = [0u32; 3];
        let mut fields = text.split('.');
        for part in &mut parts {
            let field = fields.next()?;
            let digits = !field.is_empty() && field.len() <= 5 && field.bytes().all(|b| b.is_ascii_digit());
            if !digits || (field.len() > 1 && field.starts_with('0')) {
                return None;
            }
            *part = field.parse().ok()?;
        }
        fields.next().is_none().then_some(Self(parts))
    }

    /// This build's version; none if it is not plain `x.y.z` (then nothing
    /// is ever newer).
    pub fn current() -> Option<Self> {
        Self::parse(env!("CARGO_PKG_VERSION"))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [a, b, c] = self.0;
        write!(f, "{a}.{b}.{c}")
    }
}

/// The GitHub repository a release is in, as `<owner>/<repo>`: the names
/// the by-number answer gave it. The owner is 1 to `MAX_OWNER` ASCII letters,
/// digits and single hyphens, neither first nor last; the repository 1 to
/// `MAX_REPO` ASCII letters, digits, `-`, `_` and `.`, but not `.` or `..`.
/// So neither can carry a `/`, `?`, `#`, `%` or anything else that would
/// change what an address built from them points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo(String);

impl Repo {
    pub fn parse(text: &str) -> Option<Self> {
        let (owner, repo) = text.split_once('/')?;
        (owner_ok(owner) && repo_ok(repo)).then(|| Self(text.to_string()))
    }

    /// The release page of `version`.
    pub fn release_page(&self, version: Version) -> String {
        format!("{GITHUB}{}/releases/tag/v{version}", self.0)
    }

    /// The address of `file` in the release of `version`.
    pub fn file_url(&self, version: Version, file: &str) -> String {
        format!("{GITHUB}{}/releases/download/v{version}/{file}", self.0)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The repository whose release page for `version` `url` is, exactly.
    fn of_release_page(url: &str, version: Version) -> Option<Self> {
        let mut parts = url.strip_prefix(GITHUB)?.splitn(3, '/');
        let (owner, repo, rest) = (parts.next()?, parts.next()?, parts.next()?);
        let repo = Self::parse(&format!("{owner}/{repo}"))?;
        (rest == format!("releases/tag/v{version}")).then_some(repo)
    }
}

fn owner_ok(owner: &str) -> bool {
    (1..=MAX_OWNER).contains(&owner.len())
        && owner.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !owner.starts_with('-')
        && !owner.ends_with('-')
        && !owner.contains("--")
}

fn repo_ok(repo: &str) -> bool {
    (1..=MAX_REPO).contains(&repo.len())
        && repo.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && repo != "."
        && repo != ".."
}

/// A newer release than this build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// Its notes as plain text (`clean_notes`).
    pub notes: String,
    /// Where its page and files are.
    pub repo: Repo,
}

/// `update.json`.
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq, Eq)]
#[serde(default)]
pub struct UpdateFile {
    /// When the last check started (seconds since 1970); 0: never.
    #[serde(deserialize_with = "lenient_default")]
    pub checked: u64,
    /// The newer version it found (`x.y.z`), or empty.
    #[serde(deserialize_with = "lenient_default")]
    pub latest: String,
    /// That version's release notes (`clean_notes`), or empty.
    #[serde(deserialize_with = "lenient_default")]
    pub notes: String,
    /// That version's repository (`Repo`, `<owner>/<repo>`), or empty. A
    /// file with a version but without one (from before it was kept) offers
    /// nothing, and is checked again at the next tick.
    #[serde(deserialize_with = "lenient_default")]
    pub repo: String,
}

impl Stored for UpdateFile {
    const NAME: &'static str = "update.json";
    const MAX_BYTES: u64 = 64 * 1024;

    fn sanitize(&mut self) {
        self.sanitize_at(crate::history::now_secs());
    }
}

impl UpdateFile {
    fn sanitize_at(&mut self, now: u64) {
        match (Version::parse(&self.latest), Repo::parse(&self.repo)) {
            (Some(v), Some(_)) => {
                self.latest = v.to_string();
                self.notes = clean_notes(&self.notes);
            }
            // A version without a repository (a file from before it was
            // kept): forgotten, and the next tick asks again.
            (Some(_), None) => {
                self.forget();
                self.checked = 0;
            }
            (None, _) => self.forget(),
        }
        // A time ahead of the clock (set back, or a hand-edited file) must
        // not hold the next check off.
        if self.checked > now.saturating_add(DAY) {
            self.checked = 0;
        }
    }

    /// The release it names, if that is newer than `current`.
    fn release(&self, current: Option<Version>) -> Option<Release> {
        let version = Version::parse(&self.latest)?;
        let repo = Repo::parse(&self.repo)?;
        current.is_some_and(|c| version > c).then(|| Release { version, notes: self.notes.clone(), repo })
    }

    fn keep(&mut self, release: &Release) {
        self.latest = release.version.to_string();
        self.notes = release.notes.clone();
        self.repo = release.repo.as_str().to_string();
    }

    fn forget(&mut self) {
        self.latest.clear();
        self.notes.clear();
        self.repo.clear();
    }
}

/// Release notes as kept and shown: CRLF as LF; no control characters but
/// line feeds and tabs, and no invisible format or direction characters
/// (`hidden`); at most `MAX_NOTES` characters and `MAX_NOTES_BYTES` bytes.
pub fn clean_notes(text: &str) -> String {
    let mut out = String::new();
    let kept = text.replace("\r\n", "\n");
    for c in kept.chars().filter(|&c| matches!(c, '\n' | '\t') || !(c.is_control() || hidden(c))).take(MAX_NOTES) {
        if out.len() + c.len_utf8() > MAX_NOTES_BYTES {
            break;
        }
        out.push(c);
    }
    out
}

/// Zero-width, direction (also the Arabic letter mark) and line/paragraph
/// separator characters: they would reorder or hide text where the notes
/// are shown.
fn hidden(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// What a check came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    Newer(Release),
    /// The latest release is this one or older (or there is none yet).
    NotNewer,
    /// Already logged; what was known stays.
    Failed,
}

/// From the check's and the update's threads.
#[derive(Debug)]
pub enum Event {
    /// The daily check's outcome.
    Checked(Checked),
    /// The update's own check found the release it was asked for, still
    /// newer: it downloads.
    Confirmed(Release),
    /// The update's own check found another release than the one asked for
    /// (still newer than this build): nothing downloads; the page shows it,
    /// to be asked for again.
    Superseded(Release),
    /// The update's own check found nothing newer.
    Gone,
    /// The update's download ended: Setup checked and held, or why not.
    Downloaded(Result<download::Verified, download::Failure>),
}

/// The update check's state, in `App`.
#[derive(Default)]
pub struct State {
    /// A check's thread is running.
    checking: bool,
    file: UpdateFile,
    store: Option<Store<UpdateFile>>,
    /// The newer release last found (the menu item, the dot, the page).
    pub latest: Option<Release>,
    /// The profile folder Setup is downloaded into; none: no update.
    profile: Option<PathBuf>,
    /// The update under way, or how the last one ended (`page`).
    job: page::Job,
}

impl State {
    /// Reads `update.json` from `dir` (none: nothing kept, nothing saved),
    /// and empties the download folder a previous run left.
    pub fn open(dir: Option<&Path>) -> Self {
        let Some(dir) = dir else { return Self::default() };
        download::clean(Some(dir));
        let mut store = Store::<UpdateFile>::new(dir);
        let loaded = store.load();
        if loaded.source == store::Source::Backup {
            log!("{} restored from its backup", UpdateFile::NAME);
        }
        let latest = loaded.value.release(Version::current());
        Self {
            checking: false,
            file: loaded.value,
            store: Some(store),
            latest,
            profile: Some(dir.to_path_buf()),
            job: page::Job::default(),
        }
    }

    /// The version an update may install: the newer release found by a
    /// check (this run, or saved in `update.json`), compared with this build
    /// again right now. Never a version from a page; none without a profile
    /// folder to download into.
    pub fn offer(&self) -> Option<Version> {
        self.profile.as_ref()?;
        let current = Version::current()?;
        let version = self.latest.as_ref()?.version;
        (version > current).then_some(version)
    }

    /// Whether a check should start now.
    fn due(&self, enabled: bool, quitting: bool, now: u64) -> bool {
        // Either way round: a clock set back a day also asks again.
        enabled && !self.checking && !quitting && now.abs_diff(self.file.checked) >= DAY
    }

    /// A check started at `now` (`running`: its thread did). The time is
    /// kept at once, whatever comes of it: quitting before the answer, or a
    /// thread that never started, still waits a day.
    fn started(&mut self, running: bool, now: u64) {
        self.checking = running;
        self.file.checked = now;
        self.save();
    }

    /// Takes in a check's outcome; dropped while the switch is off. The
    /// check's time was kept as it started (`started`).
    fn record(&mut self, enabled: bool, checked: Checked) {
        self.checking = false;
        if !enabled {
            return;
        }
        match checked {
            Checked::Newer(release) => {
                self.file.keep(&release);
                self.latest = Some(release);
            }
            Checked::NotNewer => {
                self.file.forget();
                self.latest = None;
            }
            Checked::Failed => {}
        }
        self.save();
    }

    /// Keeps `release` (or none) as the newer release known, without
    /// touching the time of the last check.
    fn remember(&mut self, release: Option<Release>) {
        match &release {
            Some(r) => self.file.keep(r),
            None => self.file.forget(),
        }
        self.latest = release;
        self.save();
    }

    fn save(&mut self) {
        if let Some(s) = &mut self.store {
            s.save(&self.file);
        }
    }
}

/// The update timer's tick: starts a check if one is due.
pub fn on_timer(app: &mut App) {
    // The self-test sends its own ticks and must never reach GitHub.
    if cfg!(feature = "selftest") {
        return;
    }
    let now = crate::history::now_secs();
    if !app.update.due(app.settings.value.update_check, app.quit, now) {
        return;
    }
    let proxy = app.proxy().clone();
    let spawned = std::thread::Builder::new().name("xb-taser-check".into()).spawn(move || {
        let checked = outcome(Version::current(), ask(None));
        let _ = proxy.send_event(UserEvent::Update(Event::Checked(checked)));
    });
    if let Err(e) = &spawned {
        log!("update check not started: {e}");
    }
    app.update.started(spawned.is_ok(), now);
}

pub fn on_event(app: &mut App, event: Event) {
    match event {
        Event::Checked(checked) => {
            let enabled = app.settings.value.update_check;
            let before = app.update.latest.as_ref().map(|r| r.version);
            app.update.record(enabled, checked);
            // The release the last update failed on, or holds a Setup of, is
            // not this one: the page starts over for it.
            if app.update.latest.as_ref().map(|r| r.version) != before {
                app.update.job.release_changed();
                if app.update.latest.is_none() {
                    app.update.job.withdrawn();
                }
            }
            page::sync_ui(app);
            page::redraw(app);
        }
        Event::Confirmed(release) => page::on_confirmed(app, release),
        Event::Superseded(release) => page::on_superseded(app, release),
        Event::Gone => page::on_gone(app),
        Event::Downloaded(result) => page::on_downloaded(app, result),
    }
}

/// The request itself (on the check's or the update's thread): status and
/// body. `cancel` stops it (the update's; the daily check has none).
fn ask(cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>) -> Result<(u16, Vec<u8>), crate::net::NetError> {
    let limits = crate::net::Limits {
        max_body: MAX_ANSWER,
        deadline: DEADLINE,
        hosts: Some(API_HOSTS),
        cancel,
        ..Default::default()
    };
    crate::net::get(RELEASES_URL, &limits).map(|r| (r.status, r.body))
}

/// What an answer means for a build of version `current`. Failures are
/// logged here, by kind only.
fn outcome(current: Option<Version>, answer: Result<(u16, Vec<u8>), crate::net::NetError>) -> Checked {
    match answer {
        Ok((200, body)) => match read_release(&body, current) {
            Ok(Some(release)) => Checked::Newer(release),
            Ok(None) => Checked::NotNewer,
            Err(why) => {
                log!("update check: the answer was not used ({why})");
                Checked::Failed
            }
        },
        // No release published yet.
        Ok((404, _)) => Checked::NotNewer,
        Ok((status, _)) => {
            log!("update check failed: HTTP {status}");
            Checked::Failed
        }
        Err(e) => {
            log!("update check failed: {e}");
            Checked::Failed
        }
    }
}

/// The fields read from GitHub's release object; the rest is ignored.
#[derive(Deserialize)]
struct Answer {
    tag_name: String,
    draft: Option<bool>,
    prerelease: Option<bool>,
    body: Option<String>,
    html_url: Option<String>,
    #[serde(default)]
    assets: Vec<AnswerAsset>,
}

/// The fields read from one of the release's files.
#[derive(Deserialize)]
struct AnswerAsset {
    name: Option<String>,
    browser_download_url: Option<String>,
}

/// The release an answer names if it is newer than `current` (none: it is
/// not), or why the answer is not used (a fixed word). The addresses are
/// read only for a newer release: an odd one in a release that is not
/// newer still lets go of an offer kept from before.
fn read_release(body: &[u8], current: Option<Version>) -> Result<Option<Release>, &'static str> {
    let answer: Answer = serde_json::from_slice(body).map_err(|_| "not a release")?;
    if answer.draft != Some(false) || answer.prerelease != Some(false) {
        return Err("a draft or pre-release");
    }
    let version = answer.tag_name.strip_prefix('v').and_then(Version::parse).ok_or("an odd tag")?;
    if !current.is_some_and(|c| version > c) {
        return Ok(None);
    }
    let repo =
        answer.html_url.as_deref().and_then(|url| Repo::of_release_page(url, version)).ok_or("an odd release page")?;
    for file in download::FILES {
        // Exactly one file of that name, at exactly the address the release
        // page's repository and the version give.
        let mut named = answer.assets.iter().filter(|a| a.name.as_deref() == Some(file));
        let url = match (named.next(), named.next()) {
            (Some(asset), None) => asset.browser_download_url.as_deref(),
            _ => None,
        };
        if url != Some(repo.file_url(version, file).as_str()) {
            return Err("an odd or missing release file");
        }
    }
    Ok(Some(Release { version, notes: clean_notes(answer.body.as_deref().unwrap_or("")), repo }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::NetError;
    use download::SETUP;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn versions_are_three_plain_numbers() {
        assert_eq!(v("0.3.1").to_string(), "0.3.1");
        assert_eq!(v("10.0.99999").to_string(), "10.0.99999");
        assert_eq!(v("0.0.0").to_string(), "0.0.0");
        assert_eq!(v("100.20.3").to_string(), "100.20.3");
        for bad in [
            "01.2.3",
            "1.02.3",
            "1.2.03",
            "00.1.2",
            "1.2.00",
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.",
            ".1.2",
            "1..2",
            "v1.2.3",
            "1.2.3-rc1",
            "1.2.3+b",
            " 1.2.3",
            "1.2.3 ",
            "1.2.-3",
            "1.2.+3",
            "1.2.x",
            "123456.0.0",
            "1.2.٣",
            "1.2.3\n",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("0.99999.99999"));
        assert!(v("0.3.2") > v("0.3.1"));
        // One text per version: what is parsed is what is written back.
        for text in ["0.3.1", "1.0.0", "99999.99999.99999", "10.200.3000"] {
            assert_eq!(v(text).to_string(), text);
        }
        assert!(Version::current().is_some(), "this build's version is plain x.y.z");
    }

    const REPO: &str = "UtkukaanSCK/Taser-Browser";

    fn repo() -> Repo {
        Repo::parse(REPO).unwrap()
    }

    fn release(version: &str, notes: &str) -> Release {
        Release { version: v(version), notes: notes.into(), repo: repo() }
    }

    /// A release object with `tag` (JSON), its page and its two files where
    /// GitHub puts them for `REPO`, a third file, and fields not read.
    fn answer(tag: &str, draft: &str, pre: &str, body: &str) -> Vec<u8> {
        let t = tag.trim_matches('"');
        let base = format!("https://github.com/{REPO}/releases");
        let page = format!("{base}/tag/{t}");
        let assets = format!(
            r#"[{{"name":"THIRD-PARTY-NOTICES.txt","browser_download_url":"https://evil.example/n.txt"}},{{"url":"https://api.github.com/x","name":"{SETUP}","browser_download_url":"{base}/download/{t}/{SETUP}"}},{{"name":"SHA256SUMS.txt","browser_download_url":"{base}/download/{t}/SHA256SUMS.txt"}}]"#
        );
        answer_with(tag, draft, pre, body, &format!("{page:?}"), &assets)
    }

    /// A release object with `page` (`html_url`) and `assets` as given (JSON).
    fn answer_with(tag: &str, draft: &str, pre: &str, body: &str, page: &str, assets: &str) -> Vec<u8> {
        format!(
            r#"{{"url":"https://api.github.com/x","html_url":{page},"tag_name":{tag},"draft":{draft},"prerelease":{pre},"body":{body},"assets":{assets}}}"#
        )
        .into_bytes()
    }

    #[test]
    fn a_newer_release_is_kept_with_its_notes() {
        let got = outcome(Some(v("0.3.1")), Ok((200, answer(r#""v0.4.0""#, "false", "false", r#""Fixed\r\nthings""#))));
        assert_eq!(got, Checked::Newer(release("0.4.0", "Fixed\nthings")));
        let no_notes = outcome(Some(v("0.3.1")), Ok((200, answer(r#""v0.3.2""#, "false", "false", "null"))));
        assert_eq!(no_notes, Checked::Newer(release("0.3.2", "")));
    }

    /// A release with both Setups is offered by the Setup of this build's
    /// architecture; one with only the other architecture's is not.
    #[test]
    fn a_release_is_read_for_the_setup_of_this_builds_architecture() {
        let other = if SETUP == "taser-setup.exe" { "taser-setup-arm64.exe" } else { "taser-setup.exe" };
        let base = format!("https://github.com/{REPO}/releases");
        let page = format!("{:?}", format!("{base}/tag/v0.4.0"));
        let one = |name: &str| {
            format!(r#"{{"name":{name:?},"browser_download_url":{:?}}}"#, format!("{base}/download/v0.4.0/{name}"))
        };
        let check = |assets: String| {
            outcome(Some(v("0.3.1")), Ok((200, answer_with(r#""v0.4.0""#, "false", "false", "null", &page, &assets))))
        };
        let both = format!("[{},{},{}]", one(other), one(SETUP), one("SHA256SUMS.txt"));
        assert_eq!(check(both), Checked::Newer(release("0.4.0", "")));
        assert_eq!(check(format!("[{},{}]", one(other), one("SHA256SUMS.txt"))), Checked::Failed);
    }

    #[test]
    fn repository_names_follow_githubs_rules() {
        for good in ["UtkukaanSCK/Taser-Browser", "a/b", "a-b-c/x.y_z-1", "0/.git", "a/...", "a/-", "a/_"] {
            assert_eq!(Repo::parse(good).map(|r| r.as_str().to_string()), Some(good.to_string()), "{good}");
        }
        let longest = format!("{}/{}", "o".repeat(MAX_OWNER), "r".repeat(MAX_REPO));
        assert!(Repo::parse(&longest).is_some());
        let too_long_owner = format!("{}/b", "o".repeat(MAX_OWNER + 1));
        let too_long_repo = format!("a/{}", "r".repeat(MAX_REPO + 1));
        for bad in [
            "",
            "/",
            "a/",
            "/b",
            "a",
            "a/b/c",
            "a//b",
            "-a/b",
            "a-/b",
            "a--b/c",
            "a.b/c",
            "a_b/c",
            "a/.",
            "a/..",
            "a/b?c",
            "a/b#c",
            "a/b%2F",
            "a/b c",
            "a /b",
            "a/b\n",
            "a\\b/c",
            "a/b/",
            "a@b/c",
            "ı/b",
            "a/ğ",
            &too_long_owner,
            &too_long_repo,
        ] {
            assert_eq!(Repo::parse(bad), None, "{bad:?}");
        }
        let r = repo();
        assert_eq!(r.release_page(v("0.4.0")), "https://github.com/UtkukaanSCK/Taser-Browser/releases/tag/v0.4.0");
        assert_eq!(
            r.file_url(v("0.4.0"), "taser-setup.exe"),
            "https://github.com/UtkukaanSCK/Taser-Browser/releases/download/v0.4.0/taser-setup.exe"
        );
    }

    #[test]
    fn the_release_page_and_files_must_be_exactly_where_github_puts_them() {
        let now = Some(v("0.3.1"));
        let base = "https://github.com/UtkukaanSCK/Taser-Browser/releases";
        let page = format!("{base}/tag/v0.4.0");
        let setup = format!("{base}/download/v0.4.0/{SETUP}");
        let sums = format!("{base}/download/v0.4.0/SHA256SUMS.txt");
        let one = |name: &str, url: &str| format!(r#"{{"name":{name:?},"browser_download_url":{url:?}}}"#);
        let files = |setup: &str, sums: &str| format!("[{},{}]", one(SETUP, setup), one("SHA256SUMS.txt", sums));
        let check = |page: &str, assets: &str| {
            outcome(now, Ok((200, answer_with(r#""v0.4.0""#, "false", "false", "null", page, assets))))
        };
        let quoted = |text: &str| format!("{text:?}");

        // As GitHub gives them: taken, and the names kept are the page's.
        assert_eq!(check(&quoted(&page), &files(&setup, &sums)), Checked::Newer(release("0.4.0", "")));
        let renamed = "https://github.com/someone-else/new.name/releases";
        let got = check(
            &quoted(&format!("{renamed}/tag/v0.4.0")),
            &files(&format!("{renamed}/download/v0.4.0/{SETUP}"), &format!("{renamed}/download/v0.4.0/SHA256SUMS.txt")),
        );
        let moved = Repo::parse("someone-else/new.name").unwrap();
        assert_eq!(got, Checked::Newer(Release { version: v("0.4.0"), notes: String::new(), repo: moved }));
        // The files in the other order, with others around: the same.
        let shuffled = format!(
            "[{},{},{}]",
            one("x.zip", "https://evil.example/x"),
            one("SHA256SUMS.txt", &sums),
            one(SETUP, &setup)
        );
        assert_eq!(check(&quoted(&page), &shuffled), Checked::Newer(release("0.4.0", "")));

        // Release pages that are not exactly the version's, in a repository's place.
        let pages = [
            "http://github.com/UtkukaanSCK/Taser-Browser/releases/tag/v0.4.0".to_string(),
            "https://evil.example/UtkukaanSCK/Taser-Browser/releases/tag/v0.4.0".into(),
            "https://github.com.evil.example/UtkukaanSCK/Taser-Browser/releases/tag/v0.4.0".into(),
            "https://GITHUB.com/UtkukaanSCK/Taser-Browser/releases/tag/v0.4.0".into(),
            "https://github.com:443/UtkukaanSCK/Taser-Browser/releases/tag/v0.4.0".into(),
            "https://user@github.com/UtkukaanSCK/Taser-Browser/releases/tag/v0.4.0".into(),
            "https://github.com/UtkukaanSCK/Taser-Browser/releases/tag/v0.4.1".into(),
            "https://github.com/UtkukaanSCK/Taser-Browser/releases/tag/v0.3.1".into(),
            "https://github.com/UtkukaanSCK/Taser-Browser/releases/tag/0.4.0".into(),
            "https://github.com/UtkukaanSCK/Taser-Browser/releases/v0.4.0".into(),
            "https://github.com/UtkukaanSCK/Taser-Browser/releases/download/v0.4.0".into(),
            "https://github.com/UtkukaanSCK/Taser-Browser/releases/tag/v0.4.0/".into(),
            "https://github.com/UtkukaanSCK/Taser-Browser/releases/tag/v0.4.0?x=1".into(),
            "https://github.com/UtkukaanSCK/Taser-Browser/releases/tag/v0.4.0#x".into(),
            "https://github.com/UtkukaanSCK/Taser-Browser/./releases/tag/v0.4.0".into(),
            "https://github.com/UtkukaanSCK/../releases/tag/v0.4.0".into(),
            "https://github.com/UtkukaanSCK/Taser-Browser%2F/releases/tag/v0.4.0".into(),
            "https://github.com//Taser-Browser/releases/tag/v0.4.0".into(),
            "https://github.com/UtkukaanSCK/releases/tag/v0.4.0".into(),
            " https://github.com/UtkukaanSCK/Taser-Browser/releases/tag/v0.4.0".into(),
            "https://github.com/UtkukaanSCK/Taser-Browser/releases/tag/v0.4.0 ".into(),
            format!("https://github.com/{}/Taser-Browser/releases/tag/v0.4.0", "o".repeat(MAX_OWNER + 1)),
            format!("https://github.com/UtkukaanSCK/{}/releases/tag/v0.4.0", "r".repeat(MAX_REPO + 1)),
            format!("{page}{}", "x".repeat(1 << 16)),
            String::new(),
        ];
        for bad in pages {
            assert_eq!(check(&quoted(&bad), &files(&setup, &sums)), Checked::Failed, "{bad:?}");
        }
        for odd in ["null", "7", "[]"] {
            assert_eq!(check(odd, &files(&setup, &sums)), Checked::Failed, "{odd}");
        }
        let no_page =
            format!(r#"{{"tag_name":"v0.4.0","draft":false,"prerelease":false,"assets":{}}}"#, files(&setup, &sums));
        assert_eq!(outcome(now, Ok((200, no_page.into_bytes()))), Checked::Failed, "no html_url");

        // Files that are not exactly where the page's repository and the version put them.
        let other_owner = "https://github.com/someone-else/Taser-Browser/releases";
        let urls = [
            format!("https://github.com/UtkukaanSCK/Taser-Browser2/releases/download/v0.4.0/{SETUP}"),
            format!("{other_owner}/download/v0.4.0/{SETUP}"),
            format!("https://github.com/utkukaansck/Taser-Browser/releases/download/v0.4.0/{SETUP}"),
            format!("https://evil.example/UtkukaanSCK/Taser-Browser/releases/download/v0.4.0/{SETUP}"),
            format!("https://objects.githubusercontent.com/UtkukaanSCK/Taser-Browser/releases/download/v0.4.0/{SETUP}"),
            format!("http://github.com/UtkukaanSCK/Taser-Browser/releases/download/v0.4.0/{SETUP}"),
            format!("{base}/download/v0.4.1/{SETUP}"),
            format!("{base}/download/v0.3.1/{SETUP}"),
            format!("{base}/download/0.4.0/{SETUP}"),
            format!("{base}/download/v0.4.0/{SETUP}.bak"),
            format!("{base}/download/v0.4.0/Taser-Setup.exe"),
            format!("{base}/download/v0.4.0/other.exe"),
            format!("{base}/download/v0.4.0/x/{SETUP}"),
            format!("{base}/tag/v0.4.0/{SETUP}"),
            format!("{setup}?x=1"),
            format!("{setup}#x"),
            format!("{setup}/"),
            format!("{setup} "),
            format!("{setup}{}", "x".repeat(1 << 16)),
            String::new(),
        ];
        for bad in urls {
            assert_eq!(check(&quoted(&page), &files(&bad, &sums)), Checked::Failed, "setup {bad:?}");
            let bad_sums = bad.replace(SETUP, "SHA256SUMS.txt").replace("Taser-Setup.exe", "sha256sums.txt");
            assert_eq!(check(&quoted(&page), &files(&setup, &bad_sums)), Checked::Failed, "sums {bad_sums:?}");
        }
        // Each file at the other's address.
        assert_eq!(check(&quoted(&page), &files(&sums, &setup)), Checked::Failed, "swapped");
        assert_eq!(check(&quoted(&page), &files(&sums, &sums)), Checked::Failed);
        // The page in one repository, the files in another.
        let elsewhere = |file: &str| format!("{other_owner}/download/v0.4.0/{file}");
        let split = files(&elsewhere(SETUP), &elsewhere("SHA256SUMS.txt"));
        assert_eq!(check(&quoted(&page), &split), Checked::Failed);
        assert_eq!(check(&quoted(&format!("{other_owner}/tag/v0.4.0")), &files(&setup, &sums)), Checked::Failed);

        // A file missing, named twice, without an address, or no list of files.
        let sums_one = one("SHA256SUMS.txt", &sums);
        for assets in [
            format!("[{}]", one(SETUP, &setup)),
            format!("[{sums_one}]"),
            format!("[{},{},{sums_one}]", one(SETUP, &setup), one(SETUP, &setup)),
            format!("[{},{sums_one},{sums_one}]", one(SETUP, &setup)),
            format!(r#"[{{"name":"{SETUP}"}},{sums_one}]"#),
            format!(r#"[{{"name":"{SETUP}","browser_download_url":null}},{sums_one}]"#),
            format!(r#"[{{"browser_download_url":{setup:?}}},{sums_one}]"#),
            format!("[{},{sums_one}]", one("Taser-Setup.exe", &setup)),
            "[]".into(),
            "null".into(),
            "{}".into(),
            "7".into(),
        ] {
            assert_eq!(check(&quoted(&page), &assets), Checked::Failed, "{assets}");
        }
        let no_assets = format!(r#"{{"tag_name":"v0.4.0","draft":false,"prerelease":false,"html_url":{page:?}}}"#);
        assert_eq!(outcome(now, Ok((200, no_assets.into_bytes()))), Checked::Failed, "no assets");
    }

    #[test]
    fn the_same_or_an_older_release_or_none_is_not_newer() {
        for tag in [r#""v0.3.1""#, r#""v0.3.0""#, r#""v0.2.9""#] {
            let got = outcome(Some(v("0.3.1")), Ok((200, answer(tag, "false", "false", r#""x""#))));
            assert_eq!(got, Checked::NotNewer, "{tag}");
            // Its addresses are not read: odd ones still let an offer go.
            let odd = answer_with(tag, "false", "false", "null", r#""https://evil.example/""#, "[]");
            assert_eq!(outcome(Some(v("0.3.1")), Ok((200, odd))), Checked::NotNewer, "{tag}");
        }
        assert_eq!(outcome(Some(v("0.3.1")), Ok((404, b"{}".to_vec()))), Checked::NotNewer);
        // A build that is not plain x.y.z is never told of one.
        let got = outcome(None, Ok((200, answer(r#""v9.0.0""#, "false", "false", r#""x""#))));
        assert_eq!(got, Checked::NotNewer);
    }

    #[test]
    fn odd_answers_and_errors_fail() {
        let now = Some(v("0.3.1"));
        for (tag, draft, pre) in [
            (r#""v0.4.0""#, "true", "false"),
            (r#""v0.4.0""#, "false", "true"),
            (r#""v0.4.0""#, "null", "false"),
            (r#""0.4.0""#, "false", "false"),
            (r#""v0.4.0-rc1""#, "false", "false"),
            (r#""V0.4.0""#, "false", "false"),
            (r#""v0.4""#, "false", "false"),
            ("4", "false", "false"),
            ("null", "false", "false"),
        ] {
            let got = outcome(now, Ok((200, answer(tag, draft, pre, r#""x""#))));
            assert_eq!(got, Checked::Failed, "{tag} {draft} {pre}");
        }
        for body in [&b""[..], b"[]", b"not json", br#"{"draft":false,"prerelease":false}"#] {
            assert_eq!(outcome(now, Ok((200, body.to_vec()))), Checked::Failed);
        }
        let wrong_body = answer(r#""v0.4.0""#, "false", "false", "7");
        assert_eq!(outcome(now, Ok((200, wrong_body))), Checked::Failed);
        for status in [204, 301, 403, 429, 500, 503] {
            assert_eq!(outcome(now, Ok((status, Vec::new()))), Checked::Failed, "{status}");
        }
        for e in [
            NetError::Timeout,
            NetError::HostNotAllowed,
            NetError::TooLarge,
            NetError::Os { stage: "send", code: 12007 },
        ] {
            assert_eq!(outcome(now, Err(e)), Checked::Failed);
        }
    }

    #[test]
    fn notes_are_plain_bounded_text() {
        assert_eq!(clean_notes("a\r\nb\rc\td\u{0}e\u{1b}[1mf\u{7f}g\u{85}h"), "a\nbc\tde[1mfgh");
        assert_eq!(clean_notes(&"é".repeat(MAX_NOTES + 10)).chars().count(), MAX_NOTES);
        assert_eq!(clean_notes("## 0.4.0\n- **Added** `x`"), "## 0.4.0\n- **Added** `x`");
        // Invisible format and direction characters go; letters stay.
        let sly = "a\u{200B}b\u{200E}c\u{200F}d\u{202A}e\u{202E}f\u{2066}g\u{2069}h\u{2060}i\u{2064}j\u{FEFF}k\u{2028}l\u{2029}m\u{061C}n";
        assert_eq!(clean_notes(sly), "abcdefghijklmn");
        // Arabic letters stay; only the letter mark goes.
        assert_eq!(clean_notes("\u{0627}\u{061C}\u{0628}"), "\u{0627}\u{0628}");
        assert_eq!(clean_notes("ğüşİöç → ✓ 😀"), "ğüşİöç → ✓ 😀");
        // Four-byte characters are cut by bytes, and the file still fits.
        let wide = clean_notes(&"\u{1F600}".repeat(MAX_NOTES));
        assert_eq!(wide.len(), MAX_NOTES_BYTES);
        let repo = format!("{}/{}", "o".repeat(MAX_OWNER), "r".repeat(MAX_REPO));
        let file = UpdateFile { checked: u64::MAX, latest: "99999.99999.99999".into(), notes: wide, repo };
        assert!((serde_json::to_vec(&file).unwrap().len() as u64) < UpdateFile::MAX_BYTES - 64);
        // Escaped controls cannot grow the file either: they are gone.
        let escaped = clean_notes(&"\u{1}".repeat(MAX_NOTES));
        assert!(escaped.is_empty());
    }

    #[test]
    fn the_file_is_read_leniently() {
        let read = |json: &str, now: u64| {
            let mut f: UpdateFile = serde_json::from_str(json).unwrap();
            f.sanitize_at(now);
            f
        };
        let now = 1_800_000_000;
        let good = read(
            r#"{"v":1,"checked":1799990000,"latest":"0.4.0","notes":"a\r\nb","repo":"UtkukaanSCK/Taser-Browser"}"#,
            now,
        );
        let want =
            UpdateFile { checked: 1_799_990_000, latest: "0.4.0".into(), notes: "a\nb".into(), repo: REPO.into() };
        assert_eq!(good, want);
        let again: UpdateFile = serde_json::from_str(&serde_json::to_string(&good).unwrap()).unwrap();
        assert_eq!(again, good);
        // Hostile values cost only their field; the notes and the repository
        // go with a bad version, the version and the notes with a bad
        // repository.
        let bad = read(r#"{"checked":"soon","latest":"v0.4.0","notes":"x","repo":"a/b"}"#, now);
        assert_eq!(bad, UpdateFile::default());
        let bad = read(r#"{"checked":-1,"latest":["0.4.0"],"notes":7,"repo":["a/b"]}"#, now);
        assert_eq!(bad, UpdateFile::default());
        let too_long = format!(r#""a/{}""#, "r".repeat(MAX_REPO + 1));
        for repo in [
            r#""evil.example/x?""#,
            r#""a/b/c""#,
            r#""https://github.com/a/b""#,
            r#""UtkukaanSCK""#,
            r#""""#,
            "7",
            "null",
            r#"{"owner":"a"}"#,
            &too_long,
        ] {
            let json = format!(r#"{{"checked":5,"latest":"0.4.0","notes":"n","repo":{repo}}}"#);
            // Forgotten, and asked again at the next tick.
            assert_eq!(read(&json, now), UpdateFile::default(), "{repo}");
        }
        // A file from before the repository was kept: read, but it offers
        // nothing, and the next tick checks again.
        let old = read(r#"{"v":1,"checked":1799990000,"latest":"0.4.0","notes":"n"}"#, now);
        assert_eq!(old, UpdateFile::default());
        assert_eq!(old.release(Some(v("0.3.1"))), None);
        // With nothing kept, a repository alone costs only itself.
        let alone = read(r#"{"checked":5,"latest":"","repo":"a/b"}"#, now);
        assert_eq!(alone, UpdateFile { checked: 5, ..Default::default() });
        let long = read(&format!(r#"{{"latest":"0.4.0","notes":"{}","repo":"a/b"}}"#, "x".repeat(MAX_NOTES + 5)), now);
        assert_eq!(long.notes.chars().count(), MAX_NOTES);
        // A check time more than a day ahead is forgotten; a little is kept.
        assert_eq!(read(&format!(r#"{{"checked":{}}}"#, now + DAY + 1), now).checked, 0);
        assert_eq!(read(&format!(r#"{{"checked":{}}}"#, now + 60), now).checked, now + 60);
    }

    #[test]
    fn only_a_newer_kept_version_is_offered() {
        let file = UpdateFile { checked: 1, latest: "0.4.0".into(), notes: "n".into(), repo: REPO.into() };
        assert_eq!(file.release(Some(v("0.3.1"))), Some(release("0.4.0", "n")));
        let nowhere = UpdateFile { repo: String::new(), ..file.clone() };
        assert_eq!(nowhere.release(Some(v("0.3.1"))), None, "no repository, no offer");
        assert_eq!(file.release(Some(v("0.4.0"))), None, "installed since");
        assert_eq!(file.release(None), None);
        assert_eq!(UpdateFile::default().release(Some(v("0.3.1"))), None);
    }

    #[test]
    fn a_check_is_due_once_a_day_while_on() {
        let now = 1_800_000_000;
        let state = |checked, checking| State {
            checking,
            file: UpdateFile { checked, ..Default::default() },
            ..Default::default()
        };
        assert!(state(0, false).due(true, false, now), "never checked");
        assert!(state(now - DAY, false).due(true, false, now));
        assert!(!state(now - DAY + 1, false).due(true, false, now));
        assert!(!state(0, false).due(false, false, now), "switched off");
        assert!(!state(0, true).due(true, false, now), "one running");
        assert!(!state(0, false).due(true, true, now), "quitting");
        // The time is kept as a check starts: not again that day, even if
        // Taser quits before the answer (a new start reads the same file).
        let mut s = state(0, false);
        s.started(true, now);
        assert!(s.checking && !s.due(true, false, now + 60));
        let next_start = State { file: s.file.clone(), ..Default::default() };
        assert!(!next_start.due(true, false, now + 60));
        assert!(next_start.due(true, false, now + DAY));
        // So does a thread that could not start.
        let mut s = state(0, false);
        s.started(false, now);
        assert!(!s.checking && !s.due(true, false, now + 60));
        assert!(state(now + DAY, false).due(true, false, now), "the clock went back a day");
    }

    #[test]
    fn an_answer_is_recorded_unless_switched_off() {
        let now = 1_800_000_000;
        let newer = release("9.0.0", "n");
        let mut s = State::default();
        s.started(true, now);
        s.record(true, Checked::Newer(newer.clone()));
        assert!(!s.checking);
        assert_eq!(s.latest.as_ref(), Some(&newer));
        // The time is the one the check started at.
        assert_eq!(s.file, UpdateFile { checked: now, latest: "9.0.0".into(), notes: "n".into(), repo: REPO.into() });
        // A failure keeps what was known.
        s.started(true, now + 5);
        s.record(true, Checked::Failed);
        assert_eq!((s.file.checked, s.latest.as_ref()), (now + 5, Some(&newer)));
        s.started(true, now + 9);
        s.record(true, Checked::NotNewer);
        assert_eq!((s.file.checked, s.latest.as_ref(), s.file.latest.as_str()), (now + 9, None, ""));
        assert!(s.file.repo.is_empty());
        // Turned off while it ran: nothing taken in.
        s.started(true, now + 20);
        s.record(false, Checked::Newer(newer));
        assert!(!s.checking);
        assert_eq!((s.file.checked, s.latest.as_ref()), (now + 20, None));
    }

    #[test]
    fn only_a_version_newer_than_this_build_is_offered() {
        let current = Version::current().unwrap();
        let with = |version| State {
            latest: Some(Release { version, notes: String::new(), repo: repo() }),
            profile: Some(PathBuf::from("C:\\profile")),
            ..Default::default()
        };
        assert_eq!(with(v("99999.0.0")).offer(), Some(v("99999.0.0")));
        assert_eq!(with(current).offer(), None, "the same version");
        assert_eq!(with(v("0.0.0")).offer(), None, "an older one");
        assert_eq!(State::default().offer(), None);
        // No profile folder to download into: nothing is offered.
        let nowhere = State { profile: None, ..with(v("99999.0.0")) };
        assert_eq!(nowhere.offer(), None);
    }

    #[test]
    fn remembering_a_release_keeps_the_check_time() {
        let mut s = State { file: UpdateFile { checked: 42, ..Default::default() }, ..Default::default() };
        s.remember(Some(release("9.0.0", "n")));
        assert_eq!(s.file, UpdateFile { checked: 42, latest: "9.0.0".into(), notes: "n".into(), repo: REPO.into() });
        assert!(s.latest.is_some());
        s.remember(None);
        assert_eq!(s.file, UpdateFile { checked: 42, ..Default::default() });
        assert!(s.latest.is_none());
    }

    #[test]
    fn opening_empties_the_download_folder() {
        let profile = crate::store::tests::temp_dir("update-open-clean");
        let folder = profile.join(download::FOLDER);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("taser-setup-0.4.0-1.exe"), b"left from a run").unwrap();
        let _state = State::open(Some(&profile));
        assert!(folder.is_dir());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&profile);
    }

    /// `cargo test update::tests::real_check -- --ignored --nocapture` (network):
    /// GitHub's answer for the latest release passes as it is.
    #[test]
    #[ignore = "asks GitHub for the latest release"]
    fn real_check() {
        let (status, body) = ask(None).unwrap();
        assert_eq!(status, 200);
        let release = read_release(&body, Some(Version([0, 0, 0]))).unwrap().unwrap();
        println!("{} in {}", release.version, release.repo.as_str());
    }

    #[test]
    fn only_github_api_is_asked() {
        let t = crate::net::parse_https(RELEASES_URL).unwrap();
        assert_eq!(t.host, "api.github.com");
        // By the repository's number, which is never reused, not by names.
        let id = t.path.strip_prefix("/repositories/").and_then(|p| p.strip_suffix("/releases/latest"));
        assert!(id.is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())), "{}", t.path);
        assert!(API_HOSTS.contains(&t.host.as_str()));
        assert_eq!(API_HOSTS.len(), 1);
    }
}
