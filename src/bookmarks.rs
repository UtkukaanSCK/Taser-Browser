//! Bookmarks (v0.2 task 6): `bookmarks.json`, the star in the address box,
//! the Ctrl+D editor, the Ctrl+Shift+O list and the bookmarks among the
//! address-bar suggestions.
//!
//! - The file is `{"v":1,"items":[{"url","title","added","folder"}]}` (see
//!   `store`). What is read back is untrusted: every item is re-checked on
//!   load and a bad or repeated one is dropped (`BookmarkFile::sanitize`).
//! - `folder` is the path of folders a bookmark is in: set in the editor or
//!   by an import, shown as a tree in the list and written by an export
//!   (`bookmarks_html`). Folders themselves are `folders`.
//! - Only the trusted UI (and its overlay) can reach any of this: every
//!   command arrives as a `UiCommand` after the `is_ui_origin` check, and the
//!   address an editor or list row acts on is held here, never taken from the
//!   page that sent the command. Nothing is exposed to content webviews.
//! - The UI webview shows the star (`xbBm.star`); the overlay webview shows
//!   the editor and the list (`xbBm.editor`, `xbBm.list`). Both are drawn by
//!   `ui/js/bookmarks.js`, which keeps no state of its own.
//! - The bookmarks bar under the toolbar is `bar` (`ui/js/bar.js`); the order
//!   the user gives it by dragging is `arrange`.

mod arrange;
mod bar;
mod folders;

pub use bar::{BarCmd, BarState, sync as sync_bar};
pub use folders::FolderCmd;

use crate::app::{App, UserEvent};
use crate::bookmarks_html::{self, Transfer};
use crate::commands::{Mods, UiCommand};
use crate::downloads;
use crate::history::{self, Candidate, SuggestSource};
use crate::native::{self, FileDialog};
use crate::overlay::{self, Mode, win_size};
use crate::page_tools;
use crate::store::{Store, Stored};
use crate::tabs::Placement;
use crate::top_rows::TopRows;
use bar::Scope;
use folders::{Focus, Line, Listed, Pick, Question};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use wry::Rect;

pub const FILE: &str = "bookmarks.json";
/// Most bookmarks kept.
pub const MAX_ITEMS: usize = 10_000;
/// Larger files are not read and not written.
pub const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Longest title (characters); the same limit as history's.
pub const MAX_TITLE: usize = history::MAX_TITLE;
/// Rows the list shows at once (the rest is reached by filtering).
const LIST_MAX: usize = history::LIST_MAX;
/// Room for `{"v":1,"items":[]}` and a margin.
const FILE_OVERHEAD: usize = 64;
/// Source weight in the suggestions (history is 1.0): a bookmarked address
/// ranks above an equally good history match.
const WEIGHT: f32 = 1.5;
/// Most folder levels kept in a bookmark's path (see `subfolder` for what
/// happens to a folder that does not fit).
pub const MAX_FOLDER_DEPTH: usize = 16;
/// Longest folder name kept (characters).
pub const MAX_FOLDER_NAME: usize = 128;
/// Most characters of folder names a path holds in all.
pub const MAX_FOLDER_CHARS: usize = 512;
/// Longest editor title accepted over IPC (bytes): `MAX_TITLE` characters.
const MAX_TITLE_ARG: usize = MAX_TITLE * 4;
/// The editor popup (logical px); must fit overlay.html's `#bm-edit`.
const EDITOR_W: f64 = 320.0;
const EDITOR_H: f64 = 156.0;
/// With the folder choice.
const EDITOR_FOLDERS_H: f64 = 272.0;
/// The line under them when the folder did not take the bookmark.
const EDITOR_ERROR_H: f64 = 40.0;
/// The editor closing on blur and the star's press that caused it come
/// within this of each other, whichever is first.
const PRESS_WINDOW: Duration = Duration::from_millis(500);
/// A press and its click (a slow one included).
const CLICK_WINDOW: Duration = Duration::from_secs(5);

// ------------------------------------------------------------------ file

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub url: String,
    #[serde(default)]
    pub title: String,
    /// Unix seconds.
    #[serde(default)]
    pub added: u64,
    /// The folders it is in, outermost first; empty at the top (and left out
    /// of the file then).
    #[serde(
        default,
        skip_serializing_if = "at_top",
        serialize_with = "write_folder",
        deserialize_with = "read_folder"
    )]
    pub folder: Folder,
}

/// A folder path, outermost first. Shared: the links of one folder that an
/// import reads point at one path instead of a copy each.
pub type Folder = Arc<[String]>;

fn at_top(f: &Folder) -> bool {
    f.is_empty()
}

fn write_folder<S: serde::Serializer>(f: &Folder, s: S) -> Result<S::Ok, S::Error> {
    f.as_ref().serialize(s)
}

/// An array of strings; anything else (a string, a number, an array with a
/// non-string in it) reads as the top, not as a bad bookmark.
fn read_folder<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Folder, D::Error> {
    let names: Option<Vec<String>> = match serde_json::Value::deserialize(d)? {
        serde_json::Value::Array(a) => {
            a.into_iter().map(|v| if let serde_json::Value::String(s) = v { Some(s) } else { None }).collect()
        }
        _ => None,
    };
    Ok(names.map(Folder::from).unwrap_or_default())
}

/// `name` without what is not seen or reorders its neighbours (as in a
/// download's file name).
pub fn shown_name(name: &str) -> String {
    name.chars().filter(|&c| !downloads::is_unseen(c)).collect()
}

/// A new folder name, typed or imported: as `kept_name`, of what shows.
pub fn folder_name(name: &str) -> String {
    kept_name(&shown_name(name))
}

/// A folder name as the file keeps it: no control characters, trimmed, at
/// most `MAX_FOLDER_NAME` characters. A name already there may have what
/// `folder_name` takes out; taking it out on reading could merge two folders.
fn kept_name(name: &str) -> String {
    let name = history::clean_title(name);
    match name.char_indices().nth(MAX_FOLDER_NAME) {
        Some((cut, _)) => name[..cut].trim_end().to_string(),
        None => name,
    }
}

/// Whether a folder named `name` (as `kept_name` leaves it) fits in a path
/// of `depth` folders whose names take `chars` characters.
fn fits(depth: usize, chars: usize, name: &str) -> bool {
    depth < MAX_FOLDER_DEPTH && chars + name.chars().count() <= MAX_FOLDER_CHARS
}

/// The path of folder `name` (as `folder_name` leaves it) in `parent`, a
/// path within the limits; `parent` itself (shared) when it does not fit:
/// that folder is left out of the path, so its own links go into the one
/// above it (and a subfolder of it that does fit comes right after
/// `parent`).
pub fn subfolder(parent: &Folder, name: String) -> Folder {
    let chars = parent.iter().map(|n| n.chars().count()).sum();
    if !fits(parent.len(), chars, &name) {
        return parent.clone();
    }
    parent.iter().cloned().chain(std::iter::once(name)).collect()
}

/// `f` within the limits: names as `kept_name` leaves them, at most
/// `MAX_FOLDER_DEPTH` of them and `MAX_FOLDER_CHARS` characters in all (a
/// name that does not fit is left out, as `subfolder` does). The same path
/// (shared, not copied) when it already is.
pub fn clean_folder(f: &Folder) -> Folder {
    let mut chars = 0;
    let clean = f.len() <= MAX_FOLDER_DEPTH
        && f.iter().all(|n| {
            chars += n.chars().count();
            kept_name(n) == *n
        })
        && chars <= MAX_FOLDER_CHARS;
    if clean {
        return f.clone();
    }
    let mut kept: Vec<String> = Vec::new();
    let mut chars = 0;
    for n in f.iter() {
        let n = kept_name(n);
        if fits(kept.len(), chars, &n) {
            chars += n.chars().count();
            kept.push(n);
        }
    }
    kept.into()
}

#[derive(Serialize, Deserialize, Default, Debug)]
#[serde(default)]
pub struct BookmarkFile {
    #[serde(deserialize_with = "lenient")]
    pub items: Vec<Bookmark>,
}

