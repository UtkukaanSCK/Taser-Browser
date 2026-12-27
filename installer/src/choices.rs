//! What the wizard asks, and how the answers reach Taser: five keys of its
//! settings.json (`engine`, `startup`, `appearance`, `tracking` and the
//! boolean `first_run_ublock`), with the same ids taser's src/settings.rs
//! reads, and `import` when there is something to bring from another
//! browser.
//!
//! - No file yet: one is written with `"v": 1` and those keys; every other
//!   setting reads as its default in Taser.
//! - A `"v": 1` file: those keys are set, everything else is kept as it
//!   is (unknown keys too), and the old file goes to `.bak` first.
//! - `import` is never read back: each run of Setup starts at "Don't import",
//!   and that answer takes the key out again.
//! - A file Taser would not use as is (newer version, bad JSON, no or zero
//!   `"v"`, over the size limit) is left alone: Taser has its own rules for
//!   those, and setup never decides for it.

use crate::browsers::Browser;
use serde::Serialize;
use serde_json::{Map, Value};

/// The wizard and the quiet install offer these three; `custom` (the user's
/// own, set up in Taser's settings) is kept when the file already has it.
pub const ENGINES: [&str; 3] = ["duckduckgo", "google", "bing"];
const ENGINES_READ: [&str; 4] = ["duckduckgo", "google", "bing", "custom"];
/// The wizard offers these two; `home` (needs a home page address) is kept
/// when the file already has it.
pub const STARTUPS: [&str; 2] = ["last", "blank"];
const STARTUPS_READ: [&str; 3] = ["last", "blank", "home"];
pub const APPEARANCES: [&str; 3] = ["system", "light", "dark"];
pub const TRACKINGS: [&str; 4] = ["basic", "balanced", "strict", "off"];

/// Taser's limit for settings.json (`Settings::MAX_BYTES`).
pub const SETTINGS_MAX_BYTES: usize = 128 * 1024;
/// The settings.json format version setup understands (`store::VERSION`).
const VERSION: u64 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Choices {
    pub engine: &'static str,
    pub startup: &'static str,
    pub appearance: &'static str,
    pub tracking: &'static str,
    /// Taser installs uBlock Origin Lite on its first start
    /// (`first_run_ublock`).
    pub ublock: bool,
    pub desktop: bool,
    pub start_menu: bool,
    /// Listed among Windows' browsers (Default apps), so it can be made the
    /// default one.
    pub register: bool,
    /// The browser Taser brings things from the next time it starts; None is
    /// "Don't import".
    pub import: Option<Browser>,
    pub import_bookmarks: bool,
    pub import_history: bool,
    pub import_extensions: bool,
    /// The import question was put to the user, so the answer replaces an
    /// unfinished one. Otherwise (a quiet install, or no browser found)
    /// settings.json keeps its own.
    #[serde(skip)]
    pub import_asked: bool,
}

impl Default for Choices {
    /// Taser's own defaults, and every shortcut.
    fn default() -> Self {
        Self {
            engine: "duckduckgo",
            startup: "last",
            appearance: "system",
            tracking: "balanced",
            ublock: true,
            desktop: true,
            start_menu: true,
            register: true,
            import: None,
            import_bookmarks: false,
            import_history: false,
            import_extensions: false,
            import_asked: false,
        }
    }
}

