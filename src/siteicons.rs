//! Site icons for the new tab page: the small logo of a site, kept so the
//! page's tiles can show it instead of a letter.
//!
//! - Nothing is fetched, here or by the page. An icon is one WebView2 already
//!   gave a tab Taser showed (`PageEvent::Favicon`, the PNG the strip draws
//!   too); this only remembers it by site, the key the tiles use
//!   (`history::site_of`: the host with its port, `www.` dropped).
//! - `site-icons.json` is `{"v":1,"icons":[{"site","png"}]}`, the oldest
//!   site first; `png` is the PNG as base64. At most 300 sites, each icon at
//!   most 16 KiB of PNG, the file at most 4 MiB: when they do not all fit the
//!   most recently seen sites stay. Seeing a site's icon again makes it the
//!   newest.
//! - What is read back is untrusted: every entry is checked again (a site
//!   name of the shape `site_of` gives, a base64 payload of at most 16 KiB
//!   that is a PNG by its signature and header, nothing else), a bad one is
//!   dropped and the rest is kept; a file that is not a JSON object with a
//!   `"v"`, or is over the limit, is set aside (`store`).
//! - A private window's icons are never recorded (`record`): the file would
//!   say which sites it went to.
//! - Clearing history clears the icons too (`App::clear_history`). Deleting
//!   one history entry leaves its icon, which says no more than the entry.
//!   The wipe also deletes the file's `.bak` and `.corrupt` copies
//!   (`store::remove_copies`), which would otherwise keep the icons.
//! - All file work happens on one background thread, started by `preload`:
//!   the read, the encoding and the writes. New icons are written 2 s after
//!   the first of them (and at exit); seeing a known icon again only changes
//!   the order, which is written along with the next change and at exit. A
//!   site whose icon was recorded already in this run and changes again (a
//!   badge) only updates the copy in memory: it is written at most once a
//!   minute, with the next write, or at exit.
//!   Nothing on the UI thread waits for the file except the exit flush.

use crate::native::{PNG_DATA_PREFIX, png_data_url};
use crate::store::{Answer, Store, Stored};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

pub const FILE: &str = "site-icons.json";
/// Most sites kept.
pub const MAX_SITES: usize = 300;
/// Largest icon kept, as PNG bytes (before base64).
pub const MAX_ICON_BYTES: usize = 16 * 1024;
/// Larger files are not read and not written.
pub const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Longest site name kept: a host of 253 bytes, `:` and a port.
const MAX_SITE_BYTES: usize = 259;
/// Characters of base64 for `MAX_ICON_BYTES` bytes.
const MAX_PAYLOAD: usize = MAX_ICON_BYTES.div_ceil(3) * 4;
/// What an entry takes in the file besides its two strings:
/// `{"site":"","png":""},`.
const ENTRY_FRAME: usize = 21;
/// Room for `{"v":1,"icons":[]}` and a margin.
const FILE_FRAME: usize = 64;
/// What the entries may add up to: `MAX_FILE_BYTES` less the file's frame.
const BUDGET: usize = MAX_FILE_BYTES as usize - FILE_FRAME;
/// New icons are written this long after the first of them.
const FLUSH_EVERY: Duration = Duration::from_secs(2);
/// A site whose icon was seen already in this run and changes (a page that
/// puts a badge on it) is written at most this often.
const CHURN_EVERY: Duration = Duration::from_secs(60);
/// Sites remembered as seen in this run, at most (then the memory restarts).
const MAX_SEEN: usize = 1000;

// ------------------------------------------------------------------ file

/// One site's icon, as kept in memory and in the file.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Icon {
    /// The site, lowercase (`clean_site`).
    site: String,
    /// The PNG as standard base64 with padding: what follows
    /// `PNG_DATA_PREFIX` in the `data:` URL.
    png: String,
}

impl Icon {
    /// The icon of `site` from `payload` (the base64 after the prefix), or
    /// None if either is not fit to keep.
    fn new(site: &str, payload: &str) -> Option<Icon> {
        Some(Icon { site: clean_site(site)?, png: canonical_png(payload)? })
    }

    /// Bytes the icon takes in the file.
    fn encoded_len(&self) -> usize {
        self.site.len() + self.png.len() + ENTRY_FRAME
    }
}

/// A site name as kept: what `history::site_of` gives for a web address (a
/// host, maybe with a port), lowercase, and nothing that could be more than
/// that: no controls, spaces, quotes, slashes, `?`, `#`, `@` or non-ASCII.
fn clean_site(site: &str) -> Option<String> {
    let fit = !site.is_empty()
        && site.len() <= MAX_SITE_BYTES
        && site.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\' | b'/' | b'?' | b'#' | b'@'));
    fit.then(|| site.to_ascii_lowercase())
}

/// `payload` as base64 again, if it is a PNG of at most `MAX_ICON_BYTES`
/// that `native::png_data_url` accepts (signature, header, side).
fn canonical_png(payload: &str) -> Option<String> {
    if payload.len() > MAX_PAYLOAD {
        return None;
    }
    let bytes = crate::extensions::base64_decode(payload)?;
    if bytes.len() > MAX_ICON_BYTES {
        return None;
    }
    png_data_url(&bytes)?.strip_prefix(PNG_DATA_PREFIX).map(str::to_string)
}

#[derive(Serialize, Deserialize, Default, Debug)]
#[serde(default)]
struct IconFile {
    #[serde(deserialize_with = "lenient")]
    icons: Vec<Icon>,
}