/// The items of an array, each read on its own: one that is not a bookmark
/// (a number, `null`, a wrong field type) is skipped, not fatal to the file.
fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Bookmark>, D::Error> {
    let raw = Vec::<serde_json::Value>::deserialize(d)?;
    Ok(raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

/// Bytes `b` takes in the file (with its separator).
fn encoded_len(b: &Bookmark) -> usize {
    serde_json::to_string(b).map_or(usize::MAX / 2, |s| s.len() + 1)
}

/// What the items may add up to: `MAX_FILE_BYTES` less the file's frame.
const BUDGET: usize = MAX_FILE_BYTES as usize - FILE_OVERHEAD;

/// A bookmark within the limits, or None if it must not be kept: a web
/// address (no `javascript:`, `file:`, the browser's own pages...) of at most
/// 8 KiB without control characters or `user:password@` (a `#fragment` stays:
/// on many sites it is the page); a title of at most `MAX_TITLE` characters
/// (longer ones are cut, control characters dropped); an `added` that is not
/// in the future. The star looks pages up by the same rule (`page_key`).
fn clean(b: Bookmark, now: u64) -> Option<Bookmark> {
    let url = history::without_userinfo(&b.url);
    history::recordable(&url).then(|| Bookmark {
        url,
        title: history::clean_title(&b.title),
        added: b.added.min(now),
        folder: clean_folder(&b.folder),
    })
}

impl Stored for BookmarkFile {
    const NAME: &'static str = FILE;
    const MAX_BYTES: u64 = MAX_FILE_BYTES;

    fn sanitize(&mut self) {
        let now = history::now_secs();
        let mut seen = HashSet::new();
        let mut bytes = 0;
        let mut kept = Vec::new();
        for b in std::mem::take(&mut self.items) {
            let Some(b) = clean(b, now) else { continue };
            if !seen.insert(b.url.clone()) {
                continue;
            }
            let n = encoded_len(&b);
            if kept.len() >= MAX_ITEMS || bytes + n > BUDGET {
                break;
            }
            bytes += n;
            kept.push(b);
        }
        self.items = kept;
    }
}

// ----------------------------------------------------------------- state

/// What the overlay shows while it is in `Mode::Bookmarks`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum View {
    #[default]
    None,
    Editor,
    List,
    /// The menu of an item of the bookmarks bar.
    BarMenu,
}

/// Told, on the writer thread, whether a save reached the file.
type Saved = Box<dyn FnOnce(bool) + Send>;

/// What `preload`'s thread hands back.
type Loading = (Store<BookmarkFile>, Vec<Bookmark>, Listed);

#[derive(Default)]
pub struct Bookmarks {
    store: Option<Store<BookmarkFile>>,
    /// While an import's bookmarks are not known to be on disk: what each
    /// save of the file is to call with how it went (`import_then`).
    import_saved: Option<Box<dyn Fn() -> Saved>>,
    file: BookmarkFile,
    urls: HashSet<String>,
    /// What the items take on disk, the file's frame not counted (see `BUDGET`).
    bytes: usize,
    loaded: bool,
    /// The star's left edge and width in the UI webview (CSS px).
    anchor: (u16, u16),
    view: View,
    /// The address the open editor works on.
    editing: Option<String>,
    /// Bumped whenever a list is drawn; picks name the list they were on.
    serial: u32,
    /// The rows of the list drawn as `serial`.
    shown: Vec<Pick>,
    filter: String,
    /// Counts the changes to the bookmarks (`revision`).
    revision: u64,
    /// What the bookmarks bar's popups show and remember.
    popups: bar::Popups,
    /// The file being read on its own thread (`preload`): the store comes
    /// back with the items.
    loading: Option<mpsc::Receiver<Loading>>,
    /// The folders listed in their own file.
    folders: Listed,
    /// The folders open in the list.
    open: HashSet<Folder>,
    /// The question above the list.
    question: Option<Question>,
    /// Where the next drawing of the list puts the focus.
    focus: Option<Focus>,
    /// The folders the open editor offers, the top level first, and the one
    /// chosen.
    choices: Vec<Folder>,
    pick: usize,
    /// When the editor was last closed by losing the focus.
    blurred: Option<Instant>,
    /// The star was pressed while the editor was open (or just closed by
    /// that press): its click closes the editor instead of opening it.
    press_closes: Option<Instant>,
    /// An import or export is under way (its dialog is open).
    transferring: bool,
    /// The window that asked for it: its answer comes back to that window.
    transfer_win: Option<crate::win::WinId>,
    /// What the last import or export did, shown under the list.
    note: Option<Note>,
    /// The file the next import or export uses instead of asking (the
    /// self-test cannot work a system dialog).
    #[cfg(feature = "selftest")]
    pub test_pick: Option<PathBuf>,
}

impl Bookmarks {
    /// Nothing is read until `preload` or first needed (see `ensure_loaded`).
    pub fn new(dir: Option<&Path>) -> Self {
        Self { store: dir.map(Store::new), folders: Listed::new(dir), ..Self::default() }
    }

    /// Starts reading the files on their own thread, off the UI thread (once);
    /// `wake` is called there when it is ready to `poll`.
    pub fn preload(&mut self, wake: impl FnOnce() + Send + 'static) {
        if self.loaded || self.loading.is_some() {
            return;
        }
        let Some(mut store) = self.store.take() else {
            self.loaded = true;
            return;
        };
        let dir = store.path().parent().map(Path::to_path_buf);
        let mut folders = std::mem::take(&mut self.folders);
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("xb-bookmarks".into()).spawn(move || {
            let items = store.load().value.items;
            folders.load();
            let _ = tx.send((store, items, folders));
            wake();
        });
        match spawned {
            Ok(_) => self.loading = Some(rx),
            Err(e) => {
                log!("no bookmarks thread ({e}); reading inline");
                self.store = dir.as_deref().map(Store::new);
                self.folders = Listed::new(dir.as_deref());
                self.ensure_loaded();
            }
        }
    }

    /// Takes the file `preload` read, if it is ready (never waits). True
    /// when it was taken now.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.loading else { return false };
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => false,
            got => {
                self.loading = None;
                self.take_loaded(got.ok());
                true
            }
        }
    }

    fn take_loaded(&mut self, got: Option<Loading>) {
        self.loaded = true;
        match got {
            Some((store, items, folders)) => {
                self.store = Some(store);
                self.folders = folders;
                self.set(items);
            }
            // The thread died reading: without the file nothing may
            // overwrite it, so this run keeps bookmarks in memory only.
            None => log!("the bookmarks file could not be read; changes are not saved"),
        }
    }

    /// Reads the file once (a few ms at most: 4 MiB is the limit), or
    /// waits for `preload` to finish reading it.
    pub fn ensure_loaded(&mut self) {
        if let Some(rx) = self.loading.take() {
            let got = rx.recv().ok();
            return self.take_loaded(got);
        }
        if std::mem::replace(&mut self.loaded, true) {
            return;
        }
        if let Some(store) = &mut self.store {
            let loaded = store.load();
            self.set(loaded.value.items);
        }
        self.folders.load();
    }

    /// Replaces the items (already within the limits).
    fn set(&mut self, items: Vec<Bookmark>) {
        self.revision += 1;
        self.urls = items.iter().map(|b| b.url.clone()).collect();
        self.bytes = items.iter().map(encoded_len).sum();
        self.file.items = items;
    }

    /// Differs from an earlier value once a bookmark or a folder has changed.
    fn revision(&self) -> u64 {
        self.revision.wrapping_add(self.folders.revision())
    }

    /// The bookmarks, in the order of the list.
    pub fn items(&self) -> &[Bookmark] {
        &self.file.items
    }

    /// The file's path (None without a data folder).
    #[cfg(feature = "selftest")]
    pub fn path(&self) -> Option<&Path> {
        self.store.as_ref().map(Store::path)
    }

    /// Whether an import or export is under way.
    #[cfg(feature = "selftest")]
    pub fn transferring(&self) -> bool {
        self.transferring
    }

    /// Whether `url` (as `history::without_userinfo` leaves it) is bookmarked.
    pub fn contains(&self, url: &str) -> bool {
        self.urls.contains(url)
    }

    fn position(&self, url: &str) -> Option<usize> {
        self.urls.contains(url).then(|| self.file.items.iter().position(|b| b.url == url)).flatten()
    }

    fn save(&mut self) {
        self.revision += 1;
        let Some(store) = &mut self.store else { return };
        match &self.import_saved {
            Some(saved) => store.save_then(&self.file, saved()),
            None => store.save(&self.file),
        }
    }

    /// Bookmarks `url` (it is made fit to keep first; an address already
    /// there stays as it is). False when it cannot be kept: not a web
    /// address, or the file is full.
    pub fn add(&mut self, url: &str, title: &str) -> bool {
        self.ensure_loaded();
        let now = history::now_secs();
        let Some(b) =
            clean(Bookmark { url: url.into(), title: title.into(), added: now, folder: Folder::default() }, now)
        else {
            return false;
        };
        self.urls.contains(&b.url) || self.insert(b)
    }

    /// Appends `b`, fit to keep and not yet there, and saves. False when the
    /// file is full.
    fn insert(&mut self, b: Bookmark) -> bool {
        let n = encoded_len(&b);
        if self.file.items.len() >= MAX_ITEMS || self.bytes + n > BUDGET {
            return false;
        }
        self.bytes += n;
        self.urls.insert(b.url.clone());
        self.file.items.push(b);
        self.save();
        true
    }

    /// Adds an import's bookmarks after those already there, in their order
    /// and with their folders, each made fit to keep first (one without a
    /// date gets today's) and saved once. (added, skipped): skipped are those not fit to keep,
    /// already bookmarked, repeated, or over the file's limits.
    pub fn import(&mut self, items: Vec<Bookmark>) -> (usize, usize) {
        let (added, skipped) = self.take_in(items);
        if added > 0 {
            self.save();
        }
        (added, skipped)
    }

    /// `import`, then what `saved` makes is told whether the file holds what
    /// was added (at once when nothing was), on another thread; so is that of
    /// every later save, until `import_kept`. The number added.
    pub fn import_then(&mut self, items: Vec<Bookmark>, saved: impl Fn() -> Saved + 'static) -> usize {
        let (added, _) = self.take_in(items);
        if added > 0 && self.store.is_some() {
            self.import_saved = Some(Box::new(saved));
            self.save();
        } else {
            saved()(added == 0);
        }
        added
    }

    /// The file holds what `import_then` added: nothing more to tell.
    pub fn import_kept(&mut self) {
        self.import_saved = None;
    }

    /// `import`'s work in memory.
    fn take_in(&mut self, items: Vec<Bookmark>) -> (usize, usize) {
        self.ensure_loaded();
        let now = history::now_secs();
        let (mut added, mut skipped) = (0, 0);
        for b in items {
            let added_at = if b.added == 0 { now } else { b.added };
            let Some(b) = clean(Bookmark { added: added_at, ..b }, now) else {
                skipped += 1;
                continue;
            };
            let n = encoded_len(&b);
            if self.urls.contains(&b.url) || self.file.items.len() >= MAX_ITEMS || self.bytes + n > BUDGET {
                skipped += 1;
                continue;
            }
            self.bytes += n;
            self.urls.insert(b.url.clone());
            self.file.items.push(b);
            added += 1;
        }
        (added, skipped)
    }

    /// Removes `url`; whether it was there.
    pub fn remove(&mut self, url: &str) -> bool {
        self.ensure_loaded();
        let Some(i) = self.position(url) else { return false };
        let b = self.file.items.remove(i);
        self.urls.remove(&b.url);
        self.bytes = self.bytes.saturating_sub(encoded_len(&b));
        self.keep_folder(&b.folder);
        self.forget_gone();
        self.save();
        true
    }

    /// Gives `url` a new title; whether that changed anything.
    pub fn rename(&mut self, url: &str, title: &str) -> bool {
        self.ensure_loaded();
        let Some(i) = self.position(url) else { return false };
        let title = history::clean_title(title);
        let old = &self.file.items[i];
        if old.title == title {
            return false;
        }
        let renamed = Bookmark { title, ..old.clone() };
        let bytes = self.bytes - encoded_len(old) + encoded_len(&renamed);
        if bytes > BUDGET {
            return false;
        }
        self.bytes = bytes;
        self.file.items[i] = renamed;
        self.save();
        true
    }

    fn title_of(&self, url: &str) -> &str {
        self.position(url).map_or("", |i| &self.file.items[i].title)
    }

    /// The list: newest first, those matching `filter` (all when empty), at
    /// most `LIST_MAX`; and how many matched.
    fn list(&self, filter: &str) -> (Vec<Bookmark>, usize) {
        let q = history::url_key(filter.trim());
        let mut rows: Vec<&Bookmark> = self
            .file
            .items
            .iter()
            .rev()
            .filter(|b| {
                q.is_empty() || history::url_key(&b.url).contains(&q) || history::search_fold(&b.title).contains(&q)
            })
            .collect();
        // Stable: bookmarks added in the same second keep the later first.
        rows.sort_by_key(|b| std::cmp::Reverse(b.added));
        let total = rows.len();
        rows.truncate(LIST_MAX);
        (rows.into_iter().cloned().collect(), total)
    }
}

