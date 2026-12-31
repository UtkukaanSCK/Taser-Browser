//! The order of the bookmarks bar once the user has arranged it, and the moves
//! that arrange it: a drag or a drop on the bar, and "Move left" and "Move
//! right" in an item's menu.
//!
//! The order is of the top level only, folders and bookmarks together, and it
//! is advice: it says nothing about what exists or where, so it can neither
//! lose nor double a bookmark. What it does not name follows what it names, in
//! the default order (folders by name, then bookmarks, newest first), and
//! names of what is gone are passed over. It is kept in
//! `bookmark-folders.json` (`order`), which an older Taser rewrites without it.

use super::folders::{self, FolderError, Line, Pick};
use super::{Bookmark, Bookmarks, Folder, clean};
use crate::history;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Most entries whose place is kept: as many as the bar holds.
pub const MAX_ORDER: usize = 100;

/// One entry of the top level, as the order names it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    #[serde(rename = "f")]
    Folder(String),
    #[serde(rename = "u")]
    Link(String),
}

impl Key {
    /// None for what is not on the top level.
    fn of(pick: &Pick) -> Option<Self> {
        match pick {
            Pick::Link(url) => Some(Self::Link(url.clone())),
            Pick::Folder(path) => match &path[..] {
                [name] => Some(Self::Folder(name.clone())),
                _ => None,
            },
        }
    }
}

/// The place each named entry has in the order.
pub struct Ranks<'a> {
    folders: HashMap<&'a str, usize>,
    links: HashMap<&'a str, usize>,
}

impl<'a> Ranks<'a> {
    pub fn new(order: &'a [Key]) -> Self {
        let mut ranks = Self { folders: HashMap::new(), links: HashMap::new() };
        for (i, key) in order.iter().enumerate() {
            match key {
                Key::Folder(name) => ranks.folders.insert(name, i),
                Key::Link(url) => ranks.links.insert(url, i),
            };
        }
        ranks
    }

    /// The place of the top-level folder at `path`; past every place if it has
    /// none.
    pub fn folder(&self, path: &[String]) -> usize {
        path.first().and_then(|name| self.folders.get(name.as_str())).copied().unwrap_or(usize::MAX)
    }

    pub fn link(&self, url: &str) -> usize {
        self.links.get(url).copied().unwrap_or(usize::MAX)
    }

    /// The place of a row of the top level; None for a row under a folder.
    fn top(&self, line: &Line) -> Option<usize> {
        match *line {
            Line::Folder { path, .. } => (path.len() == 1).then(|| self.folder(path)),
            Line::Link(b) => b.folder.is_empty().then(|| self.link(&b.url)),
        }
    }

    /// Puts the top level's folders and bookmarks, each folder with the rows
    /// under it, in the order's sequence. `rows` start on the top level.
    pub fn interleave<'r>(&self, rows: Vec<Line<'r>>) -> Vec<Line<'r>> {
        let mut blocks: Vec<(usize, Vec<Line<'r>>)> = Vec::new();
        for line in rows {
            match self.top(&line) {
                Some(rank) => blocks.push((rank, vec![line])),
                None => {
                    if let Some((_, block)) = blocks.last_mut() {
                        block.push(line);
                    }
                }
            }
        }
        // Stable: those without a place stay in the default order.
        blocks.sort_by_key(|(rank, _)| *rank);
        blocks.into_iter().flat_map(|(_, block)| block).collect()
    }
}

/// Where on the top level something is put.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dest {
    /// In front of this entry.
    Before(Pick),
    /// After this entry.
    After(Pick),
    /// At the end: of a bar with nothing on it.
    End,
    /// Into this folder.
    Into(Folder),
}

/// Why a dropped link was not bookmarked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropError {
    /// Not a web address, or what it was dropped at is gone.
    NotKept,
    /// The bookmarks file can take no more.
    Full,
}

/// What a dropped link became.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped {
    /// The bookmark's address.
    pub url: String,
    /// It was not bookmarked before.
    pub new: bool,
}

impl Bookmarks {
    /// The top level's entries in the bar's sequence, and how many there are.
    fn top(&self) -> (Vec<Pick>, usize) {
        let (rows, total) =
            folders::lines(self.folders.paths(), &self.file.items, self.folders.order(), &HashSet::new(), None, &[]);
        (rows.iter().map(Pick::of).collect(), total)
    }

