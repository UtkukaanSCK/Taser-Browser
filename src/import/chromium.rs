//! Reads what is brought over from Chrome, Edge or Brave: the last used
//! profile, its bookmarks and the list of its Web Store extensions.
//!
//! - Only `Local State`, `Bookmarks`, `AccountBookmarks` (those of a
//!   signed-in account), `Preferences` and `Secure Preferences` are read,
//!   never anything else of a profile.
//! - All of them are untrusted: each is size-capped as it is read, has to be
//!   a JSON object, and may nest only as far as serde_json allows (128 levels,
//!   about 60 bookmark folders; more is `Error::Bad`, not a stack overflow).
//!   An entry that is not as expected is skipped, not fatal to its file.
//! - Everything here blocks on the disk: not for the UI thread.

use crate::bookmarks::{self, Bookmark, Folder};
use crate::bookmarks_html::{MAX_DEPTH, MAX_ENTRIES, MAX_IMPORT_BYTES};
use crate::crx::{is_extension_id, is_reserved_name};
use crate::extensions::{self, is_builtin, is_plain_folder, plain_file_metadata};
use crate::history;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

/// JSON takes about twice the bytes per link of the HTML form.
const MAX_BOOKMARKS_BYTES: u64 = 2 * MAX_IMPORT_BYTES;
/// Largest `Local State` read.
const MAX_STATE_BYTES: u64 = 8 * 1024 * 1024;
/// Largest `Preferences` or `Secure Preferences` read.
const MAX_PREFS_BYTES: u64 = 32 * 1024 * 1024;
/// Longest profile folder name accepted (bytes).
const MAX_PROFILE_NAME: usize = 128;
/// Seconds from 1601-01-01, where Chromium's times start, to 1970-01-01.
const WEBKIT_TO_UNIX_SECS: u64 = 11_644_473_600;
/// Chromium's `location` of an extension installed the ordinary way
/// (`kInternal`). The others are components, unpacked and command-line ones,
/// and those put there by a policy or another program.
const INTERNAL: u64 = 1;
/// The Chrome Web Store's `update_url`; Edge's own store has another.
const CWS_UPDATE_URLS: [&str; 2] =
    ["https://clients2.google.com/service/update2/crx", "http://clients2.google.com/service/update2/crx"];
/// Marks of an entry that is not one the user installed: it came with the
/// browser or the computer, or is a bookmark app.
const NOT_WANTED: [&str; 3] = ["was_installed_by_default", "was_installed_by_oem", "from_bookmark"];
/// Where Chromium records that it has blocked an extension (besides the older
/// `blacklist` flag); each is 0 when it has not.
const BLOCK_STATES: [&str; 3] =
    ["blacklist_state", "omaha_blocklist_state", "extension_telemetry_service_blocklist_state"];
/// Manifest keys of what is not an extension: themes, apps and the shared
/// modules that other extensions pull in.
const NOT_EXTENSIONS: [&str; 3] = ["theme", "app", "export"];

/// Why a file of the profile gave nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// It is not there.
    Missing,
    /// It is over its size limit.
    TooBig,
    /// It cannot be read, is a link, or is not the JSON expected.
    Bad,
}

/// An extension to install afresh from the Chrome Web Store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extension {
    pub id: String,
    /// For showing only; empty when the profile has none in plain text.
    pub name: String,
}

/// The folder of the profile to import: the one used last (`profile.last_used`
/// in `Local State`) if that names a real folder right in `user_data`. Else
/// `Default` when it is the only profile; with others beside it, None, so that
/// another person's profile is never taken by guess.
pub fn profile_dir(user_data: &Path) -> Option<PathBuf> {
    last_used(user_data).or_else(|| only_default(user_data))
}

fn last_used(user_data: &Path) -> Option<PathBuf> {
    let state = read_json(&user_data.join("Local State"), MAX_STATE_BYTES).ok()?;
    let name = state.get("profile")?.get("last_used")?.as_str()?;
    if !is_plain_name(name) {
        return None;
    }
    let dir = user_data.join(name);
    is_real_folder(&dir).then_some(dir)
}

/// `Default`, if it is a real folder and no `Profile <n>` is beside it (a
/// link of that name counts; a listing that fails gives None).
fn only_default(user_data: &Path) -> Option<PathBuf> {
    let dir = user_data.join("Default");
    if !is_real_folder(&dir) {
        return None;
    }
    for entry in std::fs::read_dir(user_data).ok()? {
        let entry = entry.ok()?;
        if is_numbered_profile(&entry.file_name().to_string_lossy()) && !entry.file_type().ok()?.is_file() {
            return None;
        }
    }
    Some(dir)
}

/// `Profile <n>`, the name Chromium gives every profile after the first.
fn is_numbered_profile(name: &str) -> bool {
    name.split_once(' ').is_some_and(|(word, n)| {
        word.eq_ignore_ascii_case("Profile") && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
    })
}

/// A folder that is there and is not a link, junction or other reparse point.
fn is_real_folder(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) && is_plain_folder(dir)
}

/// One folder name that Windows takes as written: no separator or drive, not
/// `..`, no trailing dot or space, not a device.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PROFILE_NAME
        && !name.ends_with(['.', ' '])
        && !name.contains("..")
        && !name.chars().any(|c| c.is_control() || r#"/\:<>"|?*"#.contains(c))
        && !is_reserved_name(name)
}