/// Bookmarks are one more source for the address-bar suggestions. Their
/// "last visit" is now and they count as visited once, so a bookmark never
/// ranks below history that matches as well (weight `WEIGHT` on top).
impl SuggestSource for Bookmarks {
    fn each<'s>(&'s self, f: &mut dyn FnMut(Candidate<'s, '_>)) {
        let now = history::now_secs();
        for b in &self.file.items {
            let key = history::url_key(&b.url);
            let tkey = history::search_fold(&b.title);
            f(Candidate { url: &b.url, title: &b.title, key: &key, tkey: &tkey, last: now, count: 1, weight: WEIGHT });
        }
    }
}

// ----------------------------------------------------------- suggestions

/// A suggestion row: `b` marks a bookmarked address (a star in the list),
/// `s` an open tab the row switches to ("Switch to tab"; left out when
/// false).
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Marked {
    pub u: String,
    pub t: String,
    pub b: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub s: bool,
}

/// Suggestions for typed text: history and bookmarks together, best first,
/// each address once, at most `history::SUGGESTIONS`.
pub fn suggest(app: &mut App, text: &str) -> Vec<Marked> {
    app.bookmarks.ensure_loaded();
    let found = app.history.suggest_with(text, &app.bookmarks);
    found.into_iter().map(|s| Marked { b: app.bookmarks.contains(&s.u), u: s.u, t: s.t, s: false }).collect()
}

// -------------------------------------------------------------- commands

/// What the UI and the overlay page may ask for (see `UiCommand::Bookmark`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BookmarkCmd {
    /// The star was pressed; `x`, `w`: its left edge and width.
    Star {
        x: u16,
        w: u16,
    },
    /// The mouse went down on the star (its click follows).
    Press,
    /// The star moved or was resized.
    Anchor {
        x: u16,
        w: u16,
    },
    /// The editor's Done / Enter: keep the title and close.
    Save(String),
    /// The editor's Remove.
    Remove,
    Filter(String),
    /// Row `i` of the list drawn as `serial`; `tab`: in a new tab.
    Open {
        serial: u32,
        i: usize,
        tab: bool,
    },
    Delete {
        serial: u32,
        i: usize,
    },
    /// The list's "Import…": pick a bookmark file and add its links.
    Import,
    /// The list's "Export…": pick where to write them all.
    Export,
    /// Making, renaming, deleting and choosing folders (`bm-folder-…`).
    Folder(FolderCmd),
    /// The bookmarks bar and its popups (`bm-bar-…`).
    Bar(BarCmd),
    /// Internal, never parsed: the import or export thread's result.
    Transferred(Transfer),
}

impl BookmarkCmd {
    pub const NAMES: &[&str] = &[
        "bm-star",
        "bm-star-press",
        "bm-anchor",
        "bm-save",
        "bm-remove",
        "bm-filter",
        "bm-open",
        "bm-delete",
        "bm-import",
        "bm-export",
        "bm-folder-new",
        "bm-folder-rename",
        "bm-folder-name",
        "bm-folder-delete",
        "bm-folder-cancel",
        "bm-folder-pick",
        "bm-bar-open",
        "bm-bar-folder",
        "bm-bar-more",
        "bm-bar-menu",
        "bm-bar-press",
        "bm-bar-do",
        "bm-bar-move",
        "bm-bar-page",
        "bm-bar-link",
    ];

    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        let edge = |a: &str| {
            let (x, w) = a.split_once(':')?;
            Some((x.parse::<u16>().ok()?, w.parse::<u16>().ok()?))
        };
        let row = |a: &str| {
            let (g, i) = a.split_once(':')?;
            Some((g.parse::<u32>().ok()?, i.parse::<usize>().ok()?))
        };
        Some(match (name, arg) {
            ("bm-star-press", None) => Self::Press,
            ("bm-star", Some(a)) => {
                let (x, w) = edge(a)?;
                Self::Star { x, w }
            }
            ("bm-anchor", Some(a)) => {
                let (x, w) = edge(a)?;
                Self::Anchor { x, w }
            }
            ("bm-save", None) => Self::Save(String::new()),
            ("bm-save", Some(a)) if a.len() <= MAX_TITLE_ARG => Self::Save(a.to_string()),
            ("bm-remove", None) => Self::Remove,
            ("bm-filter", None) => Self::Filter(String::new()),
            ("bm-filter", Some(a)) if a.len() <= overlay::MAX_FILTER => Self::Filter(a.to_string()),
            ("bm-open", Some(a)) => {
                let (rest, how) = a.rsplit_once(':')?;
                let (serial, i) = row(rest)?;
                let tab = match how {
                    "t" => true,
                    "s" => false,
                    _ => return None,
                };
                Self::Open { serial, i, tab }
            }
            ("bm-delete", Some(a)) => {
                let (serial, i) = row(a)?;
                Self::Delete { serial, i }
            }
            ("bm-import", None) => Self::Import,
            ("bm-export", None) => Self::Export,
            (n, a) if n.starts_with("bm-folder-") => Self::Folder(FolderCmd::parse(n, a)?),
            (n, a) if n.starts_with("bm-bar-") => Self::Bar(BarCmd::parse(n, a)?),
            _ => return None,
        })
    }
}

/// Keys: Ctrl+D, Ctrl+Shift+O and Ctrl+Shift+B. Mapped here from a native key event, so
/// content pages cannot inject one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookmarkKey {
    /// Ctrl+D: bookmark this page / edit its bookmark.
    Toggle,
    /// Ctrl+Shift+O: the list.
    List,
    /// Ctrl+Shift+B: shows or hides the bookmarks bar.
    Bar,
}

impl BookmarkKey {
    pub fn from_key(vk: u32, m: Mods) -> Option<Self> {
        const B: u32 = 0x42;
        const D: u32 = 0x44;
        const O: u32 = 0x4F;
        // Ctrl+Alt is AltGr: never a shortcut.
        let ctrl = m.ctrl && !m.alt;
        match vk {
            D if ctrl && !m.shift => Some(Self::Toggle),
            O if ctrl && m.shift => Some(Self::List),
            B if ctrl && m.shift => Some(Self::Bar),
            _ => None,
        }
    }
}