    /// Whether `what` is on the top level.
    fn on_top(&self, what: &Pick) -> bool {
        match what {
            Pick::Link(url) => self.position(url).is_some_and(|i| self.file.items[i].folder.is_empty()),
            Pick::Folder(path) => path.len() == 1 && self.has_folder(path),
        }
    }

    /// Whether `to` still names something: a folder to go into, or an entry
    /// to go beside.
    fn reachable(&self, to: &Dest) -> bool {
        match to {
            Dest::Before(other) | Dest::After(other) => self.on_top(other),
            Dest::End => true,
            Dest::Into(folder) => self.has_folder(folder),
        }
    }

    /// Moves `what`, an entry of the top level, to `to`. False when there is
    /// nothing to do: it or what it was dropped at is gone, or it is there
    /// already (a folder dropped on itself included).
    pub fn move_entry(&mut self, what: &Pick, to: &Dest) -> Result<bool, FolderError> {
        self.ensure_loaded();
        if !self.on_top(what) || !self.reachable(to) {
            return Ok(false);
        }
        let Dest::Into(folder) = to else { return Ok(self.place(what, to)) };
        match what {
            Pick::Link(url) => self.move_to(url, folder)?,
            Pick::Folder(path) => {
                if folder.starts_with(path) {
                    return Ok(false);
                }
                self.move_folder(path, folder)?;
            }
        }
        Ok(true)
    }

    /// The entries that have a place on the bar, and how many there are.
    fn on_bar(&self) -> (Vec<Pick>, usize) {
        let (mut all, total) = self.top();
        all.truncate(MAX_ORDER);
        (all, total)
    }

    /// "Move left" and "Move right": past the neighbour on that side. The
    /// entry's new place (from 0) and how many entries there are, if it moved.
    pub fn step(&mut self, what: &Pick, right: bool) -> Option<(usize, usize)> {
        self.ensure_loaded();
        let (all, total) = self.on_bar();
        let from = all.iter().position(|p| p == what)?;
        let (at, to) = if right {
            (from + 1, Dest::After(all.get(from + 1)?.clone()))
        } else {
            let at = from.checked_sub(1)?;
            (at, Dest::Before(all.get(at)?.clone()))
        };
        self.place(what, &to).then_some((at, total))
    }

    /// Whether `what` has a neighbour on the left and on the right.
    pub fn neighbours(&self, what: &Pick) -> (bool, bool) {
        let (all, _) = self.on_bar();
        all.iter().position(|p| p == what).map_or((false, false), |i| (i > 0, i + 1 < all.len()))
    }

    /// Where `what` is on the top level (from 0) and how many entries there
    /// are.
    pub fn place_of(&self, what: &Pick) -> Option<(usize, usize)> {
        let (all, total) = self.top();
        Some((all.iter().position(|p| p == what)?, total))
    }

    /// Puts `what` in front of or after another entry of the top level, and
    /// keeps that order. False if nothing moves.
    fn place(&mut self, what: &Pick, to: &Dest) -> bool {
        let (mut all, _) = self.top();
        // (A new bookmark may be past what `top` lists.)
        let from = all.iter().position(|p| p == what);
        if let Some(from) = from {
            all.remove(from);
        }
        let at = match to {
            Dest::Before(other) => all.iter().position(|p| p == other),
            Dest::After(other) => all.iter().position(|p| p == other).map(|i| i + 1),
            Dest::End => Some(all.len()),
            Dest::Into(_) => None,
        };
        match at {
            Some(at) if Some(at) != from => all.insert(at, what.clone()),
            _ => return false,
        }
        self.folders.arrange(all.iter().take(MAX_ORDER).filter_map(Key::of).collect());
        true
    }

