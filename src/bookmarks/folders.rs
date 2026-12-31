//! Bookmark folders. A bookmark's place is its `folder` path, a field of
//! `bookmarks.json` that older versions keep too. A folder without bookmarks
//! has no place in that file, so the folders made by hand, and those their
//! last bookmark has left, are listed in `bookmark-folders.json`
//! (`{"v":1,"folders":[["Work","Docs"]]}`, see `store`). A file of its own on
//! purpose: an older Taser rewrites `bookmarks.json` with the fields it knows
//! and never touches this one. The same file keeps the order the user gave the
//! bookmarks bar (`order`, see `arrange`).
//!
//! A folder is its path: two in one place cannot share a name. The overlay
//! never sends a path, only the number of a row or choice it was shown.

use super::arrange::{Key, MAX_ORDER, Ranks};
use super::{
    BUDGET, Bookmark, Bookmarks, Folder, LIST_MAX, View, clean, clean_folder, encoded_len, folder_name, shown_name,
    subfolder,
};
use crate::app::App;
use crate::history;
use crate::store::{Store, Stored};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub const FILE: &str = "bookmark-folders.json";
/// Most folders listed in the file.
pub const MAX_FOLDERS: usize = 1000;
/// Larger files are not read and not written (`MAX_FOLDERS` paths of the
/// longest names are about half of this).
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Most folders the editor offers.
const MAX_CHOICES: usize = 200;
/// Most folder rows in the list, and most bookmark rows with them (one folder,
/// or the top level, has at most `LIST_MAX` of those).
const MAX_FOLDER_ROWS: usize = 400;
const MAX_LINK_ROWS: usize = 600;
/// Longest folder name accepted over IPC (bytes): `MAX_FOLDER_NAME`
/// characters.
const MAX_NAME_ARG: usize = super::MAX_FOLDER_NAME * 4;

// ------------------------------------------------------------------ file

#[derive(Serialize, Deserialize, Default, Debug)]
#[serde(default)]
pub struct FolderFile {
    #[serde(deserialize_with = "lenient")]
    pub folders: Vec<Vec<String>>,
    /// Left out until the bar has been arranged.
    #[serde(deserialize_with = "lenient_order", skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<Key>,
}

/// The paths of an array, each read on its own: one that is not an array of
/// strings is skipped, not fatal to the file.
fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Vec<String>>, D::Error> {
    let raw = Vec::<serde_json::Value>::deserialize(d)?;
    Ok(raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

/// The order, read the same way; what is not an array at all reads as none,
/// so that it cannot take the folders with it.
fn lenient_order<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Key>, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Array(raw) => raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect(),
        _ => Vec::new(),
    })
}

impl Stored for FolderFile {
    const NAME: &'static str = FILE;
    const MAX_BYTES: u64 = MAX_FILE_BYTES;

    fn sanitize(&mut self) {
        let mut seen = HashSet::new();
        self.folders = std::mem::take(&mut self.folders)
            .into_iter()
            .map(|f| clean_folder(&f.into()).to_vec())
            .filter(|f| !f.is_empty() && seen.insert(f.clone()))
            .take(MAX_FOLDERS)
            .collect();
        // A name no folder or bookmark can have names nothing.
        let now = history::now_secs();
        let fit = |key: &Key| match key {
            Key::Folder(name) => !name.is_empty() && clean_folder(&vec![name.clone()].into()).first() == Some(name),
            Key::Link(url) => {
                let link = Bookmark { url: url.clone(), title: String::new(), added: 0, folder: Folder::default() };
                clean(link, now).is_some_and(|b| b.url == *url)
            }
        };
        let mut seen = HashSet::new();
        self.order.retain(|key| fit(key) && seen.insert(key.clone()));
        self.order.truncate(MAX_ORDER);
    }
}

/// The listed folders and their file.
#[derive(Default)]
pub struct Listed {
    store: Option<Store<FolderFile>>,
    paths: Vec<Folder>,
    order: Vec<Key>,
    /// Counts the changes to `paths` and `order` (`Bookmarks::revision`).
    revision: u64,
}

impl Listed {
    pub fn new(dir: Option<&Path>) -> Self {
        Self { store: dir.map(Store::new), ..Self::default() }
    }

    /// Reads the file (on whichever thread reads the bookmarks).
    pub fn load(&mut self) {
        if let Some(store) = &mut self.store {
            let file = store.load().value;
            self.paths = file.folders.into_iter().map(Folder::from).collect();
            self.order = file.order;
        }
    }

    pub fn paths(&self) -> &[Folder] {
        &self.paths
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn order(&self) -> &[Key] {
        &self.order
    }

    /// Keeps a new order.
    pub fn arrange(&mut self, order: Vec<Key>) {
        if self.order != order {
            self.order = order;
            self.save();
        }
    }

    fn save(&mut self) {
        self.revision += 1;
        if let Some(store) = &mut self.store {
            let folders = self.paths.iter().map(|f| f.to_vec()).collect();
            store.save(&FolderFile { folders, order: self.order.clone() });
        }
    }
}

// ------------------------------------------------------------------ tree

/// Sibling folders are in the order of this.
fn by_name(name: &str) -> (String, &str) {
    (history::search_fold(name), name)
}

/// Adds the folders that `paths` (all in one folder) have at `depth`, each
/// followed by those in it, until `into` holds `max`. Only the names on the
/// way there are sorted: an import's thousands of others cost one look each.
fn tree_order<'a>(paths: Vec<&'a [String]>, depth: usize, max: usize, into: &mut Vec<&'a [String]>) {
    let mut under: HashMap<&'a str, Vec<&'a [String]>> = HashMap::new();
    for path in paths {
        if let Some(name) = path.get(depth) {
            under.entry(name).or_default().push(path);
        }
    }
    let mut under: Vec<_> = under.into_iter().collect();
    under.sort_by_cached_key(|(name, _)| by_name(name));
    for (_, paths) in under {
        if into.len() >= max {
            return;
        }
        // Each has a name at `depth`.
        let Some(&first) = paths.first() else { continue };
        into.push(&first[..=depth]);
        tree_order(paths, depth + 1, max, into);
    }
}

/// A row of the list as a tree.
#[derive(Debug)]
pub enum Line<'a> {
    Folder {
        path: &'a [String],
        open: bool,
        /// Bookmarks in it and below.
        count: usize,
        /// Neither a bookmark nor a folder in it.
        empty: bool,
    },
    Link(&'a Bookmark),
}