/// The JSON object in the file at `path`, of at most `max` bytes.
fn read_json(path: &Path, max: u64) -> Result<Value, Error> {
    if std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
        return Err(Error::Missing);
    }
    let meta = plain_file_metadata(path).ok_or(Error::Bad)?;
    if meta.len() > max {
        return Err(Error::TooBig);
    }
    let file = std::fs::File::open(path).map_err(|_| Error::Bad)?;
    let bytes = read_capped(file, max)?;
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let value: Value = serde_json::from_slice(bytes).map_err(|_| Error::Bad)?;
    if value.is_object() { Ok(value) } else { Err(Error::Bad) }
}

/// All of `source`, unless it holds more than `max` bytes (a file may have
/// grown since its size was looked at).
fn read_capped(source: impl Read, max: u64) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    source.take(max.saturating_add(1)).read_to_end(&mut bytes).map_err(|_| Error::Bad)?;
    if bytes.len() as u64 > max { Err(Error::TooBig) } else { Ok(bytes) }
}

// ------------------------------------------------------------------ bookmarks

/// The web links of the profile's `Bookmarks` and `AccountBookmarks`, each
/// file's in order, at most `MAX_ENTRIES` in all, none deeper than
/// `MAX_DEPTH` folders. An address already found in the same folder is left
/// out. Folders are as in Chrome's own HTML export: the bookmarks bar and the
/// phone's bookmarks are folders, "other bookmarks" is the top.
///
/// Either file may be missing, and one that cannot be read does not lose the
/// other's links. An error means that neither was read: `Missing` only when
/// neither is there.
pub fn bookmarks(profile: &Path) -> Result<Vec<Bookmark>, Error> {
    let mut walk = Walk { now: history::now_secs(), found: Vec::new(), seen: HashSet::new() };
    let mut read = false;
    let mut failed = None;
    for file in ["Bookmarks", "AccountBookmarks"] {
        match roots_of(&profile.join(file)) {
            Ok(roots) => {
                read = true;
                walk.roots(&roots);
            }
            Err(Error::Missing) => {}
            Err(e) => failed = failed.or(Some(e)),
        }
    }
    if read { Ok(walk.found) } else { Err(failed.unwrap_or(Error::Missing)) }
}

/// The `roots` object of a bookmarks file.
fn roots_of(path: &Path) -> Result<Map<String, Value>, Error> {
    match read_json(path, MAX_BOOKMARKS_BYTES)?.get_mut("roots").map(Value::take) {
        Some(Value::Object(roots)) => Ok(roots),
        _ => Err(Error::Bad),
    }
}

struct Walk {
    now: u64,
    found: Vec<Bookmark>,
    /// The address and folder of each link in `found`.
    seen: HashSet<(String, Folder)>,
}

impl Walk {
    fn roots(&mut self, roots: &Map<String, Value>) {
        for (key, is_folder) in [("bookmark_bar", true), ("other", false), ("synced", true)] {
            let Some(root) = roots.get(key) else { continue };
            let top = Folder::default();
            let path = if is_folder { path_in(&top, root) } else { top };
            self.folder(root, &path, 1);
        }
    }

    fn add(&mut self, link: Bookmark) {
        if self.seen.insert((link.url.clone(), link.folder.clone())) {
            self.found.push(link);
        }
    }

    /// Adds the links of folder `node`, `depth` folders down (the recursion
    /// is bounded by `MAX_DEPTH`).
    fn folder(&mut self, node: &Value, path: &Folder, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        let Some(children) = node.get("children").and_then(Value::as_array) else { return };
        for child in children {
            if self.found.len() >= MAX_ENTRIES {
                return;
            }
            match child.get("type").and_then(Value::as_str) {
                Some("url") => {
                    if let Some(link) = link(child, path, self.now) {
                        self.add(link);
                    }
                }
                Some("folder") => self.folder(child, &path_in(path, child), depth + 1),
                _ => {}
            }
        }
    }
}

/// The path of the links in folder `node`: `parent`'s own when the folder
/// has no name to show.
fn path_in(parent: &Folder, node: &Value) -> Folder {
    let name = node.get("name").and_then(Value::as_str).map(bookmarks::folder_name).unwrap_or_default();
    if name.is_empty() { parent.clone() } else { bookmarks::subfolder(parent, name) }
}

/// The text of `node`'s `key`: empty when absent, None when not a string.
fn text<'a>(node: &'a Value, key: &str) -> Option<&'a str> {
    node.get(key).map_or(Some(""), Value::as_str)
}

fn link(node: &Value, folder: &Folder, now: u64) -> Option<Bookmark> {
    let url = history::without_userinfo(text(node, "url")?.trim());
    if !history::recordable(&url) {
        return None;
    }
    Some(Bookmark {
        url,
        title: history::clean_title(text(node, "name")?),
        added: unix_secs(text(node, "date_added")?).min(now),
        folder: folder.clone(),
    })
}

/// Chromium's time (microseconds since 1601, in a string) as Unix seconds;
/// 0 when it is not one.
fn unix_secs(webkit: &str) -> u64 {
    webkit.parse::<u64>().map_or(0, |us| (us / 1_000_000).saturating_sub(WEBKIT_TO_UNIX_SECS))
}

// ----------------------------------------------------------------- extensions

