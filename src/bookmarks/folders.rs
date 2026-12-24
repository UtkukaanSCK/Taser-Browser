//! Bookmark folders. A bookmark's place is its `folder` path, a field of
//! `bookmarks.json` that older versions keep too. A folder without bookmarks
//! has no place in that file, so the folders made by hand, and those their
//! last bookmark has left, are listed in `bookmark-folders.json`
//! (`{"v":1,"folders":[["Work","Docs"]]}`, see `store`). A file of its own on
//! purpose: an older Taser rewrites `bookmarks.json` with the fields it knows
//! and never touches this one.
//!
//! A folder is its path: two in one place cannot share a name. The overlay
//! never sends a path, only the number of a row or choice it was shown.

use super::{BUDGET, Bookmark, Bookmarks, Folder, View, clean_folder, encoded_len, folder_name, subfolder};
use crate::app::App;
use crate::history;
use crate::store::{Store, Stored};
use serde::{Deserialize, Serialize};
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
/// Longest folder name accepted over IPC (bytes): `MAX_FOLDER_NAME`
/// characters.
const MAX_NAME_ARG: usize = super::MAX_FOLDER_NAME * 4;

// ------------------------------------------------------------------ file

#[derive(Serialize, Deserialize, Default, Debug)]
#[serde(default)]
pub struct FolderFile {
    #[serde(deserialize_with = "lenient")]
    pub folders: Vec<Vec<String>>,
}

/// The paths of an array, each read on its own: one that is not an array of
/// strings is skipped, not fatal to the file.
fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Vec<String>>, D::Error> {
    let raw = Vec::<serde_json::Value>::deserialize(d)?;
    Ok(raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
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
    }
}

/// The listed folders and their file.
#[derive(Default)]
pub struct Listed {
    store: Option<Store<FolderFile>>,
    paths: Vec<Folder>,
}

impl Listed {
    pub fn new(dir: Option<&Path>) -> Self {
        Self { store: dir.map(Store::new), paths: Vec::new() }
    }

    /// Reads the file (on whichever thread reads the bookmarks).
    pub fn load(&mut self) {
        if let Some(store) = &mut self.store {
            self.paths = store.load().value.folders.into_iter().map(Folder::from).collect();
        }
    }

    pub fn paths(&self) -> &[Folder] {
        &self.paths
    }

    fn save(&mut self) {
        if let Some(store) = &mut self.store {
            store.save(&FolderFile { folders: self.paths.iter().map(|f| f.to_vec()).collect() });
        }
    }
}

// ------------------------------------------------------------------ tree

/// The folders there are: every listed path, every bookmark's and those that
/// lead to them, each once, a folder right before its subfolders and siblings
/// by name.
fn all<'a>(listed: &'a [Folder], items: &'a [Bookmark]) -> Vec<&'a [String]> {
    let mut set: HashSet<&[String]> = HashSet::new();
    for path in listed.iter().chain(items.iter().map(|b| &b.folder)) {
        for len in (1..=path.len()).rev() {
            // One already there brought the folders above it.
            if !set.insert(&path[..len]) {
                break;
            }
        }
    }
    let mut all: Vec<&[String]> = set.into_iter().collect();
    all.sort_by_cached_key(|p| p.iter().map(|n| (history::search_fold(n), n.clone())).collect::<Vec<_>>());
    all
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

struct Tree<'a, 'o> {
    folders: HashMap<&'a [String], Vec<&'a [String]>>,
    links: HashMap<&'a [String], Vec<&'a Bookmark>>,
    counts: HashMap<&'a [String], usize>,
    open: &'o HashSet<Folder>,
    max: usize,
    rows: Vec<Line<'a>>,
    total: usize,
}

impl<'a> Tree<'a, '_> {
    fn push(&mut self, line: Line<'a>) {
        self.total += 1;
        if self.rows.len() < self.max {
            self.rows.push(line);
        }
    }

    /// The folders of `parent` (an open one followed by what is in it), then
    /// its bookmarks. At most `MAX_FOLDER_DEPTH` deep.
    fn walk(&mut self, parent: &'a [String]) {
        for path in self.folders.remove(parent).unwrap_or_default() {
            let open = self.open.contains(path);
            let count = self.counts.get(path).copied().unwrap_or(0);
            let empty = count == 0 && !self.folders.contains_key(path);
            self.push(Line::Folder { path, open, count, empty });
            if open {
                self.walk(path);
            }
        }
        for b in self.links.remove(parent).unwrap_or_default() {
            self.push(Line::Link(b));
        }
    }
}