pub fn on_key(app: &mut App, key: BookmarkKey) {
    match key {
        BookmarkKey::Toggle => star(app, true),
        BookmarkKey::List => {
            // (A folder's list from the bar gives way to the whole one.)
            if showing(app, View::List) && app.bookmarks.popups.scope == Scope::All {
                overlay::close(app);
                app.focus_after_switch();
            } else {
                open_list(app);
            }
        }
        BookmarkKey::Bar => bar::toggle(app),
    }
}

pub fn on_command(app: &mut App, cmd: BookmarkCmd) {
    match cmd {
        BookmarkCmd::Anchor { x, w } => app.bookmarks.anchor = (x, w),
        BookmarkCmd::Press => {
            // Pressing the star moves the focus to the strip, which closes an
            // open editor (on blur) before the click arrives: note here, in
            // whichever order the two came, that this click is to close it.
            let open = showing(app, View::Editor);
            let b = &mut app.bookmarks;
            let blurred = b.blurred.take().is_some_and(|t| t.elapsed() < PRESS_WINDOW);
            b.press_closes = (blurred || open).then(Instant::now);
        }
        BookmarkCmd::Star { x, w } => {
            app.bookmarks.anchor = (x, w);
            // The star toggles the editor: a click while it was open closes it.
            if app.bookmarks.press_closes.take().is_some_and(|t| t.elapsed() < CLICK_WINDOW) {
                if showing(app, View::Editor) {
                    finish(app);
                }
                return;
            }
            star(app, false);
        }
        BookmarkCmd::Save(title) => {
            if let Some(url) = editing(app) {
                app.bookmarks.rename(&url, &title);
                if let Some(folder) = app.bookmarks.picked()
                    && app.bookmarks.move_to(&url, &folder).is_err()
                {
                    return refuse_move(app);
                }
                finish(app);
            }
        }
        BookmarkCmd::Remove => {
            if let Some(url) = editing(app) {
                app.bookmarks.remove(&url);
                finish(app);
            }
        }
        BookmarkCmd::Filter(text) => {
            // A list from the bar has no search.
            if showing(app, View::List) && app.bookmarks.popups.scope == Scope::All {
                app.bookmarks.filter = text;
                render_list(app, true);
            }
        }
        BookmarkCmd::Open { serial, i, tab } => {
            if !showing(app, View::List) || serial != app.bookmarks.serial {
                return;
            }
            let url = match app.bookmarks.shown.get(i).cloned() {
                Some(Pick::Link(url)) => url,
                Some(Pick::Folder(path)) => {
                    app.bookmarks.toggle(path);
                    return render_list(app, true);
                }
                None => return,
            };
            open_link(app, &url, tab);
        }
        BookmarkCmd::Delete { serial, i } => {
            if !showing(app, View::List) || serial != app.bookmarks.serial {
                return;
            }
            match app.bookmarks.shown.get(i).cloned() {
                Some(Pick::Link(url)) => {
                    app.bookmarks.remove(&url);
                }
                Some(Pick::Folder(path)) => app.bookmarks.delete_row(path),
                None => return,
            }
            render_list(app, true);
        }
        BookmarkCmd::Import => start_transfer(app, false),
        BookmarkCmd::Export => start_transfer(app, true),
        BookmarkCmd::Transferred(done) => transferred(app, done),
        BookmarkCmd::Folder(cmd) => folders::on_command(app, cmd),
        BookmarkCmd::Bar(cmd) => bar::on_command(app, cmd),
    }
}

/// Shows a bookmarked address; `tab`: in a new tab.
fn open_link(app: &mut App, url: &str, tab: bool) {
    overlay::close(app);
    if tab {
        if app.open_tab(url, Placement::End, true).is_ok() {
            app.focus_after_switch();
        }
    } else {
        app.navigate(url);
    }
}

/// The overlay is closing because it lost the focus: if that is the editor
/// and the star was what took the focus, its click is to close it.
pub fn closing_on_blur(app: &mut App) {
    if showing(app, View::Editor) {
        app.bookmarks.blurred = Some(Instant::now());
    } else if showing(app, View::List) {
        app.bookmarks.popups.blurred();
    }
}

/// The UI page has (re)loaded: it knows no star state yet. (The file is
/// being read meanwhile, see `Bookmarks::preload`; `sync_star` shows it.)
pub fn on_ui_ready(app: &mut App) {
    app.win_mut().star_sent = None;
}

fn showing(app: &App, view: View) -> bool {
    app.win().overlay.mode == Mode::Bookmarks && app.bookmarks.view == view
}

/// The address the open editor works on.
fn editing(app: &App) -> Option<String> {
    if showing(app, View::Editor) { app.bookmarks.editing.clone() } else { None }
}

/// Editor done: closes it and gives the keyboard back, as Esc does.
fn finish(app: &mut App) {
    overlay::close(app);
    app.focus_after_switch();
}

// ------------------------------------------------------------------ star

/// The active tab's committed page address, if it can be bookmarked. Not the
/// typed address: that shows in the address bar before the page commits.
fn page_key(app: &App) -> Option<String> {
    let tab = app.win().tabs.get(app.win().tabs.active()?)?;
    let url = history::without_userinfo(&tab.page_url);
    history::recordable(&url).then_some(url)
}

/// Tells the UI's star whether the active page can be bookmarked and is.
/// Called at the end of every event-loop pass: a navigation commits without
/// marking the strip dirty, so this is its own check.
pub fn sync_star(app: &mut App) {
    app.bookmarks.poll();
    // Still loading: an empty star now would flip to filled a moment later
    // (and be read out twice); the load's wake event brings another pass.
    if !app.win().ui_ready || app.bookmarks.loading.is_some() {
        return;
    }
    let state = page_key(app).map_or((false, false), |u| (true, app.bookmarks.contains(&u)));
    if app.win().star_sent == Some(state) {
        return;
    }
    let js = format!("xbBm.star({},{})", state.0, state.1);
    if app.win().ui.evaluate_script(&js).is_ok() {
        app.win_mut().star_sent = Some(state);
    }
}

/// What the active tab calls its page.
fn page_title(app: &App) -> String {
    let tab = app.win().tabs.active().and_then(|id| app.win().tabs.get(id));
    tab.map(|t| t.title.clone()).unwrap_or_default()
}

/// The star or Ctrl+D: bookmarks the page if it is not yet, then opens the
/// editor. `key`: from Ctrl+D, where an existing bookmark opens with Remove
/// focused (Ctrl+D, Enter removes it).
fn star(app: &mut App, key: bool) {
    // The strip is where the star is: fullscreen gives way first.
    if app.win().fullscreen.on() {
        page_tools::leave_fullscreen(app);
    }
    let Some(url) = page_key(app) else {
        let _ = app.win().ui.evaluate_script("xb.blocked()");
        return;
    };
    app.bookmarks.ensure_loaded();
    let added = !app.bookmarks.contains(&url);
    if added {
        let title = page_title(app);
        if !app.bookmarks.add(&url, &title) {
            let _ = app.win().ui.evaluate_script("xb.blocked()");
            return;
        }
    }
    open_editor(app, url, added, key && !added);
}

#[derive(Serialize)]
struct EditorView<'a> {
    url: &'a str,
    title: &'a str,
    /// Just bookmarked by this press.
    added: bool,
    /// Focus Remove instead of the title.
    remove: bool,
    /// Names the choice below in `bm-folder-pick`.
    serial: u32,
    /// The folders to choose from after the top level; none: no choice.
    folders: &'a [folders::Choice],
    /// The bookmark's: 0 is the top level.
    picked: usize,
}

fn open_editor(app: &mut App, url: String, added: bool, remove: bool) {
    let b = &mut app.bookmarks;
    let (folders, picked) = b.offer(&url);
    b.serial = b.serial.wrapping_add(1);
    let title = b.title_of(&url);
    let view = EditorView { url: &url, title, added, remove, serial: b.serial, folders: &folders, picked };
    let Ok(json) = serde_json::to_string(&view) else { return };
    let height = if folders.is_empty() { EDITOR_H } else { EDITOR_FOLDERS_H };
    let js = format!("xbBm.editor({json})");
    b.editing = Some(url);
    b.view = View::Editor;
    let bounds = editor_rect(win_size(app), app.bookmarks.anchor, height, app.top_rows());
    if app.win().overlay.mode != Mode::Bookmarks {
        overlay::close(app);
    }
    overlay::show(app, Mode::Bookmarks, js, bounds);
}

/// The editor hangs under the star, its right edge at the star's, kept
/// inside the window.
fn editor_rect(size: LogicalSize<f64>, (x, w): (u16, u16), height: f64, top: TopRows) -> Rect {
    let width = EDITOR_W.min(size.width - 16.0).max(1.0);
    let right = if w == 0 { size.width - 8.0 } else { f64::from(x) + f64::from(w) };
    let left = (right - width).min(size.width - width - 8.0).max(0.0);
    let y = top.toolbar_bottom() - 2.0;
    overlay::rect(left, y, width, height.min((size.height - y - 8.0).max(1.0)))
}