/// What is directly in the top level or in an open folder that has a row.
#[derive(Default)]
struct Level<'a> {
    folders: Vec<&'a [String]>,
    links: Vec<&'a Bookmark>,
}

/// A folder that has a row, or would have one if all fit.
#[derive(Default)]
struct Held {
    count: usize,
    /// There is a folder in it.
    subfolders: bool,
}

/// The most rows each group of `sizes` may show so that together they show at
/// most `budget`: the small ones whole, the others an equal part.
fn share(mut sizes: Vec<usize>, budget: usize) -> usize {
    sizes.sort_unstable();
    let mut left = budget;
    let mut groups = sizes.len();
    for size in sizes {
        if size > left / groups {
            return left / groups;
        }
        left -= size;
        groups -= 1;
    }
    budget
}

struct Tree<'a, 'o> {
    levels: HashMap<&'a [String], Level<'a>>,
    held: HashMap<&'a [String], Held>,
    open: &'o HashSet<Folder>,
    /// A closed folder that keeps its row as the open ones do.
    keep: Option<&'o [String]>,
    /// Most folders, and most bookmarks, shown directly in one place.
    folder_share: usize,
    link_share: usize,
    rows: Vec<Line<'a>>,
}

impl<'a> Tree<'a, '_> {
    /// The folders of `parent` (an open one followed by what is in it), then
    /// its bookmarks. At most `MAX_FOLDER_DEPTH` deep.
    fn walk(&mut self, parent: &[String]) {
        let Some(level) = self.levels.remove(parent) else { return };
        // When not all fit, the open ones and `keep` keep their rows.
        let keeps = |p: &[String]| self.open.contains(p) || self.keep == Some(p);
        let kept: Vec<bool> = level.folders.iter().map(|p| keeps(p)).collect();
        let mut kept_left = kept.iter().filter(|k| **k).count().min(self.folder_share);
        let mut others_left = self.folder_share - kept_left;
        for (path, kept) in level.folders.into_iter().zip(kept) {
            let open = self.open.contains(path);
            let left = if kept { &mut kept_left } else { &mut others_left };
            if *left == 0 {
                continue;
            }
            *left -= 1;
            let held = self.held.get(path);
            let count = held.map_or(0, |h| h.count);
            let empty = count == 0 && !held.is_some_and(|h| h.subfolders);
            self.rows.push(Line::Folder { path, open, count, empty });
            if open {
                self.walk(path);
            }
        }
        self.rows.extend(level.links.into_iter().take(self.link_share).map(Line::Link));
    }
}

/// The list as a tree: what is in the folder at `root` (empty: the top level)
/// and in the `open` folders under it, folders by name, bookmarks newest
/// first; on the top level what `order` names comes first, in its sequence.
/// Also how many rows there are: of more than fit, each open folder shows its
/// part. `keep`: a folder that is about to get the focus, so it has a row.
pub fn lines<'a>(
    listed: &'a [Folder],
    items: &'a [Bookmark],
    order: &[Key],
    open: &HashSet<Folder>,
    keep: Option<&[String]>,
    root: &[String],
) -> (Vec<Line<'a>>, usize) {
    let mut levels: HashMap<&[String], Level> = HashMap::new();
    let mut held: HashMap<&[String], Held> = HashMap::new();
    let top = root.len();
    let listed = listed.iter().map(|path| (path, None));
    // Newest added first, for the sort below.
    let items = items.iter().rev().map(|b| (&b.folder, Some(b)));
    for (path, link) in listed.chain(items).filter(|(path, _)| path.starts_with(root)) {
        let open_to = top + (top + 1..=path.len()).take_while(|&n| open.contains(&path[..n])).count();
        // The folders on the way that have a row: the open ones and the next.
        for n in top + 1..=path.len().min(open_to + 1) {
            let folder = match held.entry(&path[..n]) {
                Entry::Occupied(e) => e.into_mut(),
                Entry::Vacant(e) => {
                    levels.entry(&path[..n - 1]).or_default().folders.push(&path[..n]);
                    e.insert(Held::default())
                }
            };
            folder.count += usize::from(link.is_some());
            folder.subfolders |= n < path.len();
        }
        if let Some(b) = link.filter(|_| open_to == path.len()) {
            levels.entry(path).or_default().links.push(b);
        }
    }
    let ranks = Ranks::new(order);
    for (at, level) in &mut levels {
        // The order is of the top level only. It is applied before the shares
        // are cut, so what it names keeps its row.
        let top = at.is_empty();
        level.folders.sort_by_cached_key(|path| {
            let rank = if top { ranks.folder(path) } else { usize::MAX };
            (rank, path.last().map(|name| by_name(name)))
        });
        // Stable, as `Bookmarks::list`: the later of one second comes first.
        level.links.sort_by_key(|b| (if top { ranks.link(&b.url) } else { usize::MAX }, Reverse(b.added)));
    }
    let total = levels.values().map(|l| l.folders.len() + l.links.len()).sum();
    let folder_share = share(levels.values().map(|l| l.folders.len()).collect(), MAX_FOLDER_ROWS);
    let link_sizes = levels.values().map(|l| l.links.len().min(LIST_MAX)).collect();
    let link_share = share(link_sizes, MAX_LINK_ROWS).min(LIST_MAX);
    let mut tree = Tree { levels, held, open, keep, folder_share, link_share, rows: Vec::new() };
    tree.walk(root);
    let rows = if root.is_empty() { ranks.interleave(tree.rows) } else { tree.rows };
    (rows, total)
}

// ------------------------------------------------------------ operations

/// Why a folder could not be made or renamed: a code the page has a sentence
/// for.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FolderError {
    /// No name (spaces and control characters do not count).
    Empty,
    /// There is one of that name in that place.
    Taken,
    /// Over `MAX_FOLDER_DEPTH` folders or `MAX_FOLDER_CHARS` characters.
    Deep,
    /// Over `MAX_FOLDERS` or the bookmarks file's size limit.
    Full,
}

impl Bookmarks {
    /// Whether there is a folder at `path`.
    pub fn has_folder(&self, path: &[String]) -> bool {
        !path.is_empty()
            && (self.folders.paths.iter().any(|f| f.starts_with(path))
                || self.file.items.iter().any(|b| b.folder.starts_with(path)))
    }

    /// Whether a folder in `parent`, `except` aside, reads as `name` in the
    /// list: an old name may have characters that are not seen.
    fn name_taken(&self, parent: &[String], name: &str, except: Option<&str>) -> bool {
        self.folders.paths.iter().chain(self.file.items.iter().map(|b| &b.folder)).any(|f| {
            f.starts_with(parent)
                && f.get(parent.len())
                    .is_some_and(|n| Some(n.as_str()) != except && (n == name || folder_name(n) == name))
        })
    }