/// The extensions of the profile that the user installed from the Chrome Web
/// Store and has switched on, by id, at most `extensions::MAX_ITEMS`.
///
/// Either preferences file may hold `extensions.settings`; an id in both is
/// merged field by field, `Secure Preferences` (the one Chromium protects on
/// Windows) winning, except that a block recorded in either file stands. When
/// the protected file lists any extension, only the ids it lists are taken:
/// the other file is one any program can write to, and may not add one. A
/// file that is there but cannot be read is an error: it may be the one that
/// says an extension is switched off.
pub fn extensions(profile: &Path) -> Result<Vec<Extension>, Error> {
    let mut merged: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    let mut blocked: HashSet<String> = HashSet::new();
    // The ids of the protected file, once it lists any.
    let mut protected: Option<HashSet<String>> = None;
    let mut found = false;
    for file in ["Preferences", "Secure Preferences"] {
        let mut prefs = match read_json(&profile.join(file), MAX_PREFS_BYTES) {
            Ok(prefs) => prefs,
            Err(Error::Missing) => continue,
            Err(e) => return Err(e),
        };
        found = true;
        let Some(Value::Object(settings)) = prefs.pointer_mut("/extensions/settings").map(Value::take) else {
            continue;
        };
        if file == "Secure Preferences" && !settings.is_empty() {
            protected = Some(settings.keys().cloned().collect());
        }
        for (id, entry) in settings {
            if let Value::Object(entry) = entry
                && is_extension_id(&id)
                && !is_builtin(&id)
            {
                // Looked at per file: merging would let one file's 0 hide the other's block.
                if is_blocked(&entry) {
                    blocked.insert(id.clone());
                }
                merged.entry(id).or_default().extend(entry);
            }
        }
    }
    if !found {
        return Err(Error::Missing);
    }
    Ok(merged
        .into_iter()
        .filter(|(id, _)| protected.as_ref().is_none_or(|ids| ids.contains(id)))
        .filter(|(id, entry)| !blocked.contains(id) && is_wanted(entry))
        .filter_map(|(id, entry)| Some(Extension { id, name: name_of(&entry)? }))
        .take(extensions::MAX_ITEMS)
        .collect())
}

fn is_blocked(entry: &Map<String, Value>) -> bool {
    !matches!(entry.get("blacklist"), None | Some(Value::Bool(false)))
        || BLOCK_STATES.iter().any(|&key| entry.get(key).is_some_and(|state| state.as_u64() != Some(0)))
}

fn is_wanted(entry: &Map<String, Value>) -> bool {
    entry.get("location").and_then(Value::as_u64) == Some(INTERNAL)
        && is_enabled(entry)
        && NOT_WANTED.iter().all(|&key| matches!(entry.get(key), None | Some(Value::Bool(false))))
        && is_from_web_store(entry)
}

/// Chromium has said this in more than one way: `state` (1 is on, 0 off),
/// and `disable_reasons`, a bit set as a number and later a list. Newer
/// versions drop `state` and remove `disable_reasons` once it is empty, so
/// neither being there means on. Any other value means not known to be on.
fn is_enabled(entry: &Map<String, Value>) -> bool {
    let state_on = entry.get("state").is_none_or(|s| s.as_u64() == Some(1));
    let no_reason = match entry.get("disable_reasons") {
        None => true,
        Some(Value::Number(bits)) => bits.as_u64() == Some(0),
        Some(Value::Array(reasons)) => reasons.is_empty(),
        Some(_) => false,
    };
    state_on && no_reason
}

/// Whether it is an extension (not a theme or an app) from the Chrome Web
/// Store: its manifest's `update_url` says so or, when the manifest names
/// none, `from_webstore` does. Without a manifest `from_webstore` alone has
/// to do: what that lets through wrongly is only an id the Web Store is then
/// asked for, while asking for more would lose extensions of a profile that
/// does not keep manifests here.
fn is_from_web_store(entry: &Map<String, Value>) -> bool {
    let from_webstore = match entry.get("from_webstore") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return false,
    };
    let Some(manifest) = entry.get("manifest") else { return from_webstore };
    let Some(manifest) = manifest.as_object() else { return false };
    if NOT_EXTENSIONS.iter().any(|&key| manifest.contains_key(key)) {
        return false;
    }
    match manifest.get("update_url") {
        None => from_webstore,
        Some(url) => url.as_str().is_some_and(|u| CWS_UPDATE_URLS.contains(&u)),
    }
}

/// The manifest's name as shown; empty when there is none or it is only a
/// key into the package's own translations. None if it is not a string.
fn name_of(entry: &Map<String, Value>) -> Option<String> {
    let name = match entry.get("manifest").and_then(|m| m.get("name")) {
        None => "",
        Some(name) => name.as_str()?,
    };
    let name = history::clean_title(&bookmarks::shown_name(name));
    Some(if name.starts_with("__MSG_") { String::new() } else { name })
}