/// The chosen folder did not take the bookmark, the file being full: the
/// editor stays and says so, taller by the line.
fn refuse_move(app: &mut App) {
    let bounds = editor_rect(win_size(app), app.bookmarks.anchor, EDITOR_FOLDERS_H + EDITOR_ERROR_H, app.top_rows());
    overlay::show(app, Mode::Bookmarks, "xbBm.full()".into(), bounds);
}

// ------------------------------------------------------------------ list

/// A row as the page gets it. `p`: the folders above it, outermost first.
#[derive(Serialize)]
#[serde(untagged)]
enum Row<'a> {
    Link {
        u: &'a str,
        t: &'a str,
        p: &'a [String],
    },
    /// `f`: its name; `o`: open; `n`: the bookmarks in it; `e`: empty.
    Folder {
        f: &'a str,
        p: &'a [String],
        o: bool,
        n: usize,
        e: bool,
    },
}

impl<'a> Row<'a> {
    fn new(line: &Line<'a>) -> Self {
        match *line {
            Line::Link(b) => Self::Link { u: &b.url, t: &b.title, p: &b.folder },
            Line::Folder { path, open, count, empty } => {
                let (name, above) = path.split_last().map_or(("", path), |(name, above)| (name.as_str(), above));
                Self::Folder { f: name, p: above, o: open, n: count, e: empty }
            }
        }
    }
}

#[derive(Serialize)]
struct ListView<'a> {
    serial: u32,
    items: &'a [Row<'a>],
    total: usize,
    filter: &'a str,
    note: Option<&'a Note>,
    /// The row to focus.
    focus: Option<usize>,
    /// Focus the "New folder" button instead.
    new: bool,
    ask: Option<folders::AskView>,
    /// There are folder rows among them.
    tree: bool,
    /// The list is a part of the tree, opened from the bookmarks bar.
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<bar::ScopeView>,
}

/// Opens the bookmarks list (Ctrl+Shift+O; the menu). One already open is
/// drawn afresh.
pub fn open_list(app: &mut App) {
    show_list(app, |_| ());
}

/// The list: the whole tree with no search, note or question, then as
/// `start` makes it.
fn show_list(app: &mut App, start: impl FnOnce(&mut Bookmarks)) {
    // The list belongs to the browser frame: fullscreen gives way first.
    if app.win().fullscreen.on() {
        page_tools::leave_fullscreen(app);
    }
    // (Mode Hidden: nothing to close, and a handed-over webview must stay up.)
    if app.win().overlay.mode != Mode::Hidden && !showing(app, View::List) {
        overlay::close(app);
    }
    let b = &mut app.bookmarks;
    b.ensure_loaded();
    b.popups.scope = Scope::All;
    b.filter.clear();
    b.note = None;
    b.question = None;
    b.focus = None;
    start(b);
    render_list(app, false);
}

/// `keep`: an update of the open list (the search text and focus stay).
fn render_list(app: &mut App, keep: bool) {
    let b = &mut app.bookmarks;
    b.serial = b.serial.wrapping_add(1);
    b.view = View::List;
    b.editing = None;
    let ask = b.ask_view();
    let focus = b.focus.take();
    // The tree; a search is one flat list of what matches.
    let found;
    let root = b.popups.scope.root();
    let (mut lines, mut total) = if b.filter.trim().is_empty() {
        let keep = focus.as_ref().and_then(Focus::folder);
        folders::lines(b.folders.paths(), &b.file.items, b.folders.order(), &b.open, keep, root)
    } else {
        found = b.list(&b.filter);
        (found.0.iter().map(Line::Link).collect(), found.1)
    };
    b.popups.scope.drop_on_bar(&mut lines, &mut total);
    let shown = lines.iter().map(Pick::of).collect();
    let rows: Vec<Row> = lines.iter().map(Row::new).collect();
    let view = ListView {
        serial: b.serial,
        items: &rows,
        total,
        filter: &b.filter,
        note: b.note.as_ref(),
        focus: focus.as_ref().and_then(|f| f.row(&lines)),
        new: focus == Some(Focus::NewButton),
        ask,
        tree: lines.iter().any(|l| matches!(l, Line::Folder { .. })),
        scope: b.popups.scope.view(),
    };
    let Ok(json) = serde_json::to_string(&view) else { return };
    let height = bar::list_height(&rows, view.ask.is_some());
    b.shown = shown;
    let js = format!("xbBm.list({json},{keep})");
    let bounds = bar::list_rect(&app.bookmarks.popups.scope, win_size(app), height, app.top_rows());
    overlay::show(app, Mode::Bookmarks, js, bounds);
}

// --------------------------------------------------------- import/export

/// What the last import or export did, for the line under the list: `k` is
/// a code the page has a sentence for, `a` and `s` the counts in it.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
struct Note {
    k: &'static str,
    a: usize,
    s: usize,
}

/// The list's import or export button: asks for the file on a thread of its
/// own (the dialog is modal to the window, the event loop keeps running),
/// which also reads or writes it there. Its result comes back as
/// `BookmarkCmd::Transferred`. One at a time; only from the open list. No
/// path or file content ever reaches the overlay.
///
/// The list is left up: the dialog taking the focus closes it (its blur),
/// and hiding it here instead would race the result when it comes back at
/// once (a late blur of the hidden page closes the list shown again).
fn start_transfer(app: &mut App, export: bool) {
    if !showing(app, View::List) || app.bookmarks.transferring {
        return;
    }
    app.bookmarks.ensure_loaded();
    let (items, folders) = if export {
        (app.bookmarks.items().to_vec(), app.bookmarks.folders.paths().to_vec())
    } else {
        (Vec::new(), Vec::new())
    };
    let kind = if export { FileDialog::SaveBookmarks } else { FileDialog::OpenBookmarks };
    let owner = native::owner_handle(&app.win().window);
    #[cfg(feature = "selftest")]
    let preset = app.bookmarks.test_pick.take();
    #[cfg(not(feature = "selftest"))]
    let preset: Option<PathBuf> = None;
    let proxy = app.proxy().clone();
    // The answer goes back to the window that asked, which the dialog is
    // owned by.
    let win = app.win_id();
    app.bookmarks.transfer_win = Some(win);
    let spawned = std::thread::Builder::new().name("xb-bm-transfer".into()).spawn(move || {
        let done = match preset.or_else(|| native::pick_file(owner, kind)) {
            None => Transfer::Cancelled,
            Some(path) if export => bookmarks_html::write_export(&path, &items, &folders),
            Some(path) => bookmarks_html::read_import(&path),
        };
        let _ = proxy.send_event(UserEvent::Ui(win, UiCommand::Bookmark(BookmarkCmd::Transferred(done))));
    });
    match spawned {
        Ok(_) => app.bookmarks.transferring = true,
        Err(e) => log!("no bookmark transfer thread: {e}"),
    }
}

/// Window `id` is closing: a transfer it asked for has nobody to answer to
/// (its answer is dropped), so it no longer holds up the next one.
pub fn on_window_closed(app: &mut App, id: crate::win::WinId) {
    if app.bookmarks.transfer_win == Some(id) {
        app.bookmarks.transfer_win = None;
        app.bookmarks.transferring = false;
    }
}