/// The list as a tree: the top level and what is in the `open` folders,
/// bookmarks newest first. At most `max` rows, and how many there are.
pub fn lines<'a>(
    listed: &'a [Folder],
    items: &'a [Bookmark],
    open: &HashSet<Folder>,
    max: usize,
) -> (Vec<Line<'a>>, usize) {
    let mut tree = Tree {
        folders: HashMap::new(),
        links: HashMap::new(),
        counts: HashMap::new(),
        open,
        max,
        rows: Vec::new(),
        total: 0,
    };
    for path in all(listed, items) {
        tree.folders.entry(&path[..path.len() - 1]).or_default().push(path);
    }
    for b in items.iter().rev() {
        tree.links.entry(&b.folder).or_default().push(b);
        for len in 1..=b.folder.len() {
            *tree.counts.entry(&b.folder[..len]).or_default() += 1;
        }
    }
    // Stable, as `Bookmarks::list`: the later of one second comes first.
    for links in tree.links.values_mut() {
        links.sort_by_key(|b| std::cmp::Reverse(b.added));
    }
    tree.walk(&[]);
    (tree.rows, tree.total)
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

    fn is_empty_folder(&self, path: &[String]) -> bool {
        let inside = |f: &Folder| f.len() > path.len() && f.starts_with(path);
        !self.folders.paths.iter().any(inside) && !self.file.items.iter().any(|b| b.folder.starts_with(path))
    }

    /// Lists `path` so it stays a folder without the bookmark or folder that
    /// is leaving it. (Past `MAX_FOLDERS` it goes with its last one.)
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
        let path = subfolder(parent, name);
        if path.len() == parent.len() {
            return Err(FolderError::Deep);
        }
        if self.has_folder(&path) {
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
        if *old == name {
            return Ok(path.into());
        }
        let new: Folder = parent.iter().cloned().chain(std::iter::once(name)).collect();
        if self.has_folder(&new) {
            return Err(FolderError::Taken);
        }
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
        self.folders.save();
        if !changed.is_empty() {
            self.bytes = bytes;
            for (i, b) in changed {
                self.file.items[i] = b;
            }
            self.save();
        }
        Ok(new)
    }

    /// Deletes the folder at `path` with every folder and bookmark in it.
    pub fn delete_folder(&mut self, path: &[String]) {
        self.ensure_loaded();
        // The empty path would be everything.
        let Some((_, parent)) = path.split_last() else { return };
        self.keep_folder(parent);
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
        self.folders.save();
        self.open.retain(|f| !f.starts_with(path));
    }

    /// Puts `url`'s bookmark into `folder`; whether that changed anything.
    pub fn move_to(&mut self, url: &str, folder: &Folder) -> bool {
        self.ensure_loaded();
        let Some(i) = self.position(url) else { return false };
        let old = &self.file.items[i];
        if old.folder == *folder {
            return false;
        }
        let next = Bookmark { folder: folder.clone(), ..old.clone() };
        let bytes = self.bytes.saturating_sub(encoded_len(old)).saturating_add(encoded_len(&next));
        if bytes > BUDGET {
            return false;
        }
        let from = old.folder.clone();
        self.keep_folder(&from);
        self.bytes = bytes;
        self.file.items[i] = next;
        self.save();
        true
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
        let folders = all(&self.folders.paths, &self.file.items);
        let mut choices = vec![Folder::default()];
        choices.extend(folders.iter().take(MAX_CHOICES).map(|p| Folder::from(*p)));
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

/// The question open above the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Form {
    /// A new folder's name; the folder it goes in (empty: the top).
    New(Folder),
    /// The new name of this folder.
    Rename(Folder),
    /// Whether to delete this folder and what is in it.
    Delete(Folder),
}

impl Form {
    fn folder(&self) -> &Folder {
        match self {
            Self::New(f) | Self::Rename(f) | Self::Delete(f) => f,
        }
    }
}

#[derive(Debug)]
pub struct Question {
    form: Form,
    error: Option<FolderError>,
    /// Not drawn yet: the page fills the field and takes the focus.
    fresh: bool,
}

/// The question as the page gets it.
#[derive(Serialize, Debug)]
pub struct AskView {
    kind: &'static str,
    /// The folder's name (`new`: of the folder it goes in).
    name: String,
    /// `new`: at the top level, in no folder.
    top: bool,
    /// `delete`: the bookmarks that go with it.
    n: usize,
    error: Option<FolderError>,
    fresh: bool,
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
        let path = q.form.folder();
        let (kind, n) = match q.form {
            Form::New(_) => ("new", 0),
            Form::Rename(_) => ("rename", 0),
            Form::Delete(_) => ("delete", self.file.items.iter().filter(|b| b.folder.starts_with(path)).count()),
        };
        let name = path.last().cloned().unwrap_or_default();
        Some(AskView { kind, name, top: path.is_empty(), n, error: q.error, fresh })
    }

    fn ask(&mut self, form: Form) {
        self.question = Some(Question { form, error: None, fresh: true });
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
        self.focus = Some(path);
    }

    /// The delete button of a folder's row: an empty one goes at once (the
    /// button asked for a second press), any other is asked about.
    pub(super) fn delete_row(&mut self, path: Folder) {
        if self.is_empty_folder(&path) {
            self.delete_folder(&path);
        } else {
            self.ask(Form::Delete(path));
        }
    }

    /// The name typed into the open question.
    fn submit(&mut self, name: &str) {
        let Some(form) = self.question.as_ref().map(|q| q.form.clone()) else { return };
        let done = match form {
            Form::New(parent) => self.create_folder(&parent, name),
            Form::Rename(path) => self.rename_folder(&path, name),
            Form::Delete(_) => return,
        };
        match done {
            Ok(path) => {
                self.question = None;
                // Where it now is has to be open for it to show.
                for len in 1..path.len() {
                    self.open.insert(path[..len].into());
                }
                self.focus = Some(path);
            }
            Err(e) => {
                if let Some(q) = &mut self.question {
                    q.error = Some(e);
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
                let Some(Question { form: Form::Delete(path), .. }) = &self.question else { return false };
                let path = path.clone();
                self.question = None;
                self.delete_folder(&path);
            }
            FolderCmd::Cancel => {
                let Some(q) = self.question.take() else { return false };
                self.focus = Some(q.form.folder().clone()).filter(|f| !f.is_empty());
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
    } else if super::showing(app, View::List) && app.bookmarks.apply(cmd) {
        super::render_list(app, true);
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
        lines(b.folders.paths(), b.items(), &b.open, 100)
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
        let (rows, total) = lines(b.folders.paths(), b.items(), &b.open, 2);
        assert_eq!((rows.len(), total), (2, 7), "capped, but all counted");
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
        assert!(b.move_to("https://a.example/", &Folder::default()));
        assert!(!b.move_to("https://a.example/", &Folder::default()), "already there");
        assert_eq!(drawn(&b), ["+x(0)", "a"]);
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
        assert!(b.apply(FolderCmd::Name { serial: 7, name: "z".into() }));
        assert!(b.ask_view().is_none());
        assert_eq!(b.focus, Some(path(&["z"])));

        b.delete_row(path(&["z"]));
        let ask = b.ask_view().expect("not empty: asked first");
        assert_eq!((ask.kind, ask.n, b.items().len()), ("delete", 1, 1));
        assert!(b.apply(FolderCmd::Cancel));
        assert_eq!((b.items().len(), b.focus.take()), (1, Some(path(&["z"]))));
        b.delete_row(path(&["z"]));
        assert!(b.apply(FolderCmd::Delete { serial: 7 }));
        assert!(b.items().is_empty() && !b.has_folder(&path(&["z"])));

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
    fn folders_are_still_there_on_the_next_start() {
        let dir = temp_dir("bm-folder-kept");
        let mut b = Bookmarks::new(Some(&dir));
        let made = b.create_folder(&Folder::default(), "Read later").expect("a fine name");
        assert!(b.add("https://a.example/", "a"));
        assert!(b.move_to("https://a.example/", &made));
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