/// The entries of an array, each read on its own: one that is not an icon (a
/// number, `null`, a wrong field type) is skipped, not fatal to the file.
fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Icon>, D::Error> {
    let raw = Vec::<serde_json::Value>::deserialize(d)?;
    Ok(raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

impl Stored for IconFile {
    const NAME: &'static str = FILE;
    const MAX_BYTES: u64 = MAX_FILE_BYTES;

    fn sanitize(&mut self) {
        self.icons = keep(std::mem::take(&mut self.icons));
    }
}

/// The entries of a file that may stay, oldest first: each checked, a site
/// once (its newest entry), and the newest of them within `MAX_SITES` and
/// `BUDGET`. Only as many are looked at as can stay.
fn keep(raw: Vec<Icon>) -> Vec<Icon> {
    let mut seen = HashSet::new();
    let mut kept = Vec::new();
    let mut bytes = 0;
    for icon in raw.into_iter().rev() {
        let (Some(site), Some(png)) = (clean_site(&icon.site), canonical_png(&icon.png)) else { continue };
        if !seen.insert(site.clone()) {
            continue;
        }
        let icon = Icon { site, png };
        if kept.len() >= MAX_SITES || bytes + icon.encoded_len() > BUDGET {
            break;
        }
        bytes += icon.encoded_len();
        kept.push(icon);
    }
    kept.reverse();
    kept
}

/// Drops the oldest icons until the rest fits `MAX_SITES` and `BUDGET`.
fn trim(icons: &mut Vec<Arc<Icon>>) {
    let mut bytes: usize = icons.iter().map(|i| i.encoded_len()).sum();
    let mut drop = 0;
    while let Some(oldest) = icons.get(drop) {
        if icons.len() - drop <= MAX_SITES && bytes <= BUDGET {
            break;
        }
        bytes -= oldest.encoded_len();
        drop += 1;
    }
    icons.drain(..drop);
}

// ----------------------------------------------------------------- state

/// What the file thread is asked to do.
enum Job {
    /// Write these icons, replacing the file's.
    Write(Vec<Arc<Icon>>),
    /// Write an empty file, and leave no copy of what it replaces (`.bak`...).
    Wipe,
    /// Say so when everything before is on disk.
    Flush(Answer),
}

/// How far memory is from the file, least to most.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Dirty {
    #[default]
    Clean,
    /// Only the order differs (a known icon was seen again).
    Order,
    /// The icon of a site seen in this run changed: written at most once a
    /// minute (`CHURN_EVERY`), with the next other write, and at exit.
    Churn,
    /// An icon was added, or changed for a site not seen in this run yet.
    Content,
}

type Waker = Box<dyn FnOnce() + Send>;

#[derive(Default)]
pub struct SiteIcons {
    /// The data folder; None: kept in memory only.
    dir: Option<PathBuf>,
    /// Oldest first.
    icons: Vec<Arc<Icon>>,
    /// The file thread's queue; None before `preload`, and without a thread.
    jobs: Option<mpsc::Sender<Job>>,
    /// The file as the thread read it.
    loading: Option<mpsc::Receiver<Vec<Arc<Icon>>>>,
    /// Called (on the file thread) once the read is ready to `poll`.
    waker: Option<Waker>,
    started: bool,
    loaded: bool,
    /// Everything was cleared before the file was merged: what it holds goes.
    cleared: bool,
    /// The tiles drawn meanwhile are out of date (`take_redraw`).
    redraw: bool,
    /// Counts the changes to what `get` answers (the bookmarks bar draws
    /// again after one).
    revision: u64,
    dirty: Dirty,
    /// The sites whose icon was recorded in this run.
    seen: HashSet<String>,
    /// When the icons were last handed to the file thread.
    last_write: Option<Instant>,
    /// When the changes are due to be written.
    pub due: Option<Instant>,
}

impl SiteIcons {
    /// Icons kept in `dir` (nothing is read until `preload`).
    pub fn new(dir: Option<&Path>) -> Self {
        Self { dir: dir.map(Path::to_path_buf), ..Self::default() }
    }

    /// Called from the file thread once the read can be `poll`ed (set it
    /// before `preload`).
    pub fn on_loaded(&mut self, waker: impl FnOnce() + Send + 'static) {
        self.waker = Some(Box::new(waker));
    }

    /// Starts the file thread, which reads the file first (once).
    pub fn preload(&mut self) {
        if std::mem::replace(&mut self.started, true) {
            return;
        }
        let Some(dir) = self.dir.clone() else {
            self.loaded = true;
            return;
        };
        let (jobs_tx, jobs_rx) = mpsc::channel();
        let (loaded_tx, loaded_rx) = mpsc::channel();
        let wake = self.waker.take();
        let spawned = std::thread::Builder::new().name("xb-icons".into()).spawn(move || {
            work(&dir, &jobs_rx, &loaded_tx, wake);
        });
        match spawned {
            Ok(_) => {
                self.jobs = Some(jobs_tx);
                self.loading = Some(loaded_rx);
            }
            // Without the file nothing may overwrite it: memory only.
            Err(e) => {
                log!("no site icons thread ({e}); icons are kept in memory only");
                self.loaded = true;
            }
        }
    }

    /// Takes the read file if it is ready (never waits).
    pub fn poll(&mut self) {
        let Some(rx) = &self.loading else { return };
        match rx.try_recv() {
            Ok(icons) => {
                self.loading = None;
                self.merge(icons);
            }
            Err(mpsc::TryRecvError::Empty) => {}
            // The thread died reading: what this run has is all there is.
            Err(mpsc::TryRecvError::Disconnected) => {
                self.loading = None;
                self.merge(Vec::new());
            }
        }
    }

    /// Waits at most `timeout` for the read (the exit flush, and tests).
    fn wait_loaded(&mut self, timeout: Duration) -> bool {
        self.preload();
        if let Some(rx) = &self.loading {
            match rx.recv_timeout(timeout) {
                Ok(icons) => {
                    self.loading = None;
                    self.merge(icons);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.loading = None;
                    self.merge(Vec::new());
                }
            }
        }
        self.loaded
    }

    /// Puts the file's icons before the ones this run saw meanwhile, which
    /// are newer, and which win for a site in both.
    fn merge(&mut self, from_file: Vec<Arc<Icon>>) {
        self.loaded = true;
        self.redraw = true;
        self.revision += 1;
        if std::mem::take(&mut self.cleared) {
            // Cleared since the start: the clear's empty file is queued
            // behind the read, and what the file held stays gone.
            return;
        }
        let mine = std::mem::take(&mut self.icons);
        let mut all: Vec<Arc<Icon>> =
            from_file.into_iter().filter(|old| !mine.iter().any(|i| i.site == old.site)).collect();
        all.extend(mine);
        trim(&mut all);
        self.icons = all;
    }

    /// True once after the icons changed under the tiles already drawn (the
    /// file was merged, or everything was cleared).
    pub fn take_redraw(&mut self) -> bool {
        std::mem::take(&mut self.redraw)
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The `data:` URL of `site`'s icon, if one is kept.
    pub fn get(&self, site: &str) -> Option<String> {
        let site = clean_site(site)?;
        let icon = self.icons.iter().rev().find(|i| i.site == site)?;
        Some(format!("{PNG_DATA_PREFIX}{}", icon.png))
    }

    /// Sites with an icon kept.
    #[cfg(any(test, feature = "selftest"))]
    pub fn len(&self) -> usize {
        self.icons.len()
    }

    /// Keeps `icon` (a `data:image/png;base64,` URL, as the tab got it) for
    /// `site`, as the newest. Nothing from a `private` window is kept, and
    /// nothing that is not fit to keep (`Icon::new`).
    pub fn record(&mut self, private: bool, site: &str, icon: &str) {
        self.record_at(Instant::now(), private, site, icon);
    }

    /// `record` at time `now` (a test's clock).
    fn record_at(&mut self, now: Instant, private: bool, site: &str, icon: &str) {
        if private {
            return;
        }
        let Some(new) = icon.strip_prefix(PNG_DATA_PREFIX).and_then(|payload| Icon::new(site, payload)) else {
            return;
        };
        let seen_before = self.note_seen(&new.site);
        let at = self.icons.iter().position(|i| i.site == new.site);
        if let Some(at) = at {
            if self.icons[at].png == new.png {
                // Seen again: the newest, written along with the next change.
                if at + 1 < self.icons.len() {
                    let same = self.icons.remove(at);
                    self.icons.push(same);
                    self.dirty = self.dirty.max(Dirty::Order);
                }
                return;
            }
            self.icons.remove(at);
        }
        self.icons.push(Arc::new(new));
        trim(&mut self.icons);
        self.revision += 1;
        // A page that keeps changing its icon (an unread badge) must not
        // rewrite the file every time: the memory has the latest, the file
        // gets it later.
        let (kind, due) = if seen_before {
            let quiet = self.last_write.map_or(now, |w| w + CHURN_EVERY);
            (Dirty::Churn, (now + FLUSH_EVERY).max(quiet))
        } else {
            (Dirty::Content, now + FLUSH_EVERY)
        };
        self.dirty = self.dirty.max(kind);
        self.due = Some(self.due.map_or(due, |d| d.min(due)));
    }

    /// Notes that `site`'s icon was recorded in this run; true if it already was.
    fn note_seen(&mut self, site: &str) -> bool {
        if self.seen.len() >= MAX_SEEN && !self.seen.contains(site) {
            self.seen.clear();
        }
        !self.seen.insert(site.to_string())
    }

    /// Forgets every icon, and empties the file and its copies (queued
    /// behind the read; it never waits for it).
    pub fn clear(&mut self) {
        self.preload();
        self.cleared = !self.loaded;
        self.redraw = true;
        self.revision += 1;
        self.icons.clear();
        self.seen.clear();
        self.dirty = Dirty::Clean;
        self.due = None;
        self.send(Job::Wipe);
    }

    /// Where the file is (None without a data folder).
    #[cfg(feature = "selftest")]
    pub fn path(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(FILE))
    }

    fn send(&self, job: Job) {
        if let Some(jobs) = &self.jobs {
            // A thread that is gone cannot write: nothing more to do.
            let _ = jobs.send(job);
        }
    }

    pub fn flush_if_due(&mut self, now: Instant) {
        self.poll();
        if self.due.is_some_and(|due| due <= now) {
            self.write_pending(now);
        }
    }

    /// Hands the icons to the file thread (after the read: it would replace
    /// the file's icons with only this run's).
    fn write_pending(&mut self, now: Instant) {
        if !self.loaded {
            self.preload();
            self.due = Some(now + FLUSH_EVERY);
            return;
        }
        self.due = None;
        if std::mem::take(&mut self.dirty) != Dirty::Clean {
            self.last_write = Some(now);
            self.send(Job::Write(self.icons.clone()));
        }
    }

    /// Writes what is not written yet and waits (at most `timeout`, the read
    /// included) until it is on disk. False on timeout, or if the last write
    /// or a wipe failed. With nothing to write it never starts (or waits for)
    /// the read.
    pub fn flush_now(&mut self, timeout: Duration) -> bool {
        let start = Instant::now();
        self.poll();
        if self.dirty != Dirty::Clean {
            if !self.loaded && !self.wait_loaded(timeout) {
                return false;
            }
            self.write_pending(Instant::now());
        }
        let (done_tx, done_rx) = mpsc::channel();
        self.on_written(Answer::new(move |ok| {
            // The waiter may have given up.
            let _ = done_tx.send(ok);
        }));
        done_rx.recv_timeout(timeout.saturating_sub(start.elapsed())) == Ok(true)
    }

    /// Gives `answer`, without waiting, whether what the file was handed so
    /// far (a wipe included) is on disk.
    pub fn on_written(&self, answer: Answer) {
        match &self.jobs {
            // A thread that is gone drops the job and the answer with it: no.
            Some(_) => self.send(Job::Flush(answer)),
            // Never started, or no folder: nothing was to be written. Else no
            // thread could start, and the file is as it was.
            None => answer.send(!self.started || self.dir.is_none()),
        }
    }
}

/// What the icon file holds, as far as the file thread's writes went.
#[derive(Clone, Copy, PartialEq)]
enum OnDisk {
    Current,
    /// The last write failed.
    Stale,
    /// A wipe did not get through: the file or a copy of it may still hold
    /// what was cleared. The next write is a wipe too.
    NotWiped,
}

/// The file thread: reads the file and hands the icons over, then writes
/// what it is sent until its owner is gone.
fn work(dir: &Path, jobs: &mpsc::Receiver<Job>, loaded: &mpsc::Sender<Vec<Arc<Icon>>>, wake: Option<Waker>) {
    let mut file = Store::<IconFile>::new(dir);
    let icons = file.load().value.icons.into_iter().map(Arc::new).collect();
    let _ = loaded.send(icons);
    if let Some(wake) = wake {
        wake();
    }
    let mut on_disk = OnDisk::Current;
    while let Ok(first) = jobs.recv() {
        // Everything queued meanwhile: a write is dropped when a later write
        // or wipe replaces it, and a flush is answered after all of it.
        let batch: Vec<Job> = std::iter::once(first).chain(jobs.try_iter()).collect();
        let last = batch.iter().rposition(|job| matches!(job, Job::Write(_) | Job::Wipe));
        let mut flushes = Vec::new();
        for (i, job) in batch.into_iter().enumerate() {
            match job {
                // Written on this thread, so that a failure is known here.
                Job::Write(icons) if Some(i) == last => {
                    let new = IconFile { icons: icons.iter().map(|i| (**i).clone()).collect() };
                    let owed = on_disk == OnDisk::NotWiped;
                    let written = if owed { file.wipe_with(&new) } else { file.save_now(&new) };
                    on_disk = match written {
                        Ok(()) => OnDisk::Current,
                        Err(e) => {
                            log!("cannot write {FILE}: {e}");
                            if owed { OnDisk::NotWiped } else { OnDisk::Stale }
                        }
                    };
                }
                Job::Write(_) => {}
                Job::Wipe => {
                    on_disk = match file.wipe_with(&IconFile::default()) {
                        Ok(()) => OnDisk::Current,
                        Err(e) => {
                            log!("cannot empty {FILE}: {e}");
                            OnDisk::NotWiped
                        }
                    };
                }
                Job::Flush(answer) => flushes.push(answer),
            }
        }
        for answer in flushes {
            answer.send(on_disk == OnDisk::Current);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store;
    use crate::store::tests::temp_dir;

    /// A PNG of `len` bytes: signature and header of a 16 x 16 image, then
    /// `seed`s (nothing here decodes it).
    fn png(len: usize, seed: u8) -> Vec<u8> {
        let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        v.extend_from_slice(b"IHDR");
        v.extend_from_slice(&16u32.to_be_bytes());
        v.extend_from_slice(&16u32.to_be_bytes());
        v.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        v.resize(len, seed);
        v
    }

    /// Standard base64 with padding.
    fn b64(bytes: &[u8]) -> String {
        const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            for i in 0..4 {
                out.push(if i <= chunk.len() { ABC[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
            }
        }
        out
    }

    /// The `data:` URL of a PNG of `len` bytes made from `seed`.
    fn url(len: usize, seed: u8) -> String {
        format!("{PNG_DATA_PREFIX}{}", b64(&png(len, seed)))
    }

    fn sites(icons: &SiteIcons) -> Vec<&str> {
        icons.icons.iter().map(|i| i.site.as_str()).collect()
    }

    /// The file's text, as `Store` writes it.
    fn file_of(icons: &[Icon]) -> String {
        let value = serde_json::json!({ "v": 1, "icons": icons });
        value.to_string()
    }

    fn load(dir: &Path) -> (Vec<Icon>, store::Source) {
        let loaded = Store::<IconFile>::new(dir).load();
        (loaded.value.icons, loaded.source)
    }

    fn good(site: &str, seed: u8) -> Icon {
        Icon::new(site, url(40, seed).strip_prefix(PNG_DATA_PREFIX).unwrap()).unwrap()
    }

    #[test]
    fn an_icon_is_a_png_of_at_most_16_kib() {
        let mut icons = SiteIcons::default();
        icons.record(false, "a.com", &url(MAX_ICON_BYTES, 1));
        icons.record(false, "b.com", &url(MAX_ICON_BYTES + 1, 2));
        assert_eq!(sites(&icons), ["a.com"], "16 KiB stays, one byte more does not");
        // Not a PNG: right prefix and base64, wrong bytes.
        let text = format!("{PNG_DATA_PREFIX}{}", b64(b"GIF89a, not a png at all, only a long text"));
        icons.record(false, "c.com", &text);
        // A header with a side over what the strip accepts.
        let mut big_side = png(64, 0);
        big_side[16..20].copy_from_slice(&4096u32.to_be_bytes());
        icons.record(false, "d.com", &format!("{PNG_DATA_PREFIX}{}", b64(&big_side)));
        // Other shapes of address.
        icons.record(false, "e.com", &url(40, 3).replace("image/png", "image/svg+xml"));
        icons.record(false, "f.com", "https://f.com/favicon.ico");
        icons.record(false, "g.com", PNG_DATA_PREFIX);
        icons.record(false, "h.com", &format!("{PNG_DATA_PREFIX}not base64 !"));
        assert_eq!(sites(&icons), ["a.com"]);
        assert_eq!((icons.dirty, icons.due.is_some()), (Dirty::Content, true));
    }

    #[test]
    fn a_site_is_a_host_with_maybe_a_port() {
        let mut icons = SiteIcons::default();
        let longest = "a".repeat(MAX_SITE_BYTES);
        for ok in ["example.com", "Example.COM", "h:8080", "[::1]:80", "127.0.0.1:5000", longest.as_str()] {
            icons.record(false, ok, &url(40, 1));
        }
        assert_eq!(icons.len(), 5, "the second is the first site");
        assert!(icons.get("EXAMPLE.com").is_some_and(|u| u == url(40, 1)), "looked up as it is kept");
        let too_long = "a".repeat(MAX_SITE_BYTES + 1);
        for bad in ["", " ", "a b", "a/b", "a?b", "a#b", "u@h", "a\"b", "a\\b", "a\nb", "é.com", too_long.as_str()] {
            icons.record(false, bad, &url(40, 2));
        }
        assert_eq!(icons.len(), 5, "none of the bad ones");
        assert_eq!(icons.get("a b"), None);
    }

    #[test]
    fn at_most_300_sites_and_the_newest_stay() {
        let mut icons = SiteIcons::default();
        for i in 0..MAX_SITES + 25 {
            icons.record(false, &format!("s{i}.com"), &url(40, 1));
        }
        assert_eq!(icons.len(), MAX_SITES);
        assert_eq!(icons.get("s0.com"), None);
        assert_eq!(icons.get("s24.com"), None);
        assert!(icons.get("s25.com").is_some() && icons.get("s324.com").is_some());
        assert_eq!(sites(&icons)[0], "s25.com");
    }

    #[test]
    fn the_file_stays_within_4_mib_whatever_the_icons_weigh() {
        let dir = temp_dir("icons-bytes");
        let mut icons = SiteIcons::new(Some(&dir));
        icons.preload();
        assert!(icons.wait_loaded(Duration::from_secs(5)));
        // 300 icons of 16 KiB would be 6.5 MB of base64.
        for i in 0..MAX_SITES {
            icons.record(false, &format!("s{i}.com"), &url(MAX_ICON_BYTES, i as u8));
        }
        let kept = icons.len();
        assert!((100..MAX_SITES).contains(&kept), "{kept} kept: the budget, not the count, ends it");
        assert_eq!(icons.get("s0.com"), None, "the oldest went");
        assert!(icons.get("s299.com").is_some(), "the newest stayed");
        assert!(icons.flush_now(Duration::from_secs(10)));
        let size = std::fs::metadata(dir.join(FILE)).unwrap().len();
        assert!(size <= MAX_FILE_BYTES, "{size} bytes");
        // The same in the file, and read back whole (not set aside).
        let (back, source) = load(&dir);
        assert_eq!((back.len(), source), (kept, store::Source::File));
        assert!(!dir.join(format!("{FILE}.corrupt")).exists());
        // The sizes the budget counts are the file's.
        let body: usize = back.iter().map(Icon::encoded_len).sum();
        assert!(file_of(&back).len() <= body + FILE_FRAME, "{} vs {body}", file_of(&back).len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_site_seen_again_is_the_newest_and_a_changed_icon_replaces_the_old() {
        let mut icons = SiteIcons::default();
        for site in ["a.com", "b.com", "c.com"] {
            icons.record(false, site, &url(40, 1));
        }
        icons.due = None;
        icons.dirty = Dirty::Clean;
        icons.record(false, "a.com", &url(40, 1));
        assert_eq!(sites(&icons), ["b.com", "c.com", "a.com"]);
        assert_eq!(
            (icons.dirty, icons.due.is_none()),
            (Dirty::Order, true),
            "an order change is not written by itself"
        );
        // Already the newest: nothing changes.
        icons.dirty = Dirty::Clean;
        icons.record(false, "a.com", &url(40, 1));
        assert_eq!(icons.dirty, Dirty::Clean);
        // Another icon for the site: replaced and newest at once.
        icons.record(false, "b.com", &url(40, 9));
        assert_eq!(sites(&icons), ["c.com", "a.com", "b.com"]);
        assert_eq!(icons.get("b.com"), Some(url(40, 9)));
        assert_eq!(icons.dirty, Dirty::Churn, "b.com was seen in this run: its change is not written at once");
        // The same for a site that is new in this run.
        icons.record(false, "d.com", &url(40, 1));
        assert_eq!((icons.dirty, icons.due.is_some()), (Dirty::Content, true));
        // A site seen again outlives newer ones when the cap is reached.
        for i in 0..MAX_SITES - 4 {
            icons.record(false, &format!("n{i}.com"), &url(40, 1));
        }
        icons.record(false, "c.com", &url(40, 1));
        icons.record(false, "last.com", &url(40, 1));
        assert!(icons.get("c.com").is_some() && icons.get("a.com").is_none() && icons.get("b.com").is_some());
        assert_eq!(icons.len(), MAX_SITES);
    }

    #[test]
    fn the_order_survives_the_file() {
        let dir = temp_dir("icons-order");
        let mut icons = SiteIcons::new(Some(&dir));
        icons.preload();
        for site in ["a.com", "b.com", "c.com"] {
            icons.record(false, site, &url(40, 1));
        }
        icons.record(false, "a.com", &url(40, 1));
        assert!(icons.flush_now(Duration::from_secs(5)));
        let (back, _) = load(&dir);
        assert_eq!(back.iter().map(|i| i.site.as_str()).collect::<Vec<_>>(), ["b.com", "c.com", "a.com"]);
        // A fresh start gets them in that order, and what it sees meanwhile
        // is newer than what the file has.
        let mut fresh = SiteIcons::new(Some(&dir));
        fresh.record(false, "b.com", &url(40, 7));
        fresh.preload();
        assert!(fresh.wait_loaded(Duration::from_secs(5)));
        assert_eq!(sites(&fresh), ["c.com", "a.com", "b.com"]);
        assert_eq!(fresh.get("b.com"), Some(url(40, 7)));
        assert!(fresh.take_redraw() && !fresh.take_redraw());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hostile_file_reads_as_empty_or_partial() {
        let dir = temp_dir("icons-hostile");
        let file = dir.join(FILE);
        let a = good("a.com", 1);
        let ok = serde_json::to_value(&a).unwrap();
        // Not a file of ours at all: set aside, read as empty.
        for (name, text) in [
            ("bad v: zero", format!(r#"{{"v":0,"icons":[{ok}]}}"#)),
            ("bad v: text", format!(r#"{{"v":"1","icons":[{ok}]}}"#)),
            ("bad v: negative", format!(r#"{{"v":-1,"icons":[{ok}]}}"#)),
            ("no v", format!(r#"{{"icons":[{ok}]}}"#)),
            ("an array", format!("[{ok}]")),
            ("icons not a list", r#"{"v":1,"icons":"x"}"#.to_string()),
            ("not json", "\u{0}\u{0}garbage".to_string()),
            ("torn", format!(r#"{{"v":1,"icons":[{ok},"#)),
            ("over the limit", format!(r#"{{"v":1,"pad":"{}"}}"#, "x".repeat(MAX_FILE_BYTES as usize))),
        ] {
            std::fs::write(&file, &text).unwrap();
            let (icons, source) = load(&dir);
            assert!(icons.is_empty() && source == store::Source::Default, "{name}: {icons:?}");
            assert!(dir.join(format!("{FILE}.corrupt")).exists(), "{name} is kept for inspection");
            let _ = std::fs::remove_file(dir.join(format!("{FILE}.corrupt")));
        }
        // Entries that are not fit are dropped one by one, the rest stays.
        let gif = b64(b"GIF89a, not a png at all, only a long text");
        let huge = b64(&png(MAX_ICON_BYTES + 1, 1));
        let entries = [
            serde_json::json!({"site": "bad.com", "png": gif}),
            serde_json::json!({"site": "huge.com", "png": huge}),
            serde_json::json!({"site": "a/b", "png": a.png}),
            serde_json::json!({"site": "x".repeat(MAX_SITE_BYTES + 1), "png": a.png}),
            serde_json::json!({"site": "no-png.com"}),
            serde_json::json!({"site": 5, "png": a.png}),
            serde_json::json!({"site": "data.com", "png": format!("{PNG_DATA_PREFIX}{}", a.png)}),
            serde_json::json!(null),
            serde_json::json!(7),
            serde_json::json!("a string"),
            ok.clone(),
            serde_json::json!({"site": "B.com", "png": good("b.com", 2).png, "extra": [1, 2]}),
        ];
        let text = serde_json::json!({"v": 1, "icons": entries}).to_string();
        std::fs::write(&file, text).unwrap();
        let (icons, source) = load(&dir);
        assert_eq!(source, store::Source::File);
        assert_eq!(icons.iter().map(|i| i.site.as_str()).collect::<Vec<_>>(), ["a.com", "b.com"]);
        // A newer version is read as far as it parses.
        std::fs::write(&file, format!(r#"{{"v":2,"icons":[{ok}],"new":true}}"#)).unwrap();
        assert_eq!(load(&dir).0, std::slice::from_ref(&a));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_with_too_much_keeps_the_newest_and_a_site_once() {
        let dir = temp_dir("icons-many");
        let mut entries: Vec<Icon> = (0..MAX_SITES + 50).map(|i| good(&format!("s{i}.com"), 1)).collect();
        // The same site twice: its later entry counts, in its later place.
        entries.push(good("s340.com", 5));
        std::fs::write(dir.join(FILE), file_of(&entries)).unwrap();
        let (icons, _) = load(&dir);
        assert_eq!(icons.len(), MAX_SITES);
        assert_eq!(icons.last().map(|i| i.site.as_str()), Some("s340.com"));
        assert_eq!(icons.last().map(|i| i.png.clone()), Some(good("s340.com", 5).png));
        assert_eq!(icons.iter().filter(|i| i.site == "s340.com").count(), 1);
        assert_eq!(icons[0].site, "s50.com", "the oldest ones went");
        // Over the byte budget: 16 KiB icons, a file just under the limit.
        let big = Icon::new("big.com", &b64(&png(MAX_ICON_BYTES, 1))).unwrap();
        let many: Vec<Icon> = (0..190).map(|i| Icon { site: format!("b{i}.com"), ..big.clone() }).collect();
        let text = file_of(&many);
        assert!((text.len() as u64) < MAX_FILE_BYTES, "{} bytes", text.len());
        std::fs::write(dir.join(FILE), &text).unwrap();
        assert_eq!(load(&dir).0.len(), 190);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_private_window_leaves_nothing() {
        let dir = temp_dir("icons-private");
        let mut icons = SiteIcons::new(Some(&dir));
        icons.preload();
        assert!(icons.wait_loaded(Duration::from_secs(5)));
        icons.record(true, "secret.example", &url(40, 1));
        assert_eq!(icons.len(), 0);
        assert_eq!((icons.dirty, icons.due.is_none()), (Dirty::Clean, true), "nothing is due");
        assert_eq!(icons.get("secret.example"), None);
        assert!(icons.flush_now(Duration::from_secs(5)));
        assert!(!dir.join(FILE).exists(), "no file");
        // A normal window's icon of another site is written, and only that.
        icons.record(false, "open.example", &url(40, 2));
        assert!(icons.flush_now(Duration::from_secs(5)));
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(text.contains("open.example") && !text.contains("secret.example"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn icons_are_written_after_a_pause_and_off_this_thread() {
        let dir = temp_dir("icons-debounce");
        let mut icons = SiteIcons::new(Some(&dir));
        icons.preload();
        icons.record(false, "a.com", &url(40, 1));
        let due = icons.due.expect("a new icon is due to be written");
        // Before the time: nothing.
        icons.flush_if_due(due - Duration::from_millis(1));
        assert!(icons.due.is_some());
        assert!(!dir.join(FILE).exists());
        // At the time (once the file was read): handed to the file thread.
        assert!(icons.wait_loaded(Duration::from_secs(5)));
        icons.flush_if_due(due);
        assert_eq!((icons.due, icons.dirty), (None, Dirty::Clean));
        assert!(icons.flush_now(Duration::from_secs(5)));
        assert_eq!(load(&dir).0, [good("a.com", 1)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clearing_forgets_the_icons_and_what_the_file_held() {
        let dir = temp_dir("icons-clear");
        std::fs::write(dir.join(FILE), file_of(&[good("old.com", 1)])).unwrap();
        let mut icons = SiteIcons::new(Some(&dir));
        icons.preload();
        icons.record(false, "run.com", &url(40, 2));
        // Cleared before the file was merged, and an icon seen after it.
        icons.clear();
        assert_eq!((icons.len(), icons.due), (0, None));
        icons.record(false, "after.com", &url(40, 3));
        assert!(icons.wait_loaded(Duration::from_secs(5)));
        assert_eq!(sites(&icons), ["after.com"], "the file's icon stayed gone");
        assert!(icons.flush_now(Duration::from_secs(5)));
        assert_eq!(load(&dir).0, [good("after.com", 3)]);
        let copy = |suffix: &str| dir.join(format!("{FILE}{suffix}"));
        assert!(!copy(".bak").exists(), "no copy of the file the clear replaced");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The store copies the file to `.bak` before a run's first save: what a
    /// clear must not leave behind (nor a `.corrupt` or `.bak.tmp` of it).
    #[test]
    fn clearing_leaves_no_copy_of_the_icons_on_disk() {
        let dir = temp_dir("icons-clear-copies");
        let copy = |suffix: &str| dir.join(format!("{FILE}{suffix}"));
        std::fs::write(dir.join(FILE), file_of(&[good("old.com", 1)])).unwrap();
        let mut icons = SiteIcons::new(Some(&dir));
        icons.preload();
        assert!(icons.wait_loaded(Duration::from_secs(5)));
        icons.record(false, "new.com", &url(40, 2));
        assert!(icons.flush_now(Duration::from_secs(5)));
        let bak = std::fs::read_to_string(copy(".bak")).expect("the run's first save keeps the old file");
        assert!(bak.contains("\"old.com\""), "{bak}");
        for suffix in [".bak.tmp", ".corrupt", ".bak.corrupt"] {
            std::fs::write(copy(suffix), bak.as_bytes()).unwrap();
        }
        icons.clear();
        assert!(icons.flush_now(Duration::from_secs(5)));
        assert!(load(&dir).0.is_empty());
        for suffix in [".bak", ".bak.tmp", ".tmp", ".corrupt", ".bak.corrupt"] {
            assert!(!copy(suffix).exists(), "{suffix} is gone");
        }
        let text = std::fs::read_to_string(copy("")).unwrap();
        assert!(!text.contains("old.com") && !text.contains("new.com"), "{text}");
        // An icon seen after the clear is written, and brings no copy back.
        icons.record(false, "later.com", &url(40, 3));
        assert!(icons.flush_now(Duration::from_secs(5)));
        assert_eq!(load(&dir).0, [good("later.com", 3)]);
        assert!(!copy(".bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_wipe_or_write_is_not_on_disk_until_one_gets_through() {
        let dir = temp_dir("icons-wipe-fails");
        std::fs::write(dir.join(FILE), file_of(&[good("old.com", 1)])).unwrap();
        let mut icons = SiteIcons::new(Some(&dir));
        assert!(icons.wait_loaded(Duration::from_secs(5)));
        // A folder where the temporary file goes: nothing can be written.
        let tmp = dir.join(format!("{FILE}.tmp"));
        std::fs::create_dir(&tmp).unwrap();
        icons.clear();
        assert!(!icons.flush_now(Duration::from_secs(5)));
        assert_eq!(load(&dir).0, [good("old.com", 1)], "the old icons are still on disk");
        std::fs::remove_dir(&tmp).unwrap();
        // Nothing new was handed over, so nothing was tried again.
        assert!(!icons.flush_now(Duration::from_secs(5)));
        icons.record(false, "new.com", &url(40, 2));
        assert!(icons.flush_now(Duration::from_secs(5)));
        assert_eq!(load(&dir).0, [good("new.com", 2)]);
        // An ordinary write that fails counts too.
        std::fs::create_dir(&tmp).unwrap();
        icons.record(false, "more.com", &url(40, 3));
        assert!(!icons.flush_now(Duration::from_secs(5)));
        std::fs::remove_dir(&tmp).unwrap();
        icons.record(false, "last.com", &url(40, 4));
        assert!(icons.flush_now(Duration::from_secs(5)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The file itself is emptied, but a copy of it cannot be deleted (here a
    /// folder has its name): a later write must not pass for the wipe.
    #[test]
    fn a_wipe_that_leaves_a_copy_is_not_done_until_the_copy_is_gone() {
        let dir = temp_dir("icons-wipe-copy");
        let mut icons = SiteIcons::new(Some(&dir));
        assert!(icons.wait_loaded(Duration::from_secs(5)));
        let copy = dir.join(format!("{FILE}.bak"));
        std::fs::create_dir(&copy).unwrap();
        icons.clear();
        assert!(!icons.flush_now(Duration::from_secs(5)));
        icons.record(false, "new.com", &url(40, 2));
        assert!(!icons.flush_now(Duration::from_secs(5)));
        std::fs::remove_dir(&copy).unwrap();
        icons.record(false, "more.com", &url(40, 3));
        assert!(icons.flush_now(Duration::from_secs(5)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An unread-count badge changes a page's icon every few seconds.
    #[test]
    fn an_icon_that_keeps_changing_is_written_once_a_minute_at_most() {
        let dir = temp_dir("icons-churn");
        let mut icons = SiteIcons::new(Some(&dir));
        icons.preload();
        assert!(icons.wait_loaded(Duration::from_secs(5)));
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let kept = |icons: &SiteIcons| icons.icons.iter().find(|i| i.site == "mail.com").map(|i| i.png.clone());
        // First sight of the site in this run: written 2 s later.
        icons.record_at(t0, false, "mail.com", &url(40, 1));
        assert_eq!((icons.dirty, icons.due), (Dirty::Content, Some(t0 + s(2))));
        icons.flush_if_due(t0 + s(2));
        assert_eq!((icons.dirty, icons.due, icons.last_write), (Dirty::Clean, None, Some(t0 + s(2))));
        // A badge: the memory follows at once, the file is not asked.
        icons.record_at(t0 + s(5), false, "mail.com", &url(40, 2));
        assert_eq!(icons.get("mail.com"), Some(url(40, 2)));
        assert_eq!((icons.dirty, icons.due), (Dirty::Churn, Some(t0 + s(62))), "a minute after the last write");
        for (at, seed) in [(8, 3), (20, 4), (33, 1), (59, 5)] {
            icons.record_at(t0 + s(at), false, "mail.com", &url(40, seed));
            icons.flush_if_due(t0 + s(at));
            assert_eq!((icons.dirty, icons.due), (Dirty::Churn, Some(t0 + s(62))), "at {at} s: not written, not moved");
        }
        assert_eq!(icons.get("mail.com"), Some(url(40, 5)));
        // Not even asked for when a minute has not gone by...
        icons.flush_if_due(t0 + s(61));
        assert_eq!(icons.dirty, Dirty::Churn);
        // ...and then written once, with the latest.
        icons.flush_if_due(t0 + s(62));
        assert_eq!((icons.dirty, icons.due, icons.last_write), (Dirty::Clean, None, Some(t0 + s(62))));
        assert!(icons.flush_now(s(5)));
        assert_eq!(load(&dir).0.iter().map(|i| i.png.clone()).collect::<Vec<_>>(), [kept(&icons).unwrap()]);
        // The change after a long quiet is due 2 s later, not at once.
        icons.record_at(t0 + s(300), false, "mail.com", &url(40, 6));
        assert_eq!(icons.due, Some(t0 + s(302)));
        // Another site's new icon is not held back, and takes the change with it.
        icons.record_at(t0 + s(301), false, "other.com", &url(40, 7));
        assert_eq!((icons.dirty, icons.due), (Dirty::Content, Some(t0 + s(302))));
        icons.record_at(t0 + s(301), false, "mail.com", &url(40, 8));
        icons.flush_if_due(t0 + s(302));
        assert_eq!((icons.dirty, icons.due), (Dirty::Clean, None));
        assert!(icons.flush_now(s(5)));
        let back = load(&dir).0;
        assert_eq!(back.len(), 2);
        assert_eq!(back.iter().find(|i| i.site == "mail.com").map(|i| i.png.clone()), kept(&icons));
        // A change still waiting is written at exit, whatever the time.
        icons.record_at(t0 + s(310), false, "mail.com", &url(40, 9));
        assert_eq!(icons.dirty, Dirty::Churn);
        assert!(icons.flush_now(s(5)));
        assert_eq!(load(&dir).0.iter().find(|i| i.site == "mail.com").map(|i| i.png.clone()), kept(&icons));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_a_data_folder_icons_stay_in_memory() {
        let mut icons = SiteIcons::new(None);
        icons.preload();
        icons.record(false, "a.com", &url(40, 1));
        assert!(icons.get("a.com").is_some());
        assert!(icons.flush_now(Duration::from_secs(1)));
        icons.clear();
        assert_eq!(icons.len(), 0);
    }
}