    pub(super) fn is_empty_folder(&self, path: &[String]) -> bool {
        let inside = |f: &Folder| f.len() > path.len() && f.starts_with(path);
        !self.folders.paths.iter().any(inside) && !self.file.items.iter().any(|b| b.folder.starts_with(path))
    }

    /// Lists `path` so it stays a folder without the bookmark or folder that
    /// is leaving it, unless it or a folder in it is listed. It may hold
    /// others: it is listed all the same. (Past `MAX_FOLDERS` it goes with
    /// its last one.)
    pub(super) fn keep_folder(&mut self, path: &[String]) {
        let listed = &mut self.folders;
        if path.is_empty() || listed.paths.len() >= MAX_FOLDERS || listed.paths.iter().any(|f| f.starts_with(path)) {
            return;
        }
        listed.paths.push(path.into());
        listed.save();
    }

    /// Makes folder `name` in `parent` (empty: at the top); its path.
    pub fn create_folder(&mut self, parent: &Folder, name: &str) -> Result<Folder, FolderError> {
        self.ensure_loaded();
        let name = folder_name(name);
        if name.is_empty() {
            return Err(FolderError::Empty);
        }
        let taken = self.name_taken(parent, &name, None);
        let path = subfolder(parent, name);
        if path.len() == parent.len() {
            return Err(FolderError::Deep);
        }
        if taken {
            return Err(FolderError::Taken);
        }
        if self.folders.paths.len() >= MAX_FOLDERS {
            return Err(FolderError::Full);
        }
        self.folders.paths.push(path.clone());
        self.folders.save();
        Ok(path)
    }

    /// Renames the folder at `path`, and with it the path of everything in
    /// it; all or nothing. Its new path.
    pub fn rename_folder(&mut self, path: &[String], name: &str) -> Result<Folder, FolderError> {
        self.ensure_loaded();
        let name = folder_name(name);
        let Some((old, parent)) = path.split_last() else { return Err(FolderError::Empty) };
        if name.is_empty() {
            return Err(FolderError::Empty);
        }
        // The field starts with what shows of the old name: as it was, it
        // renames nothing.
        if *old == name || folder_name(old) == name {
            return Ok(path.into());
        }
        if self.name_taken(parent, &name, Some(old)) {
            return Err(FolderError::Taken);
        }
        let new: Folder = parent.iter().cloned().chain(std::iter::once(name)).collect();
        self.repath(path, &new)?;
        Ok(new)
    }

    /// Moves the folder at `path` into the folder `into` with everything in
    /// it; all or nothing. Its new path: the old one if `into` is the folder
    /// itself or inside it.
    pub fn move_folder(&mut self, path: &[String], into: &[String]) -> Result<Folder, FolderError> {
        self.ensure_loaded();
        let Some((name, parent)) = path.split_last() else { return Err(FolderError::Empty) };
        if into.starts_with(path) || into == parent {
            return Ok(path.into());
        }
        if self.name_taken(into, name, None) {
            return Err(FolderError::Taken);
        }
        let new: Folder = into.iter().chain(std::iter::once(name)).cloned().collect();
        if clean_folder(&new) != new {
            return Err(FolderError::Deep);
        }
        self.repath(path, &new)?;
        // Only now: what was listed in the moved folder stood for the one it
        // left until here.
        self.keep_folder(parent);
        self.forget_gone();
        Ok(new)
    }

    /// Gives the folder at `path` the path `new`, and with it everything in
    /// it; all or nothing.
    fn repath(&mut self, path: &[String], new: &Folder) -> Result<(), FolderError> {
        let to = |f: &[String]| -> Folder { new.iter().chain(&f[path.len()..]).cloned().collect() };
        let mut moved: HashMap<Folder, Folder> = HashMap::new();
        for f in self.folders.paths.iter().chain(self.file.items.iter().map(|b| &b.folder)) {
            if f.starts_with(path) && !moved.contains_key(f) {
                let target = to(f);
                // A longer name can push a deep path over the limit.
                if clean_folder(&target) != target {
                    return Err(FolderError::Deep);
                }
                moved.insert(f.clone(), target);
            }
        }
        let mut bytes = self.bytes;
        let mut changed = Vec::new();
        for (i, b) in self.file.items.iter().enumerate() {
            let Some(target) = moved.get(&b.folder) else { continue };
            let next = Bookmark { folder: target.clone(), ..b.clone() };
            bytes = bytes.saturating_sub(encoded_len(b)).saturating_add(encoded_len(&next));
            changed.push((i, next));
        }
        if bytes > BUDGET {
            return Err(FolderError::Full);
        }
        for f in &mut self.folders.paths {
            if let Some(target) = moved.get(f) {
                *f = target.clone();
            }
        }
        self.open =
            std::mem::take(&mut self.open).into_iter().map(|f| if f.starts_with(path) { to(&f) } else { f }).collect();
        // A renamed folder of the top level keeps its place on the bar.
        if let ([old], [name]) = (path, &new[..]) {
            // A key left over under the new name would make two of it.
            self.folders.order.retain(|key| !matches!(key, Key::Folder(n) if n == name));
            for key in &mut self.folders.order {
                if matches!(key, Key::Folder(n) if n == old) {
                    *key = Key::Folder(name.clone());
                }
            }
        }
        self.folders.save();
        if !changed.is_empty() {
            self.bytes = bytes;
            for (i, b) in changed {
                self.file.items[i] = b;
            }
            self.save();
        }
        Ok(())
    }

    /// Deletes the folder at `path` with every folder and bookmark in it.
    pub fn delete_folder(&mut self, path: &[String]) {
        self.ensure_loaded();
        // The empty path would be everything.
        let Some((_, parent)) = path.split_last() else { return };
        let before = self.file.items.len();
        let (urls, bytes) = (&mut self.urls, &mut self.bytes);
        self.file.items.retain(|b| {
            let gone = b.folder.starts_with(path);
            if gone {
                urls.remove(&b.url);
                *bytes = bytes.saturating_sub(encoded_len(b));
            }
            !gone
        });
        if self.file.items.len() != before {
            self.save();
        }
        self.folders.paths.retain(|f| !f.starts_with(path));
        // Only now: a listed folder in `path` stood for the parent until here.
        self.keep_folder(parent);
        self.forget_gone();
        self.folders.save();
        self.open.retain(|f| !f.starts_with(path));
    }