// ---------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::temp_dir;
    use serde_json::json;

    /// An empty folder of the test's own.
    fn folder(name: &str) -> PathBuf {
        temp_dir(&format!("import-chromium-{name}"))
    }

    fn put(dir: &Path, file: &str, value: &Value) {
        std::fs::write(dir.join(file), value.to_string()).unwrap();
    }

    fn url(u: &str) -> Value {
        json!({ "type": "url", "url": u, "name": u })
    }

    fn dir_node(name: &str, children: Value) -> Value {
        json!({ "type": "folder", "name": name, "children": children })
    }

    /// `Bookmarks` with `children` under "other bookmarks".
    fn marks(name: &str, children: Value) -> Result<Vec<Bookmark>, Error> {
        let dir = folder(name);
        put(&dir, "Bookmarks", &json!({ "version": 1, "roots": { "other": { "children": children } } }));
        let found = bookmarks(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        found
    }

    fn path(b: &Bookmark) -> Vec<&str> {
        b.folder.iter().map(String::as_str).collect()
    }

    fn urls(found: &[Bookmark]) -> Vec<&str> {
        found.iter().map(|b| b.url.as_str()).collect()
    }

    #[test]
    fn chromium_bookmarks_keep_order_folders_and_times() {
        let dir = folder("good");
        let file = json!({ "checksum": "x", "version": 1, "roots": {
            "synced": dir_node("Mobile bookmarks", json!([url("https://phone.example/")])),
            "other": dir_node("Other bookmarks", json!([
                url("http://other.example/"),
                dir_node("Work", json!([dir_node("Deep", json!([url("https://deep.example/")]))])),
            ])),
            "bookmark_bar": dir_node("Bookmarks bar", json!([
                { "type": "url", "url": "https://a.example/#x", "name": "A",
                  "date_added": "13000000000000000", "guid": "g", "id": "5" },
                url("https://b.example/"),
            ])),
        }});
        put(&dir, "Bookmarks", &file);
        let found = bookmarks(&dir).unwrap();
        assert_eq!(
            urls(&found),
            [
                "https://a.example/#x",
                "https://b.example/",
                "http://other.example/",
                "https://deep.example/",
                "https://phone.example/"
            ]
        );
        assert_eq!((found[0].title.as_str(), found[0].added), ("A", 13_000_000_000 - WEBKIT_TO_UNIX_SECS));
        assert_eq!(path(&found[0]), ["Bookmarks bar"]);
        assert!(path(&found[2]).is_empty());
        assert_eq!(path(&found[3]), ["Work", "Deep"]);
        assert_eq!(path(&found[4]), ["Mobile bookmarks"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chromium_hostile_links_are_dropped_or_cleaned() {
        let long = format!("https://long.example/{}", "a".repeat(9000));
        let found = marks(
            "hostile",
            json!([
                url("javascript:alert(1)"),
                url("file:///C:/x"),
                url("chrome://settings/"),
                url("data:text/html,x"),
                url("about:blank"),
                url(""),
                url(&long),
                url("https://bad.example/\u{7}"),
                { "type": "url", "url": "https://user:secret@c.example/", "name": "t\u{0}it\nle",
                  "date_added": "99999999999999999999999" },
                { "type": "url", "url": "https://d.example/", "name": "n".repeat(5000),
                  "date_added": "18000000000000000000" },
                { "type": "url", "url": "https://e.example/", "date_added": "-4" },
                dir_node(" \u{202e} ", json!([url("https://f.example/")])),
            ]),
        )
        .unwrap();
        assert_eq!(
            urls(&found),
            ["https://c.example/", "https://d.example/", "https://e.example/", "https://f.example/"]
        );
        assert_eq!((found[0].title.as_str(), found[0].added), ("title", 0));
        assert_eq!(found[1].title.chars().count(), bookmarks::MAX_TITLE);
        assert!(found[1].added <= history::now_secs(), "no time in the future");
        assert_eq!((found[2].title.as_str(), found[2].added), ("", 0));
        assert!(path(&found[3]).is_empty());
    }

    #[test]
    fn chromium_wrong_types_skip_only_their_entry() {
        let found = marks(
            "types",
            json!([
                5, null, "x", [], {},
                { "url": "https://untyped.example/" },
                { "type": "url", "url": 7 },
                { "type": "url", "url": "https://a.example/", "name": 7 },
                { "type": "url", "url": "https://b.example/", "date_added": 13 },
                { "type": "folder", "name": "no children", "children": {} },
                { "type": "folder", "name": 3, "children": [url("https://in.example/")] },
                url("https://last.example/"),
            ]),
        )
        .unwrap();
        assert_eq!(urls(&found), ["https://in.example/", "https://last.example/"]);
        assert!(path(&found[0]).is_empty());

        let dir = folder("roots");
        put(&dir, "Bookmarks", &json!({ "roots": { "bookmark_bar": 4, "other": [], "synced": null, "x": {} } }));
        assert_eq!(bookmarks(&dir), Ok(Vec::new()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chromium_files_that_are_not_the_json_expected() {
        let dir = folder("bad");
        assert_eq!(bookmarks(&dir), Err(Error::Missing));
        assert_eq!(bookmarks(&dir.join("no-profile")), Err(Error::Missing));
        for text in ["", "{", "[]", "3", "{}", r#"{"roots":[]}"#, "\u{0}\u{1}"] {
            std::fs::write(dir.join("Bookmarks"), text).unwrap();
            assert_eq!(bookmarks(&dir), Err(Error::Bad), "{text:?}");
        }
        std::fs::write(dir.join("Bookmarks"), b"{\"roots\":{},\"x\":\"\xff\"}").unwrap();
        assert_eq!(bookmarks(&dir), Err(Error::Bad));
        std::fs::write(dir.join("Bookmarks"), "\u{feff}{\"roots\":{}}").unwrap();
        assert_eq!(bookmarks(&dir), Ok(Vec::new()));
        std::fs::remove_file(dir.join("Bookmarks")).unwrap();
        std::fs::create_dir(dir.join("Bookmarks")).unwrap();
        assert_eq!(bookmarks(&dir), Err(Error::Bad));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `n` folders inside one another, each with one link, written by hand
    /// (a `Value` that deep could not be built safely).
    fn nest(n: usize) -> String {
        let open: String = (0..n)
            .map(|i| {
                format!(r#"{{"type":"folder","name":"f","children":[{{"type":"url","url":"https://x.example/{i}"}},"#)
            })
            .collect();
        format!(r#"{{"roots":{{"other":{{"children":[{open}{}]}}}}}}"#, "]}".repeat(n)).replace(",]", "]")
    }

    #[test]
    fn chromium_deep_nests_are_cut_or_refused() {
        let dir = folder("deep");
        std::fs::write(dir.join("Bookmarks"), nest(50)).unwrap();
        let found = bookmarks(&dir).unwrap();
        // "other" is level 1, so the folders at levels 2 to MAX_DEPTH count.
        assert_eq!(found.len(), MAX_DEPTH - 1);
        assert_eq!(found.iter().map(|b| b.folder.len()).max(), Some(bookmarks::MAX_FOLDER_DEPTH));
        for n in [100, 100_000] {
            std::fs::write(dir.join("Bookmarks"), nest(n)).unwrap();
            assert_eq!(bookmarks(&dir), Err(Error::Bad), "{n}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chromium_counts_and_sizes_are_capped() {
        let many: Vec<Value> = (0..MAX_ENTRIES + 3).map(|n| url(&format!("https://x.example/{n}"))).collect();
        assert_eq!(marks("many", Value::Array(many)).unwrap().len(), MAX_ENTRIES);

        assert_eq!(read_capped(std::io::repeat(b' '), 100), Err(Error::TooBig));
        assert_eq!(read_capped(&[b'a'; 100][..], 100).map(|b| b.len()), Ok(100));
        assert_eq!(read_capped(&[b'a'; 101][..], 100), Err(Error::TooBig));

        let dir = folder("big");
        for (file, max) in [("Bookmarks", MAX_BOOKMARKS_BYTES), ("Preferences", MAX_PREFS_BYTES)] {
            std::fs::File::create(dir.join(file)).unwrap().set_len(max + 1).unwrap();
        }
        assert_eq!(bookmarks(&dir), Err(Error::TooBig));
        assert_eq!(extensions(&dir), Err(Error::TooBig));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn roots(dir: &Path, file: &str, bar: Value, other: Value) {
        let roots = json!({ "bookmark_bar": dir_node("Bar", bar), "other": { "children": other } });
        put(dir, file, &json!({ "version": 1, "roots": roots }));
    }

    #[test]
    fn chromium_account_bookmarks_alone() {
        let dir = folder("account");
        roots(&dir, "AccountBookmarks", json!([url("https://bar.example/")]), json!([url("https://o.example/")]));
        let found = bookmarks(&dir).unwrap();
        assert_eq!(urls(&found), ["https://bar.example/", "https://o.example/"]);
        assert_eq!(path(&found[0]), ["Bar"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chromium_both_bookmark_files_leave_out_exact_repeats() {
        let dir = folder("overlap");
        let both = url("https://both.example/");
        let moved = url("https://moved.example/");
        roots(&dir, "Bookmarks", json!([both, moved]), json!([url("https://local.example/")]));
        roots(&dir, "AccountBookmarks", json!([url("https://account.example/"), both]), json!([moved, moved]));
        let found = bookmarks(&dir).unwrap();
        let listed: Vec<(&str, Vec<&str>)> = found.iter().map(|b| (b.url.as_str(), path(b))).collect();
        assert_eq!(
            listed,
            [
                ("https://both.example/", vec!["Bar"]),
                ("https://moved.example/", vec!["Bar"]),
                ("https://local.example/", vec![]),
                ("https://account.example/", vec!["Bar"]),
                // The same address in another folder is another bookmark.
                ("https://moved.example/", vec![]),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chromium_one_bad_bookmark_file_keeps_the_others_links() {
        let dir = folder("half");
        for (good, bad) in [("Bookmarks", "AccountBookmarks"), ("AccountBookmarks", "Bookmarks")] {
            roots(&dir, good, json!([]), json!([url("https://good.example/")]));
            std::fs::write(dir.join(bad), "garbage").unwrap();
            assert_eq!(urls(&bookmarks(&dir).unwrap()), ["https://good.example/"], "{bad}");
            std::fs::File::create(dir.join(bad)).unwrap().set_len(MAX_BOOKMARKS_BYTES + 1).unwrap();
            assert_eq!(urls(&bookmarks(&dir).unwrap()), ["https://good.example/"], "{bad}");
            std::fs::remove_file(dir.join(good)).unwrap();
            assert_eq!(bookmarks(&dir), Err(Error::TooBig), "{bad}");
            std::fs::write(dir.join(bad), "garbage").unwrap();
            assert_eq!(bookmarks(&dir), Err(Error::Bad), "{bad}");
            std::fs::remove_file(dir.join(bad)).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chromium_bookmark_files_share_the_count() {
        let dir = folder("shared-count");
        let numbered =
            |from: usize, to: usize| -> Value { (from..to).map(|n| url(&format!("https://x.example/{n}"))).collect() };
        roots(&dir, "Bookmarks", json!([]), numbered(0, MAX_ENTRIES - 1));
        roots(&dir, "AccountBookmarks", json!([]), numbered(MAX_ENTRIES - 1, MAX_ENTRIES + 3));
        let found = bookmarks(&dir).unwrap();
        assert_eq!(found.len(), MAX_ENTRIES);
        assert_eq!(found.last().map(|b| b.url.clone()), Some(format!("https://x.example/{}", MAX_ENTRIES - 1)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn state(user_data: &Path, last_used: Value) -> Option<PathBuf> {
        put(user_data, "Local State", &json!({ "profile": { "last_used": last_used } }));
        profile_dir(user_data)
    }

    #[test]
    fn chromium_last_used_profile_is_one_plain_folder() {
        let base = folder("profiles");
        let data = base.join("User Data");
        std::fs::create_dir_all(data.join("Profile 1")).unwrap();
        std::fs::create_dir_all(data.join("a").join("b")).unwrap();
        std::fs::write(data.join("file"), "x").unwrap();
        assert_eq!(profile_dir(&data), None, "no Local State, and no Default");
        assert_eq!(state(&data, json!("Profile 1")), Some(data.join("Profile 1")));
        let absolute = data.join("Profile 1").to_string_lossy().into_owned();
        for bad in [
            "",
            ".",
            "..",
            "...",
            "a/b",
            "a\\b",
            "..\\User Data",
            "../User Data",
            "C:",
            "C:Profile 1",
            "Profile 1.",
            "Profile 1 ",
            "Profile 1::$DATA",
            "CON",
            "nul.txt",
            "COM1",
            "Profile\u{0}1",
            "file",
            "Profile 2",
            absolute.as_str(),
        ] {
            assert_eq!(state(&data, json!(bad)), None, "{bad:?}");
        }
        for name in ["", "..", "a..b", "x.", "x ", "AUX", "a|b", &"p".repeat(MAX_PROFILE_NAME + 1)] {
            assert!(!is_plain_name(name), "{name:?}");
        }
        for wrong in [json!(1), json!(null), json!(["Profile 1"]), json!({})] {
            assert_eq!(state(&data, wrong), None);
        }
        for text in ["", "[]", r#"{"profile":"Profile 1"}"#] {
            std::fs::write(data.join("Local State"), text).unwrap();
            assert_eq!(profile_dir(&data), None, "{text:?}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn chromium_default_is_taken_only_when_it_is_the_only_profile() {
        let base = folder("default");
        let data = base.join("User Data");
        assert_eq!(profile_dir(&data), None, "no user data");
        let default = data.join("Default");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(&default, "x").unwrap();
        assert_eq!(profile_dir(&data), None, "a file");
        std::fs::remove_file(&default).unwrap();
        std::fs::create_dir(&default).unwrap();
        assert_eq!(profile_dir(&data), Some(default.clone()));
        assert_eq!(state(&data, json!("Profile 9")), Some(default.clone()), "gone, and no other");
        for other in ["Guest Profile", "System Profile", "Profile", "Profile x", "Profile 1 old", "Profiles 1"] {
            std::fs::create_dir(data.join(other)).unwrap();
        }
        std::fs::write(data.join("Profile 3"), "a file").unwrap();
        assert_eq!(profile_dir(&data), Some(default.clone()));
        std::fs::create_dir(data.join("Profile 12")).unwrap();
        for last_used in [json!("Profile 9"), json!("../x"), json!(null)] {
            assert_eq!(state(&data, last_used.clone()), None, "{last_used}");
        }
        std::fs::remove_file(data.join("Local State")).unwrap();
        assert_eq!(profile_dir(&data), None, "no Local State");
        assert_eq!(state(&data, json!("Default")), Some(default));
        assert_eq!(state(&data, json!("Profile 12")), Some(data.join("Profile 12")));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn chromium_a_junction_is_not_a_profile() {
        let base = folder("junction");
        let (data, elsewhere) = (base.join("data"), base.join("elsewhere"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let junction = |name: &str| {
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(data.join(name))
                .arg(&elsewhere)
                .output()
                .unwrap();
            assert!(made.status.success(), "{made:?}");
            assert!(data.join(name).is_dir());
        };
        junction("Profile 1");
        assert_eq!(state(&data, json!("Profile 1")), None);
        std::fs::create_dir(data.join("Default")).unwrap();
        assert_eq!(state(&data, json!("Profile 1")), None, "a linked profile is still another one");
        // A junction itself goes first, so removing never follows it.
        std::fs::remove_dir(data.join("Profile 1")).unwrap();
        assert_eq!(state(&data, json!("Profile 1")), Some(data.join("Default")));
        std::fs::remove_dir(data.join("Default")).unwrap();
        junction("Default");
        assert_eq!(profile_dir(&data), None);
        assert_eq!(state(&data, json!("Default")), None);
        std::fs::remove_dir(data.join("Default")).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A made-up id: 30 letters `a`, then two that number it.
    fn id(n: usize) -> String {
        let letter = |v: usize| char::from(b"abcdefghijklmnop"[v % 16]);
        format!("{}{}{}", "a".repeat(30), letter(n / 16), letter(n))
    }

    /// An entry as an ordinary Web Store install leaves it, with `over`'s
    /// keys put in place (`null` removes one).
    fn entry(over: Value) -> Value {
        let mut e = json!({
            "location": 1, "state": 1, "from_webstore": true,
            "manifest": { "name": "Ext", "update_url": CWS_UPDATE_URLS[0] },
        });
        for (k, v) in over.as_object().unwrap() {
            match v {
                Value::Null => e.as_object_mut().unwrap().remove(k),
                v => e.as_object_mut().unwrap().insert(k.clone(), v.clone()),
            };
        }
        e
    }

    fn prefs(settings: &Value) -> Value {
        json!({ "extensions": { "settings": settings } })
    }

    fn found_ids(name: &str, entries: &[Value]) -> Vec<String> {
        let dir = folder(name);
        let settings: Map<String, Value> = entries.iter().enumerate().map(|(n, e)| (id(n), e.clone())).collect();
        put(&dir, "Secure Preferences", &prefs(&Value::Object(settings)));
        let found = extensions(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        found.into_iter().map(|e| e.id).collect()
    }

    #[test]
    fn chromium_enabled_in_every_form() {
        let on = [
            json!({}),
            json!({ "state": null }),
            json!({ "disable_reasons": 0 }),
            json!({ "disable_reasons": [] }),
            json!({ "state": null, "disable_reasons": [] }),
        ];
        let off = [
            json!({ "state": 0 }),
            json!({ "state": 2 }),
            json!({ "state": "1" }),
            json!({ "state": true }),
            json!({ "disable_reasons": 1 }),
            json!({ "disable_reasons": -1 }),
            json!({ "disable_reasons": [1] }),
            json!({ "disable_reasons": [0] }),
            json!({ "disable_reasons": "" }),
            json!({ "disable_reasons": {} }),
            json!({ "state": null, "disable_reasons": 8192 }),
        ];
        let expected: Vec<String> = (0..on.len()).map(id).collect();
        let entries: Vec<Value> = on.into_iter().chain(off).map(entry).collect();
        assert_eq!(found_ids("enabled", &entries), expected);
    }

    #[test]
    fn chromium_only_the_users_web_store_extensions() {
        let cws = CWS_UPDATE_URLS[0];
        let edge = "https://edge.microsoft.com/extensionwebstorebase/v1/crx";
        let kept = [
            json!({}),
            json!({ "from_webstore": false }),
            json!({ "from_webstore": null }),
            json!({ "manifest": { "name": "No update_url" } }),
            json!({ "manifest": null }),
            json!({ "was_installed_by_default": false, "was_installed_by_oem": false }),
            json!({ "blacklist": false, "blacklist_state": 0 }),
            json!({ "omaha_blocklist_state": 0, "extension_telemetry_service_blocklist_state": 0 }),
        ];
        let mut dropped: Vec<Value> = (0..=11).filter(|&l| l != 1).map(|l| json!({ "location": l })).collect();
        dropped.extend([
            json!({ "location": null }),
            json!({ "location": "1" }),
            json!({ "was_installed_by_default": true }),
            json!({ "was_installed_by_oem": true }),
            json!({ "was_installed_by_default": "no" }),
            json!({ "from_bookmark": true }),
            json!({ "blacklist": true }),
            json!({ "blacklist_state": 1 }),
            json!({ "blacklist_state": "0" }),
            json!({ "omaha_blocklist_state": 2 }),
            json!({ "omaha_blocklist_state": false }),
            json!({ "extension_telemetry_service_blocklist_state": 1 }),
            json!({ "extension_telemetry_service_blocklist_state": 0.0 }),
            json!({ "from_webstore": "true" }),
            json!({ "from_webstore": false, "manifest": null }),
            json!({ "from_webstore": null, "manifest": null }),
            json!({ "from_webstore": false, "manifest": { "name": "n" } }),
            json!({ "manifest": { "name": "Edge's", "update_url": edge } }),
            json!({ "manifest": { "name": "Own host", "update_url": "https://example.com/u.xml" } }),
            json!({ "manifest": { "name": "Lookalike", "update_url": format!("{cws}.example.com") } }),
            json!({ "manifest": { "update_url": 5 } }),
            json!({ "manifest": "x" }),
            json!({ "manifest": { "theme": {}, "update_url": cws } }),
            json!({ "manifest": { "app": { "launch": {} }, "update_url": cws } }),
            json!({ "manifest": { "export": {}, "update_url": cws } }),
            json!({ "manifest": { "name": 5, "update_url": cws } }),
        ]);
        let expected: Vec<String> = (0..kept.len()).map(id).collect();
        let entries: Vec<Value> = kept.into_iter().chain(dropped).map(entry).collect();
        assert_eq!(found_ids("origin", &entries), expected);
    }

    #[test]
    fn chromium_both_preference_files_are_merged_by_id() {
        let dir = folder("merge");
        assert_eq!(extensions(&dir), Err(Error::Missing));
        put(&dir, "Preferences", &json!({ "other": 1 }));
        assert_eq!(extensions(&dir), Ok(Vec::new()));
        for wrong in [json!({ "extensions": 3 }), prefs(&json!([1])), prefs(&json!("x"))] {
            put(&dir, "Preferences", &wrong);
            assert_eq!(extensions(&dir), Ok(Vec::new()), "{wrong}");
        }
        put(
            &dir,
            "Preferences",
            &prefs(&json!({
                id(4): entry(json!({ "manifest": { "name": "  Four\u{202e}\u{7} ", "update_url": CWS_UPDATE_URLS[1] } })),
                id(2): { "location": 1, "state": 0 },
                id(1): entry(json!({ "state": 0 })),
                "short": entry(json!({})),
                "q".repeat(32): entry(json!({})),
                "A".repeat(32): entry(json!({})),
                "mhjfbmdgcfjbbpaeojofohoefgiehjai": entry(json!({})),
                id(5): 7,
            })),
        );
        put(
            &dir,
            "Secure Preferences",
            &prefs(&json!({
                id(3): entry(json!({ "manifest": { "name": "__MSG_appName__", "update_url": CWS_UPDATE_URLS[0] } })),
                id(2): entry(json!({ "state": null })),
                id(1): entry(json!({})),
                id(6): entry(json!({ "manifest": { "name": "n".repeat(2000) } })),
                id(7): null,
            })),
        );
        let found = extensions(&dir).unwrap();
        let listed: Vec<(&str, &str)> = found.iter().map(|e| (e.id.as_str(), e.name.as_str())).collect();
        let long = "n".repeat(bookmarks::MAX_TITLE);
        // Not id 2: Secure Preferences says nothing of its `state`, so the
        // other file's 0 stands.
        assert_eq!(
            listed,
            [
                // Secure Preferences wins over the other file's `state` 0.
                (id(1).as_str(), "Ext"),
                (id(3).as_str(), ""),
                // Not id 4: only the protected file's ids count.
                (id(6).as_str(), long.as_str()),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chromium_the_protected_file_alone_names_the_extensions() {
        let dir = folder("protected");
        put(&dir, "Preferences", &prefs(&json!({ id(1): entry(json!({})), id(2): entry(json!({})) })));
        let ids = |dir: &Path| extensions(dir).map(|list| list.into_iter().map(|e| e.id).collect::<Vec<_>>());
        // Without a list there (no file, none in it, an empty one), the other
        // file's stands.
        assert_eq!(ids(&dir), Ok(vec![id(1), id(2)]));
        for empty in [json!({}), prefs(&json!({})), prefs(&json!(7))] {
            put(&dir, "Secure Preferences", &empty);
            assert_eq!(ids(&dir), Ok(vec![id(1), id(2)]), "{empty}");
        }
        put(&dir, "Secure Preferences", &prefs(&json!({ id(2): entry(json!({})) })));
        assert_eq!(ids(&dir), Ok(vec![id(2)]));
        // A block the other file records still stands.
        put(&dir, "Preferences", &prefs(&json!({ id(2): { "blacklist_state": 1 } })));
        assert_eq!(ids(&dir), Ok(Vec::new()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chromium_a_block_in_either_preference_file_wins() {
        let dir = folder("blocked");
        let marks = [
            ("blacklist", json!(true), json!(false)),
            ("blacklist_state", json!(1), json!(0)),
            ("omaha_blocklist_state", json!(1), json!(0)),
            ("extension_telemetry_service_blocklist_state", json!(1), json!(0)),
            ("blacklist_state", Value::Null, json!(0)),
        ];
        for (key, block, clear) in marks {
            let marked = |mark: &Value| {
                let mut e = entry(json!({}));
                e.as_object_mut().unwrap().insert(key.to_owned(), mark.clone());
                prefs(&json!({ id(1): e }))
            };
            for (plain, secure, kept) in [(&block, &clear, 0), (&clear, &block, 0), (&clear, &clear, 1)] {
                put(&dir, "Preferences", &marked(plain));
                put(&dir, "Secure Preferences", &marked(secure));
                assert_eq!(extensions(&dir).map(|e| e.len()), Ok(kept), "{key}: {plain} then {secure}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chromium_one_unreadable_preference_file_fails_the_list() {
        let dir = folder("unreadable");
        put(&dir, "Secure Preferences", &prefs(&json!({ id(1): entry(json!({})) })));
        assert_eq!(extensions(&dir).map(|e| e.len()), Ok(1));
        let deep = format!("{{\"x\":{}{}}}", "[".repeat(100_000), "]".repeat(100_000));
        for text in ["{", "[]", deep.as_str()] {
            std::fs::write(dir.join("Preferences"), text).unwrap();
            assert_eq!(extensions(&dir), Err(Error::Bad));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chromium_extension_count_is_capped() {
        let dir = folder("count");
        let letters = |n: usize| -> String {
            (0..32).rev().map(|i| char::from(b"abcdefghijklmnop"[n.checked_shr(4 * i).unwrap_or(0) % 16])).collect()
        };
        let settings: Map<String, Value> =
            (0..extensions::MAX_ITEMS + 5).map(|n| (letters(n), entry(json!({})))).collect();
        put(&dir, "Secure Preferences", &prefs(&Value::Object(settings)));
        let found = extensions(&dir).unwrap();
        assert_eq!(found.len(), extensions::MAX_ITEMS);
        assert_eq!(found[0].id, letters(0));
        assert!(found.windows(2).all(|w| w[0].id < w[1].id), "by id");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