    /// A link dropped on the bar: bookmarked (one that is already moves, and
    /// stays one) and put where it was dropped. The address and title are
    /// untrusted and go through the same rules as the star's. An error leaves
    /// everything as it was.
    pub fn drop_link(&mut self, url: &str, title: &str, to: &Dest) -> Result<Dropped, DropError> {
        self.ensure_loaded();
        if !self.reachable(to) {
            return Err(DropError::NotKept);
        }
        let folder = match to {
            Dest::Into(folder) => folder.clone(),
            Dest::Before(_) | Dest::After(_) | Dest::End => Folder::default(),
        };
        let now = history::now_secs();
        let new = Bookmark { url: url.into(), title: title.into(), added: now, folder };
        let new = clean(new, now).ok_or(DropError::NotKept)?;
        let url = new.url.clone();
        let fresh = !self.contains(&url);
        if !fresh {
            self.move_to(&url, &new.folder).map_err(|_| DropError::Full)?;
        } else if !self.insert(new) {
            return Err(DropError::Full);
        }
        if !matches!(to, Dest::Into(_)) {
            self.place(&Pick::Link(url.clone()), to);
        }
        Ok(Dropped { url, new: fresh })
    }

    /// Puts `folder` and then `urls` in front of whatever else is on the bar,
    /// where the self-test's drags can reach them.
    #[cfg(feature = "selftest")]
    pub fn bring_forward(&mut self, folder: &Folder, urls: &[&str]) -> bool {
        let links = urls.iter().rev().map(|url| Pick::Link((*url).to_owned()));
        for pick in links.chain([Pick::Folder(folder.clone())]) {
            let Some(first) = self.top().0.into_iter().next() else { return false };
            if self.move_entry(&pick, &Dest::Before(first)).is_err() {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::temp_dir;
    use std::path::Path;
    use std::time::Duration;

    const A: &str = "https://a.example/";
    const B: &str = "https://b.example/";
    const C: &str = "https://c.example/";

    fn folder(path: &[&str]) -> Folder {
        path.iter().map(|s| (*s).to_owned()).collect()
    }

    fn url_of(dropped: Result<Dropped, DropError>) -> Result<(String, bool), DropError> {
        dropped.map(|d| (d.url, d.new))
    }

    fn link(url: &str) -> Pick {
        Pick::Link(url.to_owned())
    }

    fn dir_pick(name: &str) -> Pick {
        Pick::Folder(folder(&[name]))
    }

    /// Folder "Dir" (with C in it) and the bookmarks B and A: the default
    /// order is Dir, B, A.
    fn fixture(dir: &Path) -> Bookmarks {
        let mut b = Bookmarks::new(Some(dir));
        let inside = b.create_folder(&Folder::default(), "Dir").expect("a new name");
        for (url, added) in [(A, 1), (B, 2), (C, 3)] {
            let (kept, _) =
                b.import(vec![Bookmark { url: url.into(), title: String::new(), added, folder: Folder::default() }]);
            assert_eq!(kept, 1);
        }
        b.move_to(C, &inside).expect("room in Dir");
        b
    }

    fn top(b: &Bookmarks) -> Vec<String> {
        b.top()
            .0
            .iter()
            .map(|p| match p {
                Pick::Link(url) => url.clone(),
                Pick::Folder(path) => path.join("/"),
            })
            .collect()
    }

    /// The files as a later start reads them.
    fn reloaded(dir: &Path) -> Bookmarks {
        assert!(crate::store::flush(Duration::from_secs(10)));
        let mut b = Bookmarks::new(Some(dir));
        b.ensure_loaded();
        b
    }

    /// Every bookmark with the folders it is in, by address.
    fn held(b: &Bookmarks) -> Vec<(String, String)> {
        let mut all: Vec<_> = b.items().iter().map(|x| (x.url.clone(), x.folder.join("/"))).collect();
        all.sort();
        all
    }

    fn all_three(c_in: &str, a_in: &str, b_in: &str) -> Vec<(String, String)> {
        vec![(A.into(), a_in.into()), (B.into(), b_in.into()), (C.into(), c_in.into())]
    }

    #[test]
    fn a_new_order_is_kept_over_a_restart() {
        let dir = temp_dir("bm-order-restart");
        let mut b = fixture(&dir);
        assert_eq!(top(&b), ["Dir", B, A]);
        let before = b.revision();
        assert_eq!(b.move_entry(&link(A), &Dest::Before(dir_pick("Dir"))), Ok(true));
        assert_ne!(b.revision(), before, "the bar draws it again");
        assert_eq!(top(&b), [A, "Dir", B]);
        assert_eq!(b.move_entry(&dir_pick("Dir"), &Dest::After(link(B))), Ok(true));
        assert_eq!(top(&b), [A, B, "Dir"]);
        let again = reloaded(&dir);
        assert_eq!(top(&again), [A, B, "Dir"]);
        assert_eq!(held(&again), all_three("Dir", "", ""));
    }

    /// The folders file as it is on disk.
    fn kept(dir: &Path) -> String {
        assert!(crate::store::flush(Duration::from_secs(10)));
        std::fs::read_to_string(dir.join(folders::FILE)).expect("it was saved")
    }

    fn folder_key(name: &str) -> Key {
        Key::Folder(name.to_owned())
    }

    fn link_key(url: &str) -> Key {
        Key::Link(url.to_owned())
    }

    #[test]
    fn what_leaves_the_top_level_leaves_the_order_too() {
        // From the order A, Dir, Other, B.
        type Case = (&'static str, fn(&mut Bookmarks), [Key; 3], Option<&'static str>);
        let cases: [Case; 4] = [
            ("removed", |b| assert!(b.remove(A)), [folder_key("Dir"), folder_key("Other"), link_key(B)], Some(A)),
            (
                "folder deleted",
                |b| b.delete_folder(&folder(&["Dir"])),
                [link_key(A), folder_key("Other"), link_key(B)],
                Some("Dir"),
            ),
            (
                "moved into a folder",
                |b| b.move_to(A, &folder(&["Dir"])).expect("room in Dir"),
                [folder_key("Dir"), folder_key("Other"), link_key(B)],
                Some(A),
            ),
            (
                "folder moved",
                |b| assert!(b.move_folder(&folder(&["Dir"]), &folder(&["Other"])).is_ok()),
                [link_key(A), folder_key("Other"), link_key(B)],
                // Its name is still in the listed path "Other/Dir".
                None,
            ),
        ];
        for (i, (what, change, left, gone)) in cases.into_iter().enumerate() {
            let dir = temp_dir(&format!("bm-order-leave-{i}"));
            let mut b = fixture(&dir);
            b.create_folder(&Folder::default(), "Other").expect("a new name");
            assert_eq!(b.move_entry(&link(A), &Dest::Before(dir_pick("Dir"))), Ok(true));
            change(&mut b);
            assert_eq!(b.folders.order(), left, "{what}");
            let file = kept(&dir);
            if let Some(gone) = gone {
                assert!(!file.contains(gone), "{what}: {file}");
            }
            assert_eq!(reloaded(&dir).folders.order(), left, "{what}");
        }
    }

    #[test]
    fn a_rename_onto_a_name_the_order_still_has_does_not_double_it() {
        let dir = temp_dir("bm-order-rename-onto");
        let mut b = fixture(&dir);
        // No folder is called "New": an older Taser can leave such a key.
        b.folders.arrange(vec![folder_key("New"), link_key(B), folder_key("Dir"), link_key(A)]);
        b.rename_folder(&folder(&["Dir"]), "New").expect("a new name");
        assert_eq!(b.folders.order(), [link_key(B), folder_key("New"), link_key(A)]);
        assert_eq!(top(&b), [B, "New", A]);
        assert_eq!(top(&reloaded(&dir)), [B, "New", A]);
    }

    #[test]
    fn a_hand_written_order_is_read_leniently() {
        let dir = temp_dir("bm-order-hand");
        let long = format!(r#"{{"u":"https://long.example/{}"}}"#, "x".repeat(crate::url::MAX_URL_LEN));
        let mut order: Vec<String> = [
            "7",
            "null",
            r#""https://text.example/""#,
            "[]",
            "{}",
            r#"{"x":"y"}"#,
            r#"{"f":7}"#,
            r#"{"u":null}"#,
            r#"{"f":"Two","u":"https://two.example/"}"#,
            r#"{"f":""}"#,
            r#"{"f":" padded "}"#,
            r#"{"f":"a\u0001b"}"#,
            r#"{"u":"javascript:alert(1)"}"#,
            r#"{"u":"file:///C:/x"}"#,
            r#"{"u":"https://user:pw@secret.example/"}"#,
            &long,
            r#"{"f":"Dir"}"#,
            r#"{"u":"https://a.example/"}"#,
            r#"{"f":"Dir"}"#,
            r#"{"u":"https://a.example/"}"#,
        ]
        .map(str::to_owned)
        .into();
        order.extend((0..MAX_ORDER + 20).map(|i| format!(r#"{{"u":"https://{i}.example/"}}"#)));
        let text = format!(r#"{{"v":1,"folders":[["Dir"]],"order":[{}]}}"#, order.join(","));
        std::fs::write(dir.join(folders::FILE), text).expect("the folder is there");
        let mut b = Bookmarks::new(Some(&dir));
        b.ensure_loaded();
        let mut expected = vec![folder_key("Dir"), link_key(A)];
        expected.extend((0..MAX_ORDER - 2).map(|i| link_key(&format!("https://{i}.example/"))));
        assert_eq!(b.folders.order(), expected);
        assert_eq!(b.folders.paths(), [folder(&["Dir"])]);
    }

    #[test]
    fn an_order_that_is_no_array_reads_as_none_and_keeps_the_folders() {
        for (i, order) in [r#""Dir""#, "7", "null", r#"{"f":"Dir"}"#, "true"].into_iter().enumerate() {
            let dir = temp_dir(&format!("bm-order-no-array-{i}"));
            let text = format!(r#"{{"v":1,"folders":[["Dir"]],"order":{order}}}"#);
            std::fs::write(dir.join(folders::FILE), text).expect("the folder is there");
            let mut b = Bookmarks::new(Some(&dir));
            b.ensure_loaded();
            assert!(b.folders.order().is_empty(), "{order}");
            assert_eq!(b.folders.paths(), [folder(&["Dir"])], "{order}");
            let aside = crate::store::sibling(&dir.join(folders::FILE), ".corrupt");
            assert!(!aside.exists(), "{order}");
        }
    }

    #[test]
    fn the_open_tree_keeps_each_folders_rows_with_it() {
        let dir = temp_dir("bm-order-tree");
        let mut b = fixture(&dir);
        assert_eq!(b.move_entry(&dir_pick("Dir"), &Dest::After(link(A))), Ok(true));
        let open = HashSet::from([folder(&["Dir"])]);
        let (rows, _) = folders::lines(b.folders.paths(), b.items(), b.folders.order(), &open, None, &[]);
        let urls: Vec<_> = rows.iter().map(Pick::of).collect();
        assert_eq!(urls, [link(B), link(A), dir_pick("Dir"), link(C)]);
        // A folder's own list is not of the top level.
        let (rows, _) = folders::lines(b.folders.paths(), b.items(), b.folders.order(), &open, None, &folder(&["Dir"]));
        assert_eq!(rows.iter().map(Pick::of).collect::<Vec<_>>(), [link(C)]);
    }

    #[test]
    fn what_the_order_does_not_name_follows_what_it_names() {
        let dir = temp_dir("bm-order-new");
        let mut b = fixture(&dir);
        assert_eq!(b.move_entry(&link(A), &Dest::Before(dir_pick("Dir"))), Ok(true));
        assert!(b.add("https://new.example/", "New"));
        b.create_folder(&Folder::default(), "Later").expect("a new name");
        assert_eq!(top(&b), [A, "Dir", B, "Later", "https://new.example/"]);
        // A renamed folder keeps its place; a removed bookmark's name is
        // passed over.
        b.rename_folder(&folder(&["Dir"]), "Zed").expect("a new name");
        assert!(b.remove(A));
        assert_eq!(top(&b), ["Zed", B, "Later", "https://new.example/"]);
        assert_eq!(top(&reloaded(&dir)), ["Zed", B, "Later", "https://new.example/"]);
    }

    #[test]
    fn a_move_that_names_what_is_gone_does_nothing() {
        let dir = temp_dir("bm-order-stale");
        let mut b = fixture(&dir);
        let gone = link("https://gone.example/");
        for (what, to) in [
            (gone.clone(), Dest::Before(link(A))),
            (link(A), Dest::Before(gone.clone())),
            (link(A), Dest::After(dir_pick("Gone"))),
            (link(A), Dest::Into(folder(&["Gone"]))),
            (dir_pick("Gone"), Dest::Into(folder(&["Dir"]))),
            // In a folder now: no longer an entry of the bar.
            (link(C), Dest::Before(link(A))),
            (link(A), Dest::Before(link(C))),
            // Already there.
            (link(A), Dest::After(link(B))),
            (link(B), Dest::Before(link(A))),
            (link(B), Dest::Before(link(B))),
        ] {
            let before = b.revision();
            assert_eq!(b.move_entry(&what, &to), Ok(false), "{what:?} {to:?}");
            assert_eq!(b.revision(), before, "{what:?} {to:?}");
        }
        assert_eq!(top(&b), ["Dir", B, A]);
        assert_eq!(b.step(&gone, true), None);
        assert_eq!(held(&b), all_three("Dir", "", ""));
    }

    #[test]
    fn a_folder_does_not_go_into_itself_or_onto_its_name() {
        let dir = temp_dir("bm-order-self");
        let mut b = fixture(&dir);
        b.create_folder(&folder(&["Dir"]), "Sub").expect("a new name");
        for into in [folder(&["Dir"]), folder(&["Dir", "Sub"])] {
            assert_eq!(b.move_entry(&dir_pick("Dir"), &Dest::Into(into.clone())), Ok(false), "{into:?}");
        }
        assert_eq!(b.move_folder(&folder(&["Dir"]), &folder(&["Dir", "Sub"])), Ok(folder(&["Dir"])));
        // There is a "Dir" in "Other" already: nothing is merged.
        let other = b.create_folder(&Folder::default(), "Other").expect("a new name");
        b.create_folder(&other, "Dir").expect("a new name");
        assert_eq!(b.move_entry(&dir_pick("Dir"), &Dest::Into(other)), Err(FolderError::Taken));
        assert_eq!(held(&b), all_three("Dir", "", ""));
        assert!(b.has_folder(&folder(&["Dir", "Sub"])));
    }

    #[test]
    fn a_folder_moves_into_a_folder_with_all_that_is_in_it() {
        let dir = temp_dir("bm-order-nest");
        let mut b = fixture(&dir);
        b.create_folder(&folder(&["Dir"]), "Empty").expect("a new name");
        let other = b.create_folder(&Folder::default(), "Other").expect("a new name");
        assert_eq!(b.move_entry(&dir_pick("Dir"), &Dest::Into(other)), Ok(true));
        let again = reloaded(&dir);
        assert_eq!(held(&again), all_three("Other/Dir", "", ""));
        assert!(again.has_folder(&folder(&["Other", "Dir", "Empty"])));
        assert!(!again.has_folder(&folder(&["Dir"])));
        assert_eq!(top(&again), ["Other", B, A]);
    }

    /// A directory where the temporary file goes: every write of `file` fails.
    fn block(dir: &Path, file: &str) {
        assert!(crate::store::flush(Duration::from_secs(10)));
        std::fs::create_dir(dir.join(format!("{file}.tmp"))).expect("the folder is new");
    }

    #[test]
    fn a_failed_write_of_the_bookmarks_loses_and_doubles_nothing() {
        for (i, what) in [link(A), dir_pick("Dir")].into_iter().enumerate() {
            let dir = temp_dir(&format!("bm-order-fail-items-{i}"));
            let mut b = fixture(&dir);
            let other = b.create_folder(&Folder::default(), "Other").expect("a new name");
            block(&dir, super::super::FILE);
            assert_eq!(b.move_entry(&what, &Dest::Into(other)), Ok(true));
            assert_eq!(held(&reloaded(&dir)), all_three("Dir", "", ""), "{what:?}");
        }
    }

    #[test]
    fn a_failed_write_of_the_folders_loses_and_doubles_nothing() {
        for (i, (what, expected)) in
            [(link(A), all_three("Dir", "Other", "")), (dir_pick("Dir"), all_three("Other/Dir", "", ""))]
                .into_iter()
                .enumerate()
        {
            let dir = temp_dir(&format!("bm-order-fail-folders-{i}"));
            let mut b = fixture(&dir);
            let other = b.create_folder(&Folder::default(), "Other").expect("a new name");
            block(&dir, folders::FILE);
            assert_eq!(b.move_entry(&what, &Dest::Into(other)), Ok(true));
            assert_eq!(held(&reloaded(&dir)), expected, "{what:?}");
        }
    }

    #[test]
    fn move_left_and_right_step_past_one_neighbour() {
        let dir = temp_dir("bm-order-step");
        let mut b = fixture(&dir);
        assert_eq!(b.neighbours(&dir_pick("Dir")), (false, true));
        assert_eq!(b.neighbours(&link(A)), (true, false));
        assert_eq!(b.step(&link(A), true), None);
        assert_eq!(b.step(&dir_pick("Dir"), false), None);
        assert_eq!(b.step(&link(A), false), Some((1, 3)));
        assert_eq!(top(&b), ["Dir", A, B]);
        assert_eq!(b.step(&dir_pick("Dir"), true), Some((1, 3)));
        assert_eq!(top(&b), [A, "Dir", B]);
        assert_eq!(b.place_of(&link(B)), Some((2, 3)));
    }

    #[test]
    fn a_dropped_link_is_bookmarked_where_it_is_dropped() {
        let dir = temp_dir("bm-order-drop");
        let mut b = fixture(&dir);
        let new = "https://drop.example/";
        let got = b.drop_link("https://user:pw@drop.example/", " Dropped\u{1} ", &Dest::Before(link(B)));
        assert_eq!(url_of(got), Ok((new.into(), true)));
        assert_eq!(top(&b), ["Dir", new, B, A]);
        assert_eq!(b.title_of(new), "Dropped");
        // One already there moves, from a folder too, and is not doubled.
        assert_eq!(url_of(b.drop_link(C, "other", &Dest::After(link(A)))), Ok((C.into(), false)));
        assert_eq!(top(&b), ["Dir", new, B, A, C]);
        assert_eq!(b.title_of(C), "", "its title stays");
        assert_eq!(url_of(b.drop_link(C, "", &Dest::Into(folder(&["Dir"])))), Ok((C.into(), false)));
        let again = reloaded(&dir);
        assert_eq!(top(&again), ["Dir", new, B, A]);
        assert_eq!(again.items().len(), 4);
        assert_eq!(held(&again).iter().filter(|(url, f)| url == C && f == "Dir").count(), 1);
    }

    #[test]
    fn a_dropped_link_that_cannot_be_kept_changes_nothing() {
        let dir = temp_dir("bm-order-refused");
        let mut b = fixture(&dir);
        let long = format!("https://long.example/{}", "x".repeat(crate::url::MAX_URL_LEN));
        for url in ["javascript:alert(1)", "file:///C:/x", "data:text/html,x", "", "not a url", &long] {
            assert_eq!(b.drop_link(url, "t", &Dest::End), Err(DropError::NotKept), "{url:.40}");
        }
        for to in [Dest::Into(folder(&["Gone"])), Dest::Before(link("https://gone.example/"))] {
            assert_eq!(b.drop_link("https://ok.example/", "t", &to), Err(DropError::NotKept), "{to:?}");
        }
        // A file with no room takes neither a new one nor a longer path.
        b.bytes = super::super::BUDGET;
        assert_eq!(b.drop_link("https://ok.example/", "t", &Dest::End), Err(DropError::Full));
        assert_eq!(b.drop_link(A, "", &Dest::Into(folder(&["Dir"]))), Err(DropError::Full));
        assert_eq!(held(&b), all_three("Dir", "", ""));
    }

    #[test]
    fn only_the_first_places_of_a_long_bar_are_kept() {
        let dir = temp_dir("bm-order-long");
        let mut b = Bookmarks::new(Some(&dir));
        let items = (0..MAX_ORDER + 5)
            .map(|i| Bookmark {
                url: format!("https://{i}.example/"),
                title: String::new(),
                added: 1,
                folder: Folder::default(),
            })
            .collect();
        b.import(items);
        // Newest first: 104 is at the front, 5 the last on the bar.
        let last = link("https://5.example/");
        assert_eq!(b.neighbours(&last), (true, false));
        assert_eq!(b.step(&last, true), None);
        assert_eq!(b.step(&link("https://4.example/"), false), None, "off the bar");
        assert_eq!(b.step(&last, false), Some((MAX_ORDER - 2, MAX_ORDER + 5)));
        assert_eq!(b.folders.order().len(), MAX_ORDER);
        // A link dropped past the bar's end lands there, and nothing is lost.
        let dropped = b.drop_link("https://new.example/", "", &Dest::After(link("https://6.example/")));
        assert!(dropped.is_ok_and(|d| d.new));
        assert_eq!(b.folders.order().len(), MAX_ORDER);
        assert_eq!(b.items().len(), MAX_ORDER + 6);
    }
}