/// An import or export is over: an import's links are added, and the list
/// is drawn again, or comes back, with a line saying what happened (unless
/// something else took the overlay meanwhile; the import is kept either way).
fn transferred(app: &mut App, done: Transfer) {
    if !std::mem::take(&mut app.bookmarks.transferring) {
        return;
    }
    let note = |k, a, s| Some(Note { k, a, s });
    let note = match done {
        Transfer::Cancelled => None,
        Transfer::Read(found) if found.items.is_empty() => note("none-found", 0, found.dropped),
        Transfer::Read(found) => {
            let (added, skipped) = app.bookmarks.import(found.items);
            note("imported", added, skipped + found.dropped)
        }
        Transfer::Written(n) => note("exported", n, 0),
        Transfer::TooBig => note("too-big", 0, 0),
        Transfer::ReadFailed => note("read-failed", 0, 0),
        Transfer::WriteFailed => note("write-failed", 0, 0),
    };
    if app.win().overlay.mode == Mode::Hidden || showing(app, View::List) {
        show_list(app, |b| b.note = note);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::UiCommand;
    use crate::store::tests::temp_dir;
    use std::time::Duration;

    const NO: Mods = Mods { ctrl: false, shift: false, alt: false };
    const CTRL: Mods = Mods { ctrl: true, ..NO };

    fn bm(url: &str, title: &str, added: u64) -> Bookmark {
        Bookmark { url: url.into(), title: title.into(), added, folder: Folder::default() }
    }

    fn cleaned(items: Vec<Bookmark>) -> Vec<Bookmark> {
        let mut f = BookmarkFile { items };
        f.sanitize();
        f.items
    }

    #[test]
    fn sanitize_keeps_web_addresses_only() {
        let kept = cleaned(vec![
            bm("https://a.example/", "A", 1),
            bm("http://b.example/x?y=1", "B", 2),
            bm("javascript:alert(1)", "J", 3),
            bm("file:///C:/Windows/win.ini", "F", 4),
            bm("data:text/html,<b>x</b>", "D", 5),
            bm("about:blank", "", 6),
            bm("http://xb.ui/", "the browser's own page", 7),
            bm("https://c.example/\n", "control", 8),
            bm("", "", 9),
            bm("HTTPS://UPPER.example/", "scheme case", 10),
        ]);
        let urls: Vec<&str> = kept.iter().map(|b| b.url.as_str()).collect();
        assert_eq!(urls, ["https://a.example/", "http://b.example/x?y=1", "HTTPS://UPPER.example/"]);
    }

    #[test]
    fn sanitize_bounds_every_field() {
        let long_url = format!("https://a.example/{}", "x".repeat(history::MAX_TITLE * 20));
        let ok_url = format!("https://b.example/{}", "x".repeat(8 * 1024 - 30));
        let title = format!("a\u{7}b\n{}", "ü".repeat(MAX_TITLE * 2));
        let future = history::now_secs() + 1_000_000;
        let kept = cleaned(vec![
            bm(&long_url, "too long", 1),
            bm(&ok_url, "fits", 2),
            bm("https://c.example/", &title, future),
            bm("https://user:pw@d.example/page#frag", "  padded  ", 4),
        ]);
        assert_eq!(kept.len(), 3, "{kept:?}");
        assert_eq!(kept[0].url, ok_url);
        assert_eq!(kept[1].title.chars().count(), MAX_TITLE, "cut, not dropped");
        assert!(kept[1].title.starts_with("ab"), "control characters are gone: {}", &kept[1].title[..8]);
        assert!(kept[1].added <= history::now_secs(), "never from the future");
        assert_eq!(kept[2], bm("https://d.example/page#frag", "padded", 4), "no userinfo, the fragment kept, trimmed");
    }

    #[test]
    fn sanitize_drops_repeats_keeping_the_first() {
        let kept = cleaned(vec![
            bm("https://a.example/", "first", 1),
            bm("https://a.example/", "second", 2),
            bm("https://me@a.example/#", "same page", 3),
            bm("https://a.example/other", "other", 4),
            bm("https://a.example/#/inbox", "a route of the page", 5),
        ]);
        assert_eq!(
            kept.iter().map(|b| b.title.as_str()).collect::<Vec<_>>(),
            ["first", "other", "a route of the page"]
        );
    }

    #[test]
    fn sanitize_caps_the_count() {
        let many: Vec<Bookmark> = (0..MAX_ITEMS + 25).map(|i| bm(&format!("https://a.example/{i}"), "", 1)).collect();
        let kept = cleaned(many);
        assert_eq!(kept.len(), MAX_ITEMS);
        assert_eq!(kept[0].url, "https://a.example/0", "the first ones stay");
    }

    #[test]
    fn what_is_kept_always_fits_the_file() {
        // Worst case per item: an 8 KiB address and a full title.
        let items: Vec<Bookmark> = (0..2000)
            .map(|i| bm(&format!("https://a.example/{i}/{}", "x".repeat(8 * 1024 - 40)), &"ü".repeat(MAX_TITLE), 1))
            .collect();
        let kept = cleaned(items);
        assert!(kept.len() < 2000, "the byte budget stops it before the count does");
        let bytes = serde_json::to_vec(&BookmarkFile { items: kept }).unwrap().len();
        assert!((bytes as u64) < MAX_FILE_BYTES, "{bytes}");
    }

    #[test]
    fn adds_removes_renames_and_refuses_what_it_cannot_keep() {
        let mut b = Bookmarks::default();
        assert!(b.add("https://u:secret@a.example/#/inbox", "Inbox"));
        assert!(b.contains("https://a.example/#/inbox"), "stored with its fragment, without the user info");
        assert!(!b.contains("https://a.example/"), "a route is not the bare page");
        assert!(b.remove("https://a.example/#/inbox"));
        assert!(b.add("https://a.example/#", " A  page "));
        assert!(b.contains("https://a.example/"), "an empty fragment is none");
        assert_eq!(b.title_of("https://a.example/"), "A  page");
        assert!(b.add("https://a.example/", "again"), "already there: fine, unchanged");
        assert_eq!(b.items().len(), 1);
        assert_eq!(b.title_of("https://a.example/"), "A  page");
        assert!(!b.add("javascript:alert(1)", "x"));
        assert!(!b.add("about:blank", "x"));
        assert!(b.rename("https://a.example/", "New"));
        assert!(!b.rename("https://a.example/", "New"), "same title: nothing to save");
        assert!(!b.rename("https://nope.example/", "x"));
        assert!(b.remove("https://a.example/"));
        assert!(!b.remove("https://a.example/"));
        assert!(b.items().is_empty() && !b.contains("https://a.example/"));
        assert_eq!(b.bytes, 0, "the size account is back to empty");
    }

    #[test]
    fn a_full_file_takes_no_more() {
        let mut b = Bookmarks { loaded: true, ..Bookmarks::default() };
        b.set((0..MAX_ITEMS).map(|i| bm(&format!("https://a.example/{i}"), "", 1)).collect());
        assert!(!b.add("https://new.example/", "x"));
        assert!(b.remove("https://a.example/5"));
        assert!(b.add("https://new.example/", "x"));
    }

    #[test]
    fn imports_new_addresses_only_and_saves_once() {
        let dir = temp_dir("bm-import");
        let mut b = Bookmarks::new(Some(&dir));
        assert!(b.add("https://have.example/", "Mine"));
        let now = history::now_secs();
        let (added, skipped) = b.import(vec![
            bm("https://have.example/", "Theirs", 5),
            bm("https://new.example/", "New", 1_600_000_000),
            bm("https://new.example/", "Again", 1_600_000_001),
            bm("javascript:alert(1)", "x", 1),
            bm("https://user:pw@dated.example/", "No date", 0),
        ]);
        assert_eq!((added, skipped), (2, 3));
        assert_eq!(b.title_of("https://have.example/"), "Mine", "an existing bookmark stays as it is");
        assert_eq!(b.title_of("https://new.example/"), "New", "the first of a repeat wins");
        let dated = &b.items()[2];
        assert_eq!(dated.url, "https://dated.example/");
        assert!(dated.added >= now, "no date: today's");
        assert_eq!(b.import(Vec::new()), (0, 0));
        assert!(crate::store::flush(Duration::from_secs(5)));
        let mut again = Bookmarks::new(Some(&dir));
        again.ensure_loaded();
        assert_eq!(again.items(), b.items());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_later_save_says_that_a_failed_import_is_on_disk_after_all() {
        let dir = temp_dir("bm-import-later");
        let mut b = Bookmarks::new(Some(&dir));
        b.ensure_loaded();
        let (tx, rx) = std::sync::mpsc::channel();
        // A folder where the file goes: it cannot be written.
        let path = dir.join("bookmarks.json");
        std::fs::create_dir_all(&path).unwrap();
        b.import_then(vec![bm("https://a.example/", "A", 1)], move || {
            let tx = tx.clone();
            Box::new(move |ok| {
                let _ = tx.send(ok);
            })
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(false));
        std::fs::remove_dir(&path).unwrap();
        assert!(b.add("https://b.example/", "B"));
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(true));
        b.import_kept();
        assert!(b.remove("https://b.example/"));
        assert!(crate::store::flush(Duration::from_secs(10)));
        assert!(rx.try_recv().is_err(), "nothing more to tell");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_import_says_whether_it_reached_the_file() {
        let dir = temp_dir("bm-import-written");
        let ask = |b: &mut Bookmarks, url: &str| {
            let (tx, rx) = std::sync::mpsc::channel();
            let added = b.import_then(vec![bm(url, "T", 1)], move || {
                let tx = tx.clone();
                Box::new(move |ok| {
                    let _ = tx.send(ok);
                })
            });
            (added, rx.recv_timeout(Duration::from_secs(10)))
        };
        let mut b = Bookmarks::new(Some(&dir));
        assert_eq!(ask(&mut b, "https://a.example/"), (1, Ok(true)));
        assert_eq!(ask(&mut b, "https://a.example/"), (0, Ok(true)), "nothing to write");
        // A newer version's file is left alone, so nothing was brought over.
        let newer = r#"{"v":99,"items":[]}"#;
        std::fs::write(dir.join(FILE), newer).unwrap();
        let mut b = Bookmarks::new(Some(&dir));
        assert_eq!(ask(&mut b, "https://b.example/"), (1, Ok(false)));
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), newer);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_import_stops_at_the_limits() {
        let mut b = Bookmarks { loaded: true, ..Bookmarks::default() };
        b.set((0..MAX_ITEMS - 1).map(|i| bm(&format!("https://a.example/{i}"), "", 1)).collect());
        let (added, skipped) = b.import((0..3).map(|i| bm(&format!("https://b.example/{i}"), "", 1)).collect());
        assert_eq!((added, skipped), (1, 2));
        assert_eq!(b.items().len(), MAX_ITEMS);
    }

    #[test]
    fn saves_the_documented_format_and_loads_it_back() {
        let dir = temp_dir("bm-roundtrip");
        let mut b = Bookmarks::new(Some(&dir));
        assert!(b.add("https://a.example/", "A"));
        assert!(b.add("https://b.example/x", "B"));
        assert!(b.rename("https://b.example/x", "Bee"));
        assert!(b.remove("https://a.example/"));
        assert!(crate::store::flush(Duration::from_secs(5)));
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["v"], 1);
        assert_eq!(v["items"].as_array().unwrap().len(), 1);
        assert_eq!(v["items"][0]["url"], "https://b.example/x");
        assert_eq!(v["items"][0]["title"], "Bee");
        assert!(v["items"][0]["added"].is_u64());
        assert!(v["items"][0].get("folder").is_none(), "a bookmark at the top writes no folder");
        let mut again = Bookmarks::new(Some(&dir));
        again.ensure_loaded();
        assert_eq!(again.items(), b.items());
        assert!(again.contains("https://b.example/x"));
    }

    fn path(names: &[&str]) -> Folder {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn keeps_an_imports_folders_through_saves_and_renames() {
        let dir = temp_dir("bm-folders");
        let mut b = Bookmarks::new(Some(&dir));
        let news = Bookmark { folder: path(&["Bar", "News"]), ..bm("https://n.example/", "N", 1) };
        assert_eq!(b.import(vec![news, bm("https://top.example/", "T", 1)]), (2, 0));
        assert!(b.rename("https://n.example/", "Renamed"));
        assert!(b.add("https://added.example/", "A"));
        assert!(crate::store::flush(Duration::from_secs(5)));
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join(FILE)).unwrap()).unwrap();
        assert_eq!(v["items"][0]["folder"], serde_json::json!(["Bar", "News"]));
        assert!(v["items"][1].get("folder").is_none() && v["items"][2].get("folder").is_none());
        let mut again = Bookmarks::new(Some(&dir));
        again.ensure_loaded();
        assert_eq!(again.items(), b.items());
        assert_eq!(&*again.items()[0].folder, ["Bar", "News"]);
        assert_eq!(again.items()[0].title, "Renamed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_paths_are_capped_and_shared_when_already_clean() {
        let clean = path(&["Bar", "News"]);
        assert!(Arc::ptr_eq(&clean_folder(&clean), &clean), "nothing to change: the same path");
        let deep: Folder = (0..MAX_FOLDER_DEPTH + 9).map(|i| format!("f{i}")).collect();
        let cut = clean_folder(&deep);
        assert_eq!(cut.len(), MAX_FOLDER_DEPTH);
        assert_eq!(cut[..], deep[..MAX_FOLDER_DEPTH]);
        let long = "ş".repeat(MAX_FOLDER_NAME + 5);
        let odd = clean_folder(&path(&["  a\u{7}b\n ", &long, ""]));
        assert_eq!(odd[0], "ab");
        assert_eq!(odd[1].chars().count(), MAX_FOLDER_NAME);
        assert_eq!(odd[2], "", "an unnamed folder stays a folder");
        assert_eq!(clean_folder(&odd), odd, "cleaning twice changes nothing");
        // At most MAX_FOLDER_CHARS of names: one that does not fit is left
        // out, a shorter one after it may still fit.
        let n = |c: &str, len| c.repeat(len);
        let names = [n("a", 120), n("b", 120), n("c", 120), n("d", 120), n("e", 100), n("f", 30)];
        let kept = clean_folder(&names.iter().cloned().collect());
        assert_eq!(kept[..], [&names[..4], &names[5..]].concat(), "480 + 100 is too many, 480 + 30 is not");
        assert!(Arc::ptr_eq(&subfolder(&kept, n("g", 3)), &kept), "too long: links stay above");
        assert_eq!(subfolder(&kept, n("g", 2)).len(), 6, "exactly MAX_FOLDER_CHARS");
        let deepest: Folder = (0..MAX_FOLDER_DEPTH).map(|i| i.to_string()).collect();
        assert!(Arc::ptr_eq(&subfolder(&deepest, "x".into()), &deepest), "too deep: links stay above");
    }

    #[test]
    fn the_file_is_read_off_the_calling_thread() {
        let dir = temp_dir("bm-preload");
        let mut first = Bookmarks::new(Some(&dir));
        assert!(first.add("https://a.example/", "A"));
        assert!(crate::store::flush(Duration::from_secs(5)));
        let mut b = Bookmarks::new(Some(&dir));
        let (tx, rx) = mpsc::channel();
        let caller = std::thread::current().id();
        b.preload(move || {
            let _ = tx.send(std::thread::current().id());
        });
        assert_ne!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), caller);
        assert!(!b.contains("https://a.example/"), "not taken before poll");
        assert!(b.poll() && !b.poll());
        assert!(b.contains("https://a.example/"));
        // The store came back with it: changes are saved.
        assert!(b.add("https://b.example/", "B"));
        assert!(crate::store::flush(Duration::from_secs(5)));
        let mut again = Bookmarks::new(Some(&dir));
        again.ensure_loaded();
        assert_eq!(again.items().len(), 2);
        // A change before the read finished waits for it, then applies.
        let mut c = Bookmarks::new(Some(&dir));
        c.preload(|| {});
        assert!(c.remove("https://a.example/"));
        assert_eq!(c.items().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hostile_file_loads_sanitized() {
        let dir = temp_dir("bm-hostile");
        let big_title = "T".repeat(100_000);
        let file = serde_json::json!({
            "v": 1,
            "items": [
                {"url": "https://ok.example/", "title": "ok", "added": 5},
                {"url": "javascript:alert(document.cookie)", "title": "x", "added": 1},
                {"url": "file:///C:/Users/", "title": "x", "added": 1},
                {"url": "https://big.example/", "title": big_title, "added": 1},
                {"url": "https://ok.example/", "title": "duplicate", "added": 9},
                {"url": "https://me:pw@ok.example/", "title": "duplicate too", "added": 9},
                {"url": 5, "title": "wrong type"},
                {"title": "no url"},
                null,
                42,
                "https://string.example/",
                {"url": "https://nots.example/", "added": -1},
                {"url": "https://noextras.example/", "extra": {"deep": [1, 2, 3]}},
                {"url": "https://f1.example/", "folder": "Bar"},
                {"url": "https://f2.example/", "folder": ["Bar", 5]},
                {"url": "https://f3.example/", "folder": {"name": "Bar"}},
                {"url": "https://f4.example/", "folder": null},
                {"url": "https://f5.example/", "folder": ["Bar", "  </H3><script>\u{1}  "]},
                {"url": "https://f6.example/", "folder": vec!["deep"; 1000]},
                {"url": "https://f7.example/", "folder": ["N".repeat(100_000)]},
            ],
            "unknown": true
        });
        std::fs::write(dir.join(FILE), file.to_string()).unwrap();
        let mut b = Bookmarks::new(Some(&dir));
        b.ensure_loaded();
        let urls: Vec<&str> = b.items().iter().map(|b| b.url.as_str()).collect();
        assert_eq!(&urls[..3], ["https://ok.example/", "https://big.example/", "https://noextras.example/"]);
        assert_eq!(b.items()[0].title, "ok", "the first of the repeats stays");
        assert_eq!(b.items()[1].title.chars().count(), MAX_TITLE);
        assert!(b.contains("https://ok.example/") && !b.contains("javascript:alert(document.cookie)"));
        // A folder that is not a list of names puts the bookmark at the top;
        // one that is gets cleaned and capped.
        let folder = |u: &str| b.items().iter().find(|i| i.url == u).map(|i| i.folder.to_vec());
        for u in ["https://f1.example/", "https://f2.example/", "https://f3.example/", "https://f4.example/"] {
            assert_eq!(folder(u), Some(Vec::new()), "{u}");
        }
        assert_eq!(folder("https://f5.example/"), Some(vec!["Bar".to_string(), "</H3><script>".to_string()]));
        assert_eq!(folder("https://f6.example/").map(|f| f.len()), Some(MAX_FOLDER_DEPTH));
        assert_eq!(folder("https://f7.example/").map(|f| f[0].chars().count()), Some(MAX_FOLDER_NAME));
        assert_eq!(urls.len(), 10);
    }

    #[test]
    fn a_file_that_is_not_a_bookmark_file_is_set_aside() {
        let dir = temp_dir("bm-garbage");
        for (i, text) in ["not json", "[1,2]", r#"{"v":1,"items":"x"}"#, r#"{"items":[]}"#].into_iter().enumerate() {
            std::fs::write(dir.join(FILE), text).unwrap();
            let mut b = Bookmarks::new(Some(&dir));
            b.ensure_loaded();
            assert!(b.items().is_empty(), "case {i}");
            assert!(dir.join("bookmarks.json.corrupt").exists(), "case {i}");
            let _ = std::fs::remove_file(dir.join("bookmarks.json.corrupt"));
        }
        // Over the size limit: not read at all.
        std::fs::write(dir.join(FILE), vec![b' '; MAX_FILE_BYTES as usize + 1]).unwrap();
        let mut b = Bookmarks::new(Some(&dir));
        b.ensure_loaded();
        assert!(b.items().is_empty());
    }

    #[test]
    fn the_list_filters_and_shows_the_newest_first() {
        let mut b = Bookmarks { loaded: true, ..Bookmarks::default() };
        b.set(vec![
            bm("https://old.example/", "Old stuff", 10),
            bm("https://new.example/", "Fresh", 30),
            bm("https://mid.example/a", "Middle", 20),
        ]);
        let urls = |f: &str| b.list(f).0.into_iter().map(|b| b.url).collect::<Vec<_>>();
        assert_eq!(urls(""), ["https://new.example/", "https://mid.example/a", "https://old.example/"]);
        assert_eq!(urls("mid"), ["https://mid.example/a"], "address");
        assert_eq!(urls("STUFF"), ["https://old.example/"], "title, any case");
        assert_eq!(urls("https://www.new"), ["https://new.example/"], "typed like the address bar");
        assert!(urls("zzz").is_empty());
        assert_eq!(b.list("example").1, 3);
    }

    #[test]
    fn the_list_matches_a_dotted_or_dotless_i_with_any_i() {
        let mut b = Bookmarks { loaded: true, ..Bookmarks::default() };
        b.set(vec![
            bm("https://a.example/", "İstanbul", 10),
            bm("https://b.example/", "ıstanbul", 20),
            bm("https://c.example/", "Ice", 30),
        ]);
        let urls = |f: &str| b.list(f).0.into_iter().map(|b| b.url).collect::<Vec<_>>();
        assert_eq!(urls("istanbul"), ["https://b.example/", "https://a.example/"]);
        assert_eq!(urls("ISTANBUL"), ["https://b.example/", "https://a.example/"]);
        assert_eq!(urls("İstanbul"), ["https://b.example/", "https://a.example/"]);
        assert_eq!(urls("ice"), ["https://c.example/"], "English as before");
        assert_eq!(urls("ICE"), ["https://c.example/"]);
    }

    /// A stand-in for history in the ranking.
    struct Fake(Vec<(&'static str, &'static str, u32)>);

    impl SuggestSource for Fake {
        fn each<'s>(&'s self, f: &mut dyn FnMut(Candidate<'s, '_>)) {
            for (url, title, count) in &self.0 {
                let (key, tkey) = (history::url_key(url), history::search_fold(title));
                f(Candidate {
                    url,
                    title,
                    key: &key,
                    tkey: &tkey,
                    last: history::now_secs(),
                    count: *count,
                    weight: 1.0,
                });
            }
        }
    }

    #[test]
    fn bookmarks_rank_above_equal_history_and_share_a_row() {
        let mut b = Bookmarks { loaded: true, ..Bookmarks::default() };
        b.set(vec![bm("https://marked.example/", "Marked page", 1), bm("https://both.example/", "Both", 1)]);
        let history = Fake(vec![
            ("https://plain.example/", "Plain page", 1),
            ("https://both.example/", "Both", 1),
            ("https://marked.example/old", "", 0),
        ]);
        let found = history::rank("page", &[&history, &b], history::now_secs(), history::SUGGESTIONS);
        let urls: Vec<&str> = found.iter().map(|s| s.u.as_str()).collect();
        let at = |u: &str| urls.iter().position(|x| *x == u).unwrap_or(usize::MAX);
        assert!(at("https://marked.example/") < at("https://plain.example/"), "{urls:?}");
        // "both" is a prefix-less title match like the others; it is in one row.
        let found = history::rank("both", &[&history, &b], history::now_secs(), history::SUGGESTIONS);
        assert_eq!(found.iter().filter(|s| s.u == "https://both.example/").count(), 1, "{found:?}");
        assert!(found.len() <= history::SUGGESTIONS);
    }

    #[test]
    fn only_eight_suggestions_come_out_in_total() {
        let mut b = Bookmarks { loaded: true, ..Bookmarks::default() };
        b.set((0..20).map(|i| bm(&format!("https://site.example/b{i}"), "", 1)).collect());
        let history = Fake((0..20).map(|_| ("https://site.example/h", "", 1)).collect());
        let found = history::rank("site", &[&history, &b], history::now_secs(), history::SUGGESTIONS);
        assert_eq!(found.len(), history::SUGGESTIONS);
    }

    #[test]
    fn parses_bookmark_messages() {
        let p = |m: &str| UiCommand::parse(m);
        let bm = |c| Some(UiCommand::Bookmark(c));
        assert_eq!(p("bm-star:700:20"), bm(BookmarkCmd::Star { x: 700, w: 20 }));
        assert_eq!(p("bm-star-press"), bm(BookmarkCmd::Press));
        assert_eq!(p("bm-star-press:1"), None);
        assert_eq!(p("bm-anchor:0:0"), bm(BookmarkCmd::Anchor { x: 0, w: 0 }));
        assert_eq!(p("bm-save:My: title"), bm(BookmarkCmd::Save("My: title".into())), "only the first colon splits");
        assert_eq!(p("bm-save"), bm(BookmarkCmd::Save(String::new())));
        assert_eq!(p("bm-remove"), bm(BookmarkCmd::Remove));
        assert_eq!(p("bm-filter"), bm(BookmarkCmd::Filter(String::new())));
        assert_eq!(p("bm-filter:a:b"), bm(BookmarkCmd::Filter("a:b".into())));
        assert_eq!(p("bm-open:3:7:s"), bm(BookmarkCmd::Open { serial: 3, i: 7, tab: false }));
        assert_eq!(p("bm-open:3:7:t"), bm(BookmarkCmd::Open { serial: 3, i: 7, tab: true }));
        assert_eq!(p("bm-delete:3:0"), bm(BookmarkCmd::Delete { serial: 3, i: 0 }));
        assert_eq!(p("bm-import"), bm(BookmarkCmd::Import));
        assert_eq!(p("bm-export"), bm(BookmarkCmd::Export));
        assert_eq!(p("bm-folder-new"), bm(BookmarkCmd::Folder(FolderCmd::New)));
        for bad in [
            "bm-import:C:/x.html",
            "bm-export:C:/x.html",
            "bm-import:",
            "bm-export:1",
            "bm-transferred",
            "bm-star",
            "bm-star:1",
            "bm-star:-1:2",
            "bm-star:1:70000",
            "bm-star:x:y",
            "bm-anchor",
            "bm-anchor:1:",
            "bm-remove:1",
            "bm-open",
            "bm-open:1:2",
            "bm-open:1:2:x",
            "bm-open:1:2:",
            "bm-open:a:2:s",
            "bm-open:1:-2:s",
            "bm-delete",
            "bm-delete:1",
            "bm-delete:1:-1",
            "bm-delete:1:2:3",
            "bm-list",
            "bm-",
            "bm-add:https://a.example/",
        ] {
            assert_eq!(p(bad), None, "{bad:?}");
        }
        assert_eq!(p(&format!("bm-save:{}", "a".repeat(MAX_TITLE_ARG + 1))), None);
        assert_eq!(p(&format!("bm-filter:{}", "a".repeat(overlay::MAX_FILTER + 1))), None);
        // Every name that is routed here parses; none is parsed twice.
        for name in BookmarkCmd::NAMES {
            assert!(!crate::overlay::OverlayCmd::NAMES.contains(name), "{name}");
        }
    }

    #[test]
    fn maps_the_bookmark_keys() {
        assert_eq!(BookmarkKey::from_key(0x44, CTRL), Some(BookmarkKey::Toggle));
        assert_eq!(BookmarkKey::from_key(0x4F, Mods { shift: true, ..CTRL }), Some(BookmarkKey::List));
        assert_eq!(BookmarkKey::from_key(0x44, NO), None, "plain D types a letter");
        assert_eq!(BookmarkKey::from_key(0x44, Mods { shift: true, ..CTRL }), None);
        assert_eq!(BookmarkKey::from_key(0x4F, CTRL), None, "Ctrl+O is not ours");
        assert_eq!(BookmarkKey::from_key(0x4F, Mods { shift: true, ..NO }), None);
        for key in [0x44, 0x4F] {
            for shift in [false, true] {
                let altgr = Mods { ctrl: true, shift, alt: true };
                assert_eq!(BookmarkKey::from_key(key, altgr), None, "AltGr is a character, not a shortcut");
            }
        }
    }

    #[test]
    fn the_editor_hangs_under_the_star_inside_the_window() {
        let parts = |r: Rect| {
            let (p, s) = (r.position.to_logical::<f64>(1.0), r.size.to_logical::<f64>(1.0));
            (p.x, p.y, s.width, s.height)
        };
        let size = LogicalSize::new(1200.0, 800.0);
        // Right edge at the star's right edge (700 + 20).
        assert_eq!(parts(editor_rect(size, (700, 20), EDITOR_H, TopRows::NORMAL)), (400.0, 74.0, 320.0, 156.0));
        // Star unknown: at the window's right.
        assert_eq!(parts(editor_rect(size, (0, 0), EDITOR_H, TopRows::NORMAL)), (872.0, 74.0, 320.0, 156.0));
        // Star near the left edge or the right edge: never outside.
        assert_eq!(parts(editor_rect(size, (100, 20), EDITOR_H, TopRows::NORMAL)).0, 0.0);
        assert_eq!(parts(editor_rect(size, (1190, 20), EDITOR_H, TopRows::NORMAL)).0, 872.0);
        // A small window: narrower, shorter.
        let small = LogicalSize::new(300.0, 120.0);
        assert_eq!(parts(editor_rect(small, (250, 20), EDITOR_FOLDERS_H, TopRows::NORMAL)), (0.0, 74.0, 284.0, 38.0));
    }
}