    /// Puts `url`'s bookmark into `folder`. `Full`: the file cannot take the
    /// longer path, and it stays where it was.
    pub fn move_to(&mut self, url: &str, folder: &Folder) -> Result<(), FolderError> {
        self.ensure_loaded();
        let Some(i) = self.position(url) else { return Ok(()) };
        let old = &self.file.items[i];
        if old.folder == *folder {
            return Ok(());
        }
        let next = Bookmark { folder: folder.clone(), ..old.clone() };
        let bytes = self.bytes.saturating_sub(encoded_len(old)).saturating_add(encoded_len(&next));
        if bytes > BUDGET {
            return Err(FolderError::Full);
        }
        let from = old.folder.clone();
        self.keep_folder(&from);
        self.bytes = bytes;
        self.file.items[i] = next;
        self.forget_gone();
        self.save();
        Ok(())
    }

    /// Drops from the bar's order what is no longer on the top level, so that
    /// the folders file keeps no address or name of what was deleted.
    pub(super) fn forget_gone(&mut self) {
        if self.folders.order.is_empty() {
            return;
        }
        let top = self.file.items.iter().filter(|b| b.folder.is_empty());
        let links: HashSet<&str> = top.map(|b| b.url.as_str()).collect();
        let paths = self.folders.paths.iter().chain(self.file.items.iter().map(|b| &b.folder));
        let names: HashSet<&str> = paths.filter_map(|f| f.first()).map(String::as_str).collect();
        let before = self.folders.order.len();
        self.folders.order.retain(|key| match key {
            Key::Folder(name) => names.contains(name.as_str()),
            Key::Link(url) => links.contains(url.as_str()),
        });
        if self.folders.order.len() != before {
            self.folders.save();
        }
    }
}

// ------------------------------------------------------------ the editor

/// A folder the editor offers.
#[derive(Serialize, Debug, PartialEq)]
pub struct Choice {
    /// Its name.
    pub n: String,
    /// The folders above it, outermost first.
    pub p: Vec<String>,
}

impl Bookmarks {
    /// Sets the editor's choices for `url`'s bookmark: the top level (the
    /// first, which the page names itself), then the folders in tree order,
    /// at most `MAX_CHOICES`, the bookmark's own always among them. Returns
    /// those after the top level and which choice is the bookmark's; none
    /// when there is no folder to choose.
    pub(super) fn offer(&mut self, url: &str) -> (Vec<Choice>, usize) {
        let own = self.position(url).map(|i| self.file.items[i].folder.clone()).unwrap_or_default();
        let paths = self.folders.paths.iter().chain(self.file.items.iter().map(|b| &b.folder)).map(|f| &f[..]);
        let mut folders = Vec::new();
        tree_order(paths.collect(), 0, MAX_CHOICES, &mut folders);
        let mut choices = vec![Folder::default()];
        choices.extend(folders.into_iter().map(Folder::from));
        let mut pick = choices.iter().position(|c| *c == own);
        if pick.is_none() {
            choices.push(own);
            pick = Some(choices.len() - 1);
        }
        let shown = choices
            .iter()
            .skip(1)
            .filter_map(|c| c.split_last())
            .map(|(n, p)| Choice { n: n.clone(), p: p.to_vec() })
            .collect();
        self.choices = choices;
        self.pick = pick.unwrap_or(0);
        (shown, self.pick)
    }

    /// The folder chosen in the editor.
    pub(super) fn picked(&self) -> Option<Folder> {
        self.choices.get(self.pick).cloned()
    }
}

// -------------------------------------------------------------- the list

/// What the row of a drawn list stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Link(String),
    Folder(Folder),
}

impl Pick {
    pub fn of(line: &Line) -> Self {
        match *line {
            Line::Link(b) => Self::Link(b.url.clone()),
            Line::Folder { path, .. } => Self::Folder(path.into()),
        }
    }
}

/// The question open above the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Form {
    /// A new folder's name; the folder it goes in (empty: the top).
    New(Folder),
    /// The new name of this folder.
    Rename(Folder),
    /// Whether to delete this folder and what is in it: the bookmarks the
    /// question said go with it.
    Delete(Folder, usize),
}

impl Form {
    pub(super) fn folder(&self) -> &Folder {
        match self {
            Self::New(f) | Self::Rename(f) | Self::Delete(f, _) => f,
        }
    }
}

#[derive(Debug)]
pub struct Question {
    form: Form,
    error: Option<FolderError>,
    /// Not drawn yet: the page fills the field and takes the focus.
    fresh: bool,
    /// The error is not drawn yet: the field takes the focus once.
    refused: bool,
}

/// Where the next drawing of the list puts the focus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Focus {
    /// This folder's row.
    Folder(Folder),
    /// The row at this place, or the last one.
    Row(usize),
    /// The "New folder" button under the list.
    NewButton,
}

impl Focus {
    /// The folder it names, if any.
    pub fn folder(&self) -> Option<&[String]> {
        if let Self::Folder(f) = self { Some(f) } else { None }
    }

    /// The row of `lines` it names, if any.
    pub fn row(&self, lines: &[Line]) -> Option<usize> {
        match self {
            Self::Folder(f) => lines.iter().position(|l| matches!(*l, Line::Folder { path, .. } if *path == **f)),
            Self::Row(i) => lines.len().checked_sub(1).map(|last| last.min(*i)),
            Self::NewButton => None,
        }
    }
}

/// The question as the page gets it.
#[derive(Serialize, Debug)]
pub struct AskView {
    kind: &'static str,
    /// The folder's name (`new`: of the folder it goes in), as `shown_name`
    /// leaves it: it is part of a sentence.
    name: String,
    /// `new`: at the top level, in no folder.
    top: bool,
    /// `delete`: the bookmarks that go with it.
    n: usize,
    error: Option<FolderError>,
    fresh: bool,
    refused: bool,
}

impl Bookmarks {
    /// The question to draw, if its folder is still there.
    pub(super) fn ask_view(&mut self) -> Option<AskView> {
        let form = &self.question.as_ref()?.form;
        let gone = !form.folder().is_empty() && !self.has_folder(form.folder());
        if gone {
            self.question = None;
        }
        let q = self.question.as_mut()?;
        let fresh = std::mem::take(&mut q.fresh);
        let refused = std::mem::take(&mut q.refused);
        let path = q.form.folder();
        let (kind, n) = match q.form {
            Form::New(_) => ("new", 0),
            Form::Rename(_) => ("rename", 0),
            Form::Delete(_, n) => ("delete", n),
        };
        let name = path.last().map(|n| shown_name(n)).unwrap_or_default();
        Some(AskView { kind, name, top: path.is_empty(), n, error: q.error, fresh, refused })
    }