/// `id` as the `'static` entry of `ids`, if it is one.
pub fn pick(ids: &[&'static str], id: &str) -> Option<&'static str> {
    ids.iter().copied().find(|known| *known == id)
}

impl Choices {
    /// Picks where to import from. A browser picked after "Don't import" has
    /// every box ticked; "Don't import" clears them.
    pub fn set_import(&mut self, from: Option<Browser>) {
        if self.import.is_none() || from.is_none() {
            self.import_bookmarks = from.is_some();
            self.import_history = from.is_some();
            self.import_extensions = from.is_some();
        }
        self.import = from;
        self.import_asked = true;
    }

    /// The `import` value of settings.json (Taser's `settings::Import`), or
    /// None when there is nothing to bring.
    fn import_value(&self) -> Option<Value> {
        let from = self.import?;
        let any = self.import_bookmarks || self.import_history || self.import_extensions;
        any.then(|| {
            serde_json::json!({
                "from": from.id(),
                "bookmarks": self.import_bookmarks,
                "history": self.import_history,
                "extensions": self.import_extensions,
            })
        })
    }

    /// Defaults, with what the settings.json at `path` already holds (see
    /// `with_settings`); a file bigger than settings.json may be counts as
    /// none. Both the wizard and a quiet install start here, so an update
    /// keeps the answers the user gave last time.
    pub fn from_settings_file(path: Option<&std::path::Path>) -> Self {
        Self::default().with_settings(read_settings(path).as_deref())
    }

    /// Defaults, with the five settings taken from an existing settings.json
    /// where it has a value Taser knows (an update starts from what is set).
    pub fn with_settings(mut self, settings: Option<&[u8]>) -> Self {
        let Some(obj) = settings.and_then(read_object) else { return self };
        let get = |key: &str, ids: &[&'static str]| obj.get(key).and_then(Value::as_str).and_then(|v| pick(ids, v));
        if let Some(v) = get("engine", &ENGINES_READ) {
            self.engine = v;
        }
        if let Some(v) = get("startup", &STARTUPS_READ) {
            self.startup = v;
        }
        if let Some(v) = get("appearance", &APPEARANCES) {
            self.appearance = v;
        }
        if let Some(v) = get("tracking", &TRACKINGS) {
            self.tracking = v;
        }
        // Only a boolean, as Taser reads it.
        if let Some(v) = obj.get("first_run_ublock").and_then(Value::as_bool) {
            self.ublock = v;
        }
        self
    }
}

/// What to do with settings.json.
#[derive(Debug, PartialEq, Eq)]
pub enum Merge {
    /// Write these bytes (with a `.bak` of the old file when there was one).
    Write(Vec<u8>),
    /// Leave the file alone, for this reason.
    Keep(&'static str),
}

/// The settings.json at `path`; None when there is none, it cannot be read
/// or it is bigger than Taser allows.
fn read_settings(path: Option<&std::path::Path>) -> Option<Vec<u8>> {
    let path = path?;
    let len = std::fs::metadata(path).ok()?.len();
    (len <= SETTINGS_MAX_BYTES as u64).then(|| std::fs::read(path).ok()).flatten()
}

/// The text value of `key` in the settings.json at `path`, read as leniently
/// as the answers are: a missing, unreadable, oversized or malformed file, or
/// a value that is not text, is None. Only reads.
///
/// It does not do what Taser's store does on load: it does not check the
/// file's `"v"` version, and it does not fall back to `settings.json.bak`
/// when the file is damaged. So on a damaged profile Setup may take the
/// Windows language while Taser, reading the backup, shows the language
/// chosen there. Left that way: the backup is Taser's to read.
pub fn settings_text(path: Option<&std::path::Path>, key: &str) -> Option<String> {
    let obj = read_object(&read_settings(path)?)?;
    obj.get(key)?.as_str().map(str::to_string)
}

fn read_object(bytes: &[u8]) -> Option<Map<String, Value>> {
    if bytes.len() > SETTINGS_MAX_BYTES {
        return None;
    }
    match serde_json::from_slice(bytes).ok()? {
        Value::Object(obj) => Some(obj),
        _ => None,
    }
}

/// settings.json with the answers in it; `existing` is the file as it is
/// (None when there is none).
pub fn merge(existing: Option<&[u8]>, c: &Choices) -> Merge {
    let mut obj = match existing {
        None => {
            let mut obj = Map::new();
            obj.insert("v".into(), VERSION.into());
            obj
        }
        Some(bytes) => {
            let Some(obj) = read_object(bytes) else { return Merge::Keep("unreadable") };
            match obj.get("v").and_then(Value::as_u64) {
                Some(VERSION) => obj,
                Some(v) if v > VERSION => return Merge::Keep("newer"),
                _ => return Merge::Keep("unreadable"),
            }
        }
    };
    obj.insert("engine".into(), c.engine.into());
    obj.insert("startup".into(), c.startup.into());
    obj.insert("appearance".into(), c.appearance.into());
    obj.insert("tracking".into(), c.tracking.into());
    obj.insert("first_run_ublock".into(), c.ublock.into());
    // Set or taken out: the latest answer wins over one Taser has not done.
    if c.import_asked {
        match c.import_value() {
            Some(v) => obj.insert("import".into(), v),
            None => obj.remove("import"),
        };
    }
    match serde_json::to_vec(&Value::Object(obj)) {
        Ok(bytes) if bytes.len() <= SETTINGS_MAX_BYTES => Merge::Write(bytes),
        _ => Merge::Keep("too large"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(m: Merge) -> Value {
        match m {
            Merge::Write(bytes) => serde_json::from_slice(&bytes).unwrap(),
            Merge::Keep(why) => panic!("kept: {why}"),
        }
    }

    #[test]
    fn a_new_file_has_the_version_and_the_five_answers() {
        let c = Choices { engine: "google", tracking: "strict", ..Choices::default() };
        let v = written(merge(None, &c));
        assert_eq!(
            v,
            serde_json::json!({"v": 1, "engine": "google", "startup": "last", "appearance": "system", "tracking": "strict", "first_run_ublock": true})
        );
        let v = written(merge(None, &Choices { ublock: false, ..Choices::default() }));
        assert_eq!(v["first_run_ublock"], false, "the box cleared");
    }

    #[test]
    fn the_ublock_answer_replaces_whatever_the_file_held() {
        for old in [
            &br#"{"v":1,"first_run_ublock":true}"#[..],
            br#"{"v":1,"first_run_ublock":"no"}"#,
            br#"{"v":1,"first_run_ublock":[false]}"#,
        ] {
            let v = written(merge(Some(old), &Choices { ublock: false, ..Choices::default() }));
            assert_eq!(v["first_run_ublock"], false, "{}", String::from_utf8_lossy(old));
        }
        let v = written(merge(Some(br#"{"v":1,"first_run_ublock":false}"#), &Choices::default()));
        assert_eq!(v["first_run_ublock"], true);
    }

    #[test]
    fn importing_is_off_until_chosen_and_a_browser_ticks_every_box() {
        let mut c = Choices::default();
        assert_eq!((c.import, c.import_bookmarks, c.import_history, c.import_extensions), (None, false, false, false));
        c.set_import(Some(Browser::Chrome));
        assert!(c.import_bookmarks && c.import_history && c.import_extensions);
        c.import_history = false;
        c.set_import(Some(Browser::Edge));
        assert!(!c.import_history && c.import_bookmarks, "another browser keeps the boxes");
        c.set_import(None);
        assert!(!c.import_bookmarks && !c.import_history && !c.import_extensions);
        c.set_import(Some(Browser::Brave));
        assert!(c.import_history, "ticked again");
    }

    #[test]
    fn the_import_answer_is_written_and_never_read_back() {
        let mut c = Choices::default();
        c.set_import(Some(Browser::Chrome));
        c.import_extensions = false;
        let v = written(merge(None, &c));
        assert_eq!(
            v["import"],
            serde_json::json!({"from": "chrome", "bookmarks": true, "history": true, "extensions": false})
        );

        let old = serde_json::to_vec(&v).unwrap();
        let again = Choices::default().with_settings(Some(&old));
        assert_eq!(again.import, None, "an update does not import again");
        let v = written(merge(Some(&old), &again));
        assert_eq!(v["import"]["from"], "chrome", "a quiet install keeps one Taser has not done");
        let mut no = again.clone();
        no.set_import(None);
        let v = written(merge(Some(&old), &no));
        assert!(v.get("import").is_none(), "Don't import takes it out");

        c.import_bookmarks = false;
        c.import_history = false;
        let v = written(merge(Some(&old), &c));
        assert!(v.get("import").is_none(), "a browser with every box cleared is nothing to do");
    }

    #[test]
    fn an_existing_file_keeps_its_other_keys() {
        let old = br#"{"v":1,"engine":"bing","autofill":false,"home":"https://example.com/","future_key":[1,2]}"#;
        let c = Choices { engine: "google", ..Choices::default() };
        let v = written(merge(Some(old), &c));
        assert_eq!(v["engine"], "google");
        assert_eq!(v["autofill"], false);
        assert_eq!(v["home"], "https://example.com/");
        assert_eq!(v["future_key"], serde_json::json!([1, 2]));
        assert_eq!(v["v"], 1);
    }

    #[test]
    fn files_taser_would_not_use_are_left_alone() {
        let c = Choices::default();
        assert_eq!(merge(Some(br#"{"v":2,"engine":"bing"}"#), &c), Merge::Keep("newer"));
        assert_eq!(merge(Some(b"{not json"), &c), Merge::Keep("unreadable"));
        assert_eq!(merge(Some(br#"{"engine":"bing"}"#), &c), Merge::Keep("unreadable"));
        assert_eq!(merge(Some(br#"{"v":0}"#), &c), Merge::Keep("unreadable"));
        assert_eq!(merge(Some(br#"{"v":"1"}"#), &c), Merge::Keep("unreadable"));
        assert_eq!(merge(Some(b"[1]"), &c), Merge::Keep("unreadable"));
        let big = format!(r#"{{"v":1,"home":"{}"}}"#, "a".repeat(SETTINGS_MAX_BYTES));
        assert_eq!(merge(Some(big.as_bytes()), &c), Merge::Keep("unreadable"));
    }

    #[test]
    fn an_update_keeps_the_users_own_search_engine() {
        let old = br#"{"v":1,"engine":"custom","custom_engine":{"name":"Example","url":"https://example.com/?q=%s"}}"#;
        let c = Choices::default().with_settings(Some(old));
        assert_eq!(c.engine, "custom", "kept, though the wizard does not offer it");
        assert_eq!(pick(&ENGINES, "custom"), None, "the wizard and /S cannot set it");
        let Merge::Write(new) = merge(Some(old), &c) else { panic!("written") };
        let v: Value = serde_json::from_slice(&new).unwrap();
        assert_eq!(v["engine"], "custom");
        assert_eq!(v["custom_engine"]["url"], "https://example.com/?q=%s");
    }

    #[test]
    fn existing_settings_preselect_known_values_only() {
        let c = Choices::default()
            .with_settings(Some(br#"{"v":1,"engine":"bing","startup":"home","appearance":"evil","tracking":7}"#));
        assert_eq!(c.engine, "bing");
        assert_eq!(c.startup, "home", "kept, though the wizard does not offer it");
        assert_eq!(c.appearance, "system");
        assert_eq!(c.tracking, "balanced");
        assert!(c.ublock, "no value: the default, as Taser reads it");
        let c = Choices::default().with_settings(Some(br#"{"v":1,"first_run_ublock":false}"#));
        assert!(!c.ublock, "an update keeps the answer given last time");
        for bad in ["0", r#""false""#, "null", "[false]", "{}"] {
            let c = Choices::default().with_settings(Some(format!(r#"{{"v":1,"first_run_ublock":{bad}}}"#).as_bytes()));
            assert!(c.ublock, "{bad}: only a boolean says no");
        }
        assert_eq!(Choices::default().with_settings(Some(b"junk")), Choices::default());
        assert_eq!(Choices::default().with_settings(None), Choices::default());
    }

    #[test]
    fn a_settings_file_is_read_only_within_the_cap() {
        let dir = std::env::temp_dir().join(format!("taser-setup-choices-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        std::fs::write(&file, br#"{"v":1,"engine":"google"}"#).unwrap();
        assert_eq!(Choices::from_settings_file(Some(&file)).engine, "google");
        let big = format!(r#"{{"v":1,"engine":"google","home":"{}"}}"#, "a".repeat(SETTINGS_MAX_BYTES));
        std::fs::write(&file, big).unwrap();
        assert_eq!(Choices::from_settings_file(Some(&file)), Choices::default());
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(Choices::from_settings_file(Some(&file)), Choices::default());
        assert_eq!(Choices::from_settings_file(None), Choices::default());
    }

    #[test]
    fn one_setting_is_read_leniently_and_never_written() {
        /// Removes the folder however the test ends, a failed assertion too.
        struct Gone(std::path::PathBuf);
        impl Drop for Gone {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = std::env::temp_dir().join(format!("taser-setup-language-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let gone = Gone(dir.clone());
        let file = dir.join("settings.json");
        let read = |bytes: &[u8]| {
            std::fs::write(&file, bytes).unwrap();
            let value = settings_text(Some(&file), "language");
            assert_eq!(std::fs::read(&file).unwrap(), bytes, "the file is left as it was");
            value
        };
        assert_eq!(read(br#"{"v":1,"language":"tr"}"#).as_deref(), Some("tr"));
        assert_eq!(read(br#"{"language":"system"}"#).as_deref(), Some("system"));
        assert_eq!(read(br#"{"v":1}"#), None);
        assert_eq!(read(br#"{"language":1}"#), None, "not text");
        assert_eq!(read(br#"["language","tr"]"#), None, "not an object");
        assert_eq!(read(b"\xff\xfe junk"), None);
        assert_eq!(read(b""), None);
        // Taser never writes one; serde_json does not skip it, so as malformed.
        assert_eq!(read(b"\xEF\xBB\xBF{\"language\":\"tr\"}"), None, "a byte order mark");
        let big = format!(r#"{{"language":"tr","home":"{}"}}"#, "a".repeat(SETTINGS_MAX_BYTES));
        assert_eq!(read(big.as_bytes()), None, "over the cap");
        drop(gone);
        assert!(!dir.exists());
        assert_eq!(settings_text(Some(&file), "language"), None, "no file");
        assert_eq!(settings_text(None, "language"), None, "no profile");
    }

    #[test]
    fn defaults_are_tasers_defaults() {
        let c = Choices::default();
        assert_eq!((c.engine, c.startup, c.appearance, c.tracking), ("duckduckgo", "last", "system", "balanced"));
        assert!(c.ublock && c.desktop && c.start_menu && c.register);
    }
}