    pub(super) fn ask(&mut self, form: Form) {
        self.question = Some(Question { form, error: None, fresh: true, refused: false });
    }

    /// The bookmarks in the folder at `path` and below.
    pub(super) fn held_in(&self, path: &[String]) -> usize {
        self.file.items.iter().filter(|b| b.folder.starts_with(path)).count()
    }

    /// The folder of row `i` of the list drawn as `serial`.
    fn folder_row(&self, serial: u32, i: usize) -> Option<Folder> {
        match self.shown.get(i) {
            Some(Pick::Folder(path)) if serial == self.serial => Some(path.clone()),
            _ => None,
        }
    }

    /// Opens or closes a folder of the list.
    pub(super) fn toggle(&mut self, path: Folder) {
        if !self.open.remove(&path) {
            self.open.insert(path.clone());
        }
        self.focus = Some(Focus::Folder(path));
    }

    /// The delete button of a folder's row: an empty one goes at once (the
    /// button asked for a second press), any other is asked about.
    pub(super) fn delete_row(&mut self, path: Folder) {
        if self.is_empty_folder(&path) {
            self.delete_shown(&path);
        } else {
            let n = self.held_in(&path);
            self.ask(Form::Delete(path, n));
        }
    }

    /// Deletes a folder of the list; the focus goes to the row of the folder
    /// it was in, or at the top to the row that takes its place.
    fn delete_shown(&mut self, path: &[String]) {
        let at = self.shown.iter().position(|p| matches!(p, Pick::Folder(f) if **f == *path));
        self.delete_folder(path);
        self.focus = match path.split_last() {
            Some((_, parent)) if !parent.is_empty() => Some(Focus::Folder(parent.into())),
            _ => at.map(Focus::Row),
        };
    }

    /// The name typed into the open question.
    fn submit(&mut self, name: &str) {
        let Some(form) = self.question.as_ref().map(|q| q.form.clone()) else { return };
        let done = match form {
            Form::New(parent) => self.create_folder(&parent, name),
            Form::Rename(path) => self.rename_folder(&path, name),
            Form::Delete(..) => return,
        };
        match done {
            Ok(path) => {
                self.question = None;
                // Where it now is has to be open, and not searched, for it to
                // show.
                self.filter.clear();
                for len in 1..path.len() {
                    self.open.insert(path[..len].into());
                }
                self.focus = Some(Focus::Folder(path));
            }
            Err(e) => {
                if let Some(q) = &mut self.question {
                    q.error = Some(e);
                    q.refused = true;
                }
            }
        }
    }

    /// A command of the open list; whether to draw it again.
    fn apply(&mut self, cmd: FolderCmd) -> bool {
        match cmd {
            FolderCmd::New => self.ask(Form::New(Folder::default())),
            FolderCmd::NewIn { serial, i } => {
                let Some(path) = self.folder_row(serial, i) else { return false };
                self.open.insert(path.clone());
                self.ask(Form::New(path));
            }
            FolderCmd::Rename { serial, i } => {
                let Some(path) = self.folder_row(serial, i) else { return false };
                self.ask(Form::Rename(path));
            }
            FolderCmd::Name { serial, name } => {
                if serial != self.serial {
                    return false;
                }
                self.submit(&name);
            }
            FolderCmd::Delete { serial } => {
                if serial != self.serial {
                    return false;
                }
                let Some(Question { form: Form::Delete(path, said), .. }) = &self.question else { return false };
                let (path, said) = (path.clone(), *said);
                let n = self.held_in(&path);
                // An import in another window since: ask again, never delete
                // other than what the question said.
                if n == said {
                    self.question = None;
                    self.delete_shown(&path);
                } else {
                    self.ask(Form::Delete(path, n));
                }
            }
            FolderCmd::Cancel => {
                let Some(q) = self.question.take() else { return false };
                let folder = q.form.folder();
                // Only the button under the list asks for one at the top.
                self.focus = Some(if folder.is_empty() { Focus::NewButton } else { Focus::Folder(folder.clone()) });
            }
            // The editor's, not the list's (`on_command`).
            FolderCmd::Pick { .. } => return false,
        }
        true
    }
}

// -------------------------------------------------------------- commands

/// What the overlay page may ask about folders (`bm-folder-…`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderCmd {
    /// The list's "New folder": one at the top.
    New,
    /// A folder row's "+": one inside it.
    NewIn { serial: u32, i: usize },
    /// A folder row's rename button.
    Rename { serial: u32, i: usize },
    /// The name typed for a new or renamed folder.
    Name { serial: u32, name: String },
    /// "Delete" to the question about a folder that is not empty.
    Delete { serial: u32 },
    /// The question's Cancel, or Esc in it.
    Cancel,
    /// Choice `i` of the editor drawn as `serial`.
    Pick { serial: u32, i: usize },
}

impl FolderCmd {
    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        let row = |a: &str| {
            let (g, i) = a.split_once(':')?;
            Some((g.parse::<u32>().ok()?, i.parse::<usize>().ok()?))
        };
        Some(match (name, arg) {
            ("bm-folder-new", None) => Self::New,
            ("bm-folder-new", Some(a)) => {
                let (serial, i) = row(a)?;
                Self::NewIn { serial, i }
            }
            ("bm-folder-rename", Some(a)) => {
                let (serial, i) = row(a)?;
                Self::Rename { serial, i }
            }
            ("bm-folder-name", Some(a)) => {
                let (serial, name) = a.split_once(':')?;
                if name.len() > MAX_NAME_ARG {
                    return None;
                }
                Self::Name { serial: serial.parse().ok()?, name: name.to_string() }
            }
            ("bm-folder-delete", Some(a)) => Self::Delete { serial: a.parse().ok()? },
            ("bm-folder-cancel", None) => Self::Cancel,
            ("bm-folder-pick", Some(a)) => {
                let (serial, i) = row(a)?;
                Self::Pick { serial, i }
            }
            _ => return None,
        })
    }
}

pub fn on_command(app: &mut App, cmd: FolderCmd) {
    if let FolderCmd::Pick { serial, i } = cmd {
        let open = super::showing(app, View::Editor);
        let b = &mut app.bookmarks;
        if open && serial == b.serial && i < b.choices.len() {
            b.pick = i;
        }
    } else if super::showing(app, View::List) {
        let searching = !app.bookmarks.filter.is_empty();
        if app.bookmarks.apply(cmd) {
            // A search that was just cleared is cleared in its field too.
            let keep = !searching || !app.bookmarks.filter.is_empty();
            super::render_list(app, keep);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookmarks::{MAX_FOLDER_CHARS, MAX_FOLDER_DEPTH};
    use crate::store::tests::temp_dir;

    fn path(names: &[&str]) -> Folder {
        names.iter().map(|n| n.to_string()).collect()
    }

    /// Bookmarks without files, one per (name, folder), later ones newer.
    fn with(items: &[(&str, &[&str])]) -> Bookmarks {
        let mut b = Bookmarks::new(None);
        b.import(
            items
                .iter()
                .enumerate()
                .map(|(i, (name, folder))| Bookmark {
                    url: format!("https://{name}.example/"),
                    title: name.to_string(),
                    added: i as u64 + 1,
                    folder: path(folder),
                })
                .collect(),
        );
        b
    }

    /// The tree as text: `+name(count)` closed, `-name(count)` open folders,
    /// bookmarks by title, two spaces a level.
    fn drawn(b: &Bookmarks) -> Vec<String> {
        lines(b.folders.paths(), b.items(), &[], &b.open, None, &[])
            .0
            .iter()
            .map(|line| match line {
                Line::Folder { path, open, count, .. } => {
                    let mark = if *open { '-' } else { '+' };
                    format!("{}{mark}{}({count})", "  ".repeat(path.len() - 1), path[path.len() - 1])
                }
                Line::Link(b) => format!("{}{}", "  ".repeat(b.folder.len()), b.title),
            })
            .collect()
    }

    #[test]
    fn the_tree_has_folders_first_by_name_then_bookmarks_newest_first() {
        let mut b = with(&[("a", &[]), ("b", &["zoo"]), ("c", &["Art", "old"]), ("d", &[]), ("e", &["Art"])]);
        assert_eq!(drawn(&b), ["+Art(2)", "+zoo(1)", "d", "a"]);
        b.toggle(path(&["Art"]));
        assert_eq!(drawn(&b), ["-Art(2)", "  +old(1)", "  e", "+zoo(1)", "d", "a"]);
        b.toggle(path(&["Art", "old"]));
        assert_eq!(drawn(&b)[1..3], ["  -old(1)", "    c"]);
        assert_eq!(lines(b.folders.paths(), b.items(), &[], &b.open, None, &[]).1, 7);
    }

    #[test]
    fn a_full_folder_hides_neither_folders_nor_the_top_bookmarks() {
        let row = |i: usize, folder: &[&str]| Bookmark {
            url: format!("https://{i}.example/"),
            title: String::new(),
            added: 1,
            folder: path(folder),
        };
        // Three folders of 300, and 300 at the top.
        let folders: [&[&str]; 4] = [&["a"], &["b"], &["c"], &[]];
        let items: Vec<Bookmark> = (0..1200).map(|i| row(i, folders[i % 4])).collect();
        let shown = |listed: &[Folder], open: &HashSet<Folder>| {
            let (rows, total) = lines(listed, &items, &[], open, None, &[]);
            let mut links: HashMap<String, usize> = HashMap::new();
            let mut names = Vec::new();
            for line in &rows {
                match line {
                    Line::Folder { path, .. } => names.push(path.join("/")),
                    Line::Link(b) => *links.entry(b.folder.join("/")).or_default() += 1,
                }
            }
            (names, links, total)
        };
        let (_, links, total) = shown(&[], &HashSet::new());
        assert_eq!((links[""], total), (LIST_MAX, 303), "as many as without folders");
        let open: HashSet<Folder> = [path(&["a"]), path(&["b"]), path(&["c"])].into();
        let (names, links, total) = shown(&[], &open);
        assert_eq!((names, total), (vec!["a".to_string(), "b".into(), "c".into()], 1203));
        for folder in ["a", "b", "c", ""] {
            assert_eq!(links[folder], MAX_LINK_ROWS / 4, "{folder:?} has an equal part");
        }

        // More folders than fit: the small group is whole, an open folder
        // keeps its row wherever it sorts.
        let mut listed: Vec<Folder> = (0..500).map(|i| path(&["a", &format!("{i:03}")])).collect();
        listed.extend((0..500).map(|i| path(&[&format!("z{i:03}")])));
        let open: HashSet<Folder> = [path(&["a"]), path(&["z499"])].into();
        let (names, _, _) = shown(&listed, &open);
        assert_eq!(names.len(), MAX_FOLDER_ROWS);
        for kept in ["a", "b", "c", "z499", "a/000"] {
            assert!(names.iter().any(|n| n == kept), "{kept}");
        }
        // A closed one past them has a row while it gets the focus.
        let last = path(&["z498"]);
        let rows = |keep| lines(&listed, &items, &[], &open, keep, &[]).0;
        let has = |rows: &[Line]| Focus::Folder(last.clone()).row(rows).is_some();
        assert!(!has(&rows(None)));
        assert!(has(&rows(Some(&*last))));
        assert_eq!(rows(None).len(), rows(Some(&*last)).len());
        assert_eq!(share(vec![3, 3, 3], 100), 100, "all fit");
        assert_eq!(share(vec![500, 2], 100), 98, "the small one whole");
        assert_eq!(share(Vec::new(), 100), 100);
    }

    #[test]
    fn a_folder_is_made_renamed_and_outlives_its_bookmarks() {
        let mut b = with(&[("a", &["Work", "Docs"])]);
        let work = path(&["Work"]);
        assert_eq!(b.create_folder(&Folder::default(), "  \u{7} "), Err(FolderError::Empty));
        assert_eq!(b.create_folder(&Folder::default(), "Work"), Err(FolderError::Taken), "an import's folder");
        assert_eq!(b.create_folder(&work, " Mail "), Ok(path(&["Work", "Mail"])));
        assert!(b.is_empty_folder(&path(&["Work", "Mail"])));
        assert!(!b.is_empty_folder(&work));

        b.toggle(work.clone());
        assert_eq!(b.rename_folder(&work, "Job"), Ok(path(&["Job"])));
        assert_eq!(drawn(&b), ["-Job(1)", "  +Docs(1)", "  +Mail(0)"]);
        assert_eq!(b.items()[0].folder, path(&["Job", "Docs"]));
        assert_eq!(b.create_folder(&Folder::default(), "Other"), Ok(path(&["Other"])));
        assert_eq!(b.rename_folder(&path(&["Job"]), "Other"), Err(FolderError::Taken));
        assert_eq!(b.rename_folder(&path(&["Job"]), ""), Err(FolderError::Empty));
        assert_eq!(b.rename_folder(&[], "x"), Err(FolderError::Empty), "the top has no name");

        // The last bookmark leaves by being removed, or moved.
        assert!(b.remove("https://a.example/"));
        assert!(b.has_folder(&path(&["Job", "Docs"])), "still there, empty");
        let mut b = with(&[("a", &["x"])]);
        assert_eq!(b.move_to("https://a.example/", &Folder::default()), Ok(()));
        assert_eq!(drawn(&b), ["+x(0)", "a"]);
        // No room for the longer path: it stays, and the caller hears of it.
        b.bytes = BUDGET;
        assert_eq!(b.move_to("https://a.example/", &path(&["x"])), Err(FolderError::Full));
        assert_eq!(drawn(&b), ["+x(0)", "a"]);
    }

    #[test]
    fn deleting_an_empty_subfolder_keeps_its_parent() {
        // "A" holds nothing itself and is not listed: only "B" stands for it.
        let mut b = with(&[("a", &["A", "B"])]);
        assert!(b.remove("https://a.example/"));
        b.delete_folder(&path(&["A", "B"]));
        assert!(!b.has_folder(&path(&["A", "B"])));
        assert_eq!(drawn(&b), ["+A(0)"]);
    }

    #[test]
    fn deleting_a_folder_takes_what_is_in_it_and_nothing_else() {
        let mut b = with(&[("a", &["x", "y"]), ("b", &["x"]), ("c", &["xy"]), ("d", &[])]);
        b.delete_folder(&[]);
        assert_eq!(b.items().len(), 4, "never the top level");
        b.delete_folder(&path(&["x", "y"]));
        assert!(b.has_folder(&path(&["x"])));
        b.delete_folder(&path(&["x"]));
        assert_eq!(drawn(&b), ["+xy(1)", "d"]);
        assert!(!b.contains("https://a.example/") && !b.contains("https://b.example/"));
        assert_eq!(b.bytes, b.items().iter().map(encoded_len).sum::<usize>());
    }

    #[test]
    fn folder_limits_hold_when_making_and_renaming() {
        let mut b = Bookmarks::new(None);
        let deepest: Folder = (0..MAX_FOLDER_DEPTH).map(|i| i.to_string()).collect();
        b.folders.paths.push(deepest.clone());
        assert_eq!(b.create_folder(&deepest, "x"), Err(FolderError::Deep));
        // 4 x 127 + 4 characters; a longer top name takes it over the limit.
        let long: Folder = ["a", "b", "c", "d"].iter().map(|c| c.repeat(127)).chain(["leaf".into()]).collect();
        assert_eq!(long.iter().map(String::len).sum::<usize>(), MAX_FOLDER_CHARS);
        b.folders.paths.push(long.clone());
        assert_eq!(b.rename_folder(&long[..1], &"e".repeat(128)), Err(FolderError::Deep));
        assert!(b.folders.paths.contains(&long), "nothing moved");

        b.folders.paths = (0..MAX_FOLDERS).map(|i| path(&[&i.to_string()])).collect();
        assert_eq!(b.create_folder(&Folder::default(), "one more"), Err(FolderError::Full));
    }

    #[test]
    fn the_editor_offers_the_folders_and_the_bookmarks_own() {
        let mut b = with(&[("a", &["x", "y"])]);
        let (choices, pick) = b.offer("https://a.example/");
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[1], Choice { n: "y".into(), p: vec!["x".into()] });
        assert_eq!((pick, b.picked()), (2, Some(path(&["x", "y"]))));
        // Past the cap its own folder is still there to keep.
        b.folders.paths = (0..MAX_CHOICES).map(|i| path(&[&format!("f{i}")])).collect();
        let (choices, pick) = b.offer("https://a.example/");
        assert_eq!((choices.len(), pick), (MAX_CHOICES + 1, MAX_CHOICES + 1));
        assert_eq!(b.picked(), Some(path(&["x", "y"])));
        assert_eq!(with(&[("a", &[])]).offer("https://a.example/"), (Vec::new(), 0));
    }

    #[test]
    fn the_questions_of_the_list() {
        let mut b = with(&[("a", &["x"])]);
        b.serial = 7;
        b.shown = vec![Pick::Folder(path(&["x"])), Pick::Link("https://a.example/".into())];
        assert!(!b.apply(FolderCmd::Rename { serial: 6, i: 0 }), "a stale list");
        assert!(!b.apply(FolderCmd::NewIn { serial: 7, i: 1 }), "a bookmark's row");
        assert!(!b.apply(FolderCmd::Delete { serial: 7 }), "nothing was asked");

        assert!(b.apply(FolderCmd::Rename { serial: 7, i: 0 }));
        assert!(b.apply(FolderCmd::Name { serial: 7, name: " ".into() }));
        let ask = b.ask_view().expect("the question stays on a bad name");
        assert_eq!((ask.kind, ask.name.as_str(), ask.error), ("rename", "x", Some(FolderError::Empty)));
        assert!(ask.refused);
        let ask = b.ask_view().expect("still there");
        assert!(!ask.refused && ask.error.is_some(), "the field takes the focus once");
        b.filter = "a".into();
        assert!(b.apply(FolderCmd::Name { serial: 7, name: "z".into() }));
        assert!(b.ask_view().is_none());
        assert_eq!((b.focus.take(), b.filter.as_str()), (Some(Focus::Folder(path(&["z"]))), ""));

        b.delete_row(path(&["z"]));
        let ask = b.ask_view().expect("not empty: asked first");
        assert_eq!((ask.kind, ask.n, b.items().len()), ("delete", 1, 1));
        assert!(b.apply(FolderCmd::Cancel));
        assert_eq!((b.items().len(), b.focus.take()), (1, Some(Focus::Folder(path(&["z"])))));
        b.delete_row(path(&["z"]));
        // Another window imported into it since the question.
        b.import(vec![Bookmark {
            url: "https://late.example/".into(),
            title: String::new(),
            added: 1,
            folder: path(&["z"]),
        }]);
        assert!(b.apply(FolderCmd::Delete { serial: 7 }));
        let ask = b.ask_view().expect("asked again");
        assert_eq!((ask.kind, ask.n, ask.fresh, b.items().len()), ("delete", 2, true, 2));
        b.shown = vec![Pick::Folder(path(&["z"]))];
        assert!(b.apply(FolderCmd::Delete { serial: 7 }));
        assert!(b.items().is_empty() && !b.has_folder(&path(&["z"])));
        assert_eq!(b.focus.take(), Some(Focus::Row(0)), "at the top: its place");

        b.ask(Form::New(Folder::default()));
        assert!(b.apply(FolderCmd::Cancel));
        assert_eq!(b.focus.take(), Some(Focus::NewButton));
        let made = b.create_folder(&Folder::default(), "up").expect("a fine name");
        let inner = b.create_folder(&made, "down").expect("a fine name");
        b.delete_row(inner);
        assert_eq!(b.focus.take(), Some(Focus::Folder(made)), "the folder it was in");

        // A question about a folder that is gone is dropped.
        b.ask(Form::Rename(path(&["z"])));
        assert!(b.ask_view().is_none() && b.question.is_none());
    }

    #[test]
    fn folder_commands_are_parsed_and_bounded() {
        let ok = FolderCmd::parse;
        assert_eq!(ok("bm-folder-new", None), Some(FolderCmd::New));
        assert_eq!(ok("bm-folder-new", Some("3:0")), Some(FolderCmd::NewIn { serial: 3, i: 0 }));
        assert_eq!(ok("bm-folder-name", Some("3:a:b")), Some(FolderCmd::Name { serial: 3, name: "a:b".into() }));
        assert_eq!(ok("bm-folder-pick", Some("3:2")), Some(FolderCmd::Pick { serial: 3, i: 2 }));
        let longest = format!("1:{}", "a".repeat(MAX_NAME_ARG));
        assert!(ok("bm-folder-name", Some(&longest)).is_some());
        assert_eq!(ok("bm-folder-name", Some(&format!("{longest}a"))), None);
        for (name, arg) in [
            ("bm-folder-new", Some("3")),
            ("bm-folder-rename", None),
            ("bm-folder-name", Some("name")),
            ("bm-folder-name", Some("-1:name")),
            ("bm-folder-delete", None),
            ("bm-folder-delete", Some("1:2")),
            ("bm-folder-cancel", Some("1")),
            ("bm-folder-pick", Some("1:x")),
            ("bm-folder-other", None),
        ] {
            assert_eq!(ok(name, arg), None, "{name} {arg:?}");
        }
    }

    #[test]
    fn the_folder_file_is_read_leniently_and_never_overwrites_a_newer_one() {
        let dir = temp_dir("bm-folder-file");
        let file = dir.join(FILE);
        let deep: Vec<String> = (0..40).map(|i| i.to_string()).collect();
        let mut folders: Vec<serde_json::Value> = vec![
            serde_json::json!(["a", "b"]),
            serde_json::json!(["a", "b"]),
            serde_json::json!([]),
            serde_json::json!("a"),
            serde_json::json!([1]),
            serde_json::json!(deep),
        ];
        folders.extend((0..MAX_FOLDERS).map(|i| serde_json::json!([i.to_string()])));
        std::fs::write(&file, serde_json::json!({"v": 1, "folders": folders}).to_string()).expect("write");
        let mut listed = Listed::new(Some(&dir));
        listed.load();
        assert_eq!(listed.paths().len(), MAX_FOLDERS);
        assert_eq!(listed.paths()[0], path(&["a", "b"]));
        assert_eq!(listed.paths()[1].len(), MAX_FOLDER_DEPTH);

        let newer = r#"{"v":2,"folders":[["kept"]]}"#;
        std::fs::write(&file, newer).expect("write");
        let mut b = Bookmarks::new(Some(&dir));
        b.ensure_loaded();
        assert!(b.has_folder(&path(&["kept"])));
        assert!(b.create_folder(&Folder::default(), "more").is_ok());
        assert!(crate::store::flush(std::time::Duration::from_secs(5)));
        assert_eq!(std::fs::read_to_string(&file).expect("read"), newer);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unseen_characters_are_not_put_into_names_and_old_ones_stay_apart() {
        // A name from before they were taken out, beside its plain twin.
        let odd = "A\u{200B}\u{202E}";
        let mut b = with(&[("a", &[odd]), ("b", &["A"])]);
        assert_eq!(b.items()[0].folder, path(&[odd]), "read as it is");
        assert_eq!(drawn(&b), ["+A(1)", "+A\u{200B}\u{202E}(1)"]);
        assert_eq!(b.create_folder(&Folder::default(), "A\u{2066}"), Err(FolderError::Taken));
        assert_eq!(b.create_folder(&Folder::default(), "\u{200B}\u{FEFF}"), Err(FolderError::Empty));
        assert_eq!(b.rename_folder(&path(&[odd]), "A"), Ok(path(&[odd])), "the field as it was: not merged");
        b.ask(Form::Delete(path(&[odd]), 1));
        assert_eq!(b.ask_view().expect("there").name, "A");
        assert_eq!(b.rename_folder(&path(&[odd]), "B\u{200F}"), Ok(path(&["B"])));
        assert_eq!(b.items()[0].folder, path(&["B"]));
        b.delete_folder(&path(&["B"]));
        assert_eq!(drawn(&b), ["+A(1)"]);

        // An old name without a twin: none that looks the same is made.
        let mut b = with(&[("a", &["Top", odd]), ("b", &["Top", "C"])]);
        let top = path(&["Top"]);
        assert_eq!(b.create_folder(&top, "A"), Err(FolderError::Taken));
        assert_eq!(b.rename_folder(&path(&["Top", "C"]), "A"), Err(FolderError::Taken));
        assert_eq!(b.create_folder(&Folder::default(), "A"), Ok(path(&["A"])), "another place");
    }

    #[test]
    fn folders_are_still_there_on_the_next_start() {
        let dir = temp_dir("bm-folder-kept");
        let mut b = Bookmarks::new(Some(&dir));
        let made = b.create_folder(&Folder::default(), "Read later").expect("a fine name");
        assert!(b.add("https://a.example/", "a"));
        assert_eq!(b.move_to("https://a.example/", &made), Ok(()));
        assert!(b.create_folder(&made, "empty").is_ok());
        assert!(crate::store::flush(std::time::Duration::from_secs(5)));
        let mut again = Bookmarks::new(Some(&dir));
        again.preload(|| {});
        again.ensure_loaded();
        assert_eq!(again.items()[0].folder, made);
        assert!(again.has_folder(&path(&["Read later", "empty"])));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
