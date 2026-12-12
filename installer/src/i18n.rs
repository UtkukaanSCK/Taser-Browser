//! The text Setup shows: one table per language, English the default. This is
//! a small copy of Taser's `src/i18n.rs` (same table format, `{name}` places,
//! `{{key}}` page syntax, English fallback and page script; it leaves out the
//! plural form, and the language in use is not switchable), kept apart so the
//! two crates share no code. The tests below mirror the browser's.
//!
//! A table is a flat JSON object of `key -> text` (`src/i18n/<language>.json`,
//! embedded with `include_str!`). Keys are lower-case words joined by `.` and
//! `-`, named for what the text is, never for its English wording. English is
//! complete; another language gets the English text for a key it leaves out,
//! but a table Setup ships holds every key (a unit test says so).
//!
//! - Rust code asks with [`t`] or [`tf`]: the message boxes, the window title,
//!   and the few texts Setup writes into the system (the shortcut's tooltip,
//!   the browser's description in Default apps).
//! - The wizard page (`ui/setup.html`) is written with `{{key}}` where fixed
//!   text goes; [`render_page`] fills it in when the page is served
//!   (HTML-escaped, so a table can never add markup).
//! - The page script reads the rest from `/strings.js` ([`script`], the
//!   chosen language over English as one frozen object) through `xbT` of
//!   Taser's own `ui/js/i18n.js`, which Setup serves as it is.
//!
//! Left in English on purpose: the command-line usage line and every
//! `eprintln!` (diagnostics, never shown in a window), the system's own error
//! messages that follow a text (`{detail}`, `{reason}`), the exe's version
//! resource (`build.rs`), and product names (DuckDuckGo, Google, Bing, Taser).
//!
//! Adding a language: put `<language>.json` next to `en.json`, add a
//! [`Language`] variant (the compiler then shows the matches to extend), and
//! make [`current`] choose it.

use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::OnceLock;

/// A language Setup can be shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
}

impl Language {
    /// Every language, English first.
    #[cfg_attr(not(test), allow(dead_code))]
    pub const ALL: &'static [Language] = &[Language::English];

    /// The language whose table is complete and fills any gap.
    pub const DEFAULT: Language = Language::English;

    /// The table's JSON text.
    fn source(self) -> &'static str {
        match self {
            Language::English => include_str!("i18n/en.json"),
        }
    }
}

/// The language in use: the one place that chooses. English until a second
/// table exists.
///
/// Taser has a `language` setting now (`settings::LanguageChoice`: `system`,
/// `en` or `tr` in `settings.json`), but Setup does not read it yet, so this
/// is English whatever the setting says. Setup has no settings of its own, so
/// once it has a second table it should choose, in this order:
/// 1. the `language` value of an existing profile's `settings.json` when it is
///    `en` or `tr` (an update or an uninstall then speaks the language the
///    user chose in Taser; `choices.rs` already reads that file leniently and
///    size-capped, and the lookup would ask it for that one key);
/// 2. else (`system`, no file, an unreadable file or an unknown value) the
///    Windows display language, as Taser does for `system`:
///    `GetUserDefaultUILanguage`, matched to a table by its primary language;
/// 3. else [`Language::DEFAULT`].
///
/// The answer must stay the same for the whole run, so a wizard never changes
/// language halfway.
pub fn current() -> Language {
    Language::DEFAULT
}

type Table = HashMap<String, String>;

/// Reads a table. A key twice, or a value that is not text, is an error: a
/// plain `HashMap` would keep the last duplicate without a word.
fn parse(json: &str) -> Result<Table, String> {
    struct Entries(Vec<(String, String)>);

    impl<'de> Deserialize<'de> for Entries {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> Visitor<'de> for V {
                type Value = Entries;
                fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                    f.write_str("an object of texts")
                }
                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entries, A::Error> {
                    let mut all = Vec::new();
                    while let Some(pair) = map.next_entry::<String, String>()? {
                        all.push(pair);
                    }
                    Ok(Entries(all))
                }
            }
            d.deserialize_map(V)
        }
    }

    let Entries(all) = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let mut table = Table::with_capacity(all.len());
    for (key, text) in all {
        if table.insert(key.clone(), text).is_some() {
            return Err(format!("key twice: {key}"));
        }
    }
    Ok(table)
}

fn load(lang: Language) -> Table {
    parse(lang.source()).unwrap_or_else(|e| {
        log!("the {lang:?} text table is unreadable: {e}");
        Table::new()
    })
}

fn table(lang: Language) -> &'static Table {
    static ENGLISH: OnceLock<Table> = OnceLock::new();
    match lang {
        Language::English => ENGLISH.get_or_init(|| load(Language::English)),
    }
}

/// The text of `key` in `primary`, else in `fallback`.
fn pick<'a>(primary: &'a Table, fallback: &'a Table, key: &str) -> Option<&'a str> {
    primary.get(key).or_else(|| fallback.get(key)).map(String::as_str)
}

fn lookup(key: &str) -> Option<&'static str> {
    pick(table(current()), table(Language::DEFAULT), key)
}

/// The text for `key` in the language in use, else in English. A key that is
/// in no table (a bug the tests look for) answers as itself.
pub fn t(key: &'static str) -> &'static str {
    lookup(key).unwrap_or(key)
}

/// `{name}` places of `text` replaced by the value given for `name`, in one
/// pass; a place without a value stays as it is.
fn fill(text: &str, args: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let value = after.find('}').and_then(|end| {
            let name = &after[..end];
            args.iter().find(|(n, _)| *n == name).map(|(_, value)| (*value, end))
        });
        match value {
            Some((value, end)) => {
                out.push_str(value);
                rest = &after[end + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `t(key)` with its `{name}` places filled from `args`.
pub fn tf(key: &'static str, args: &[(&str, &str)]) -> String {
    fill(t(key), args)
}

/// `text` as HTML text or a double-quoted attribute value.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// Whether `key` is spelled the way every key is.
fn is_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key.split('.').all(|part| {
            !part.is_empty()
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// `html` with each `{{key}}` replaced by that key's text, escaped. A
/// `{{...}}` that is not a key is left as it is.
pub fn render_page(html: &str) -> String {
    let mut out = String::with_capacity(html.len() + html.len() / 4);
    let mut rest = html;
    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        match after.find("}}") {
            Some(end) if is_key(&after[..end]) => {
                let key = &after[..end];
                out.push_str(&escape(lookup(key).unwrap_or(key)));
                rest = &after[end + 2..];
            }
            _ => {
                out.push_str("{{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `/strings.js`: every text of the language in use (English where it has
/// none) as the frozen object `window.xbStrings`, for `ui/js/i18n.js`.
pub fn script() -> String {
    let mut all: BTreeMap<&str, &str> = BTreeMap::new();
    for lang in [Language::DEFAULT, current()] {
        all.extend(table(lang).iter().map(|(k, v)| (k.as_str(), v.as_str())));
    }
    let json = serde_json::to_string(&all).unwrap_or_else(|_| "{}".to_string());
    format!("\"use strict\";\nwindow.xbStrings = Object.freeze({json});\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    fn table_of(pairs: &[(&str, &str)]) -> Table {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// The `{name}` places of a text, sorted.
    fn places(text: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            let after = &rest[open + 1..];
            match after.find('}') {
                Some(end) => {
                    found.insert(after[..end].to_string());
                    rest = &after[end + 1..];
                }
                None => break,
            }
        }
        found
    }

    /// What is wrong with `other` as a table next to the English `en`.
    fn problems(en: &Table, other: &Table) -> Vec<String> {
        let mut bad = Vec::new();
        for (key, text) in other {
            let Some(english) = en.get(key) else {
                bad.push(format!("{key}: not a key of the English table"));
                continue;
            };
            if places(text) != places(english) {
                bad.push(format!("{key}: places {:?} differ from English {:?}", places(text), places(english)));
            }
        }
        bad
    }

    /// What is wrong with a table on its own.
    fn malformed(table: &Table) -> Vec<String> {
        let mut bad = Vec::new();
        for (key, text) in table {
            if !is_key(key) {
                bad.push(format!("{key}: not spelled like a key"));
            }
            if text.is_empty() || text.chars().count() > 600 {
                bad.push(format!("{key}: empty or over 600 characters"));
            }
            if text.chars().any(|c| c.is_control() && c != '\n') {
                bad.push(format!("{key}: a control character"));
            }
            if text.contains("{{") || text.contains("}}") {
                bad.push(format!("{key}: braces doubled (that is the page syntax)"));
            }
            if text.contains('<') || (text.contains('&') && text.contains(';')) {
                bad.push(format!("{key}: markup (a text is never HTML)"));
            }
        }
        bad
    }

    #[test]
    fn every_table_reads_and_is_well_formed() {
        for &lang in Language::ALL {
            let table = parse(lang.source()).unwrap_or_else(|e| panic!("{lang:?}: {e}"));
            assert!(!table.is_empty(), "{lang:?}");
            assert_eq!(malformed(&table), Vec::<String>::new(), "{lang:?}");
        }
        assert_eq!(&parse(Language::DEFAULT.source()).unwrap(), table(Language::DEFAULT));
        assert!(parse(r#"{"a.b": "x", "a.b": "y"}"#).is_err(), "a key twice");
        assert!(parse(r#"{"a": 1}"#).is_err(), "not a text");
        assert!(parse("[]").is_err());
    }

    #[test]
    fn no_table_has_a_key_or_a_place_english_lacks() {
        let en = table(Language::DEFAULT);
        for &lang in Language::ALL {
            assert_eq!(problems(en, table(lang)), Vec::<String>::new(), "{lang:?}");
        }
        // The check itself: an unknown key, and a place gone or renamed.
        let en = table_of(&[("a.one", "{n} item"), ("a.two", "Hello")]);
        assert_eq!(problems(&en, &table_of(&[("a.one", "{n} öğe")])), Vec::<String>::new(), "a gap is allowed");
        assert_eq!(problems(&en, &table_of(&[("a.three", "x")])).len(), 1);
        assert_eq!(problems(&en, &table_of(&[("a.one", "item")])).len(), 1);
        assert_eq!(problems(&en, &table_of(&[("a.one", "{count} item")])).len(), 1);
        // And the on-its-own check.
        assert_eq!(malformed(&table_of(&[("Bad key", ""), ("a.b", "<b>x</b>"), ("a.c", "{{a.b}}")])).len(), 4);
    }

    #[test]
    fn every_language_has_every_english_key() {
        // A table may leave a key out and fall back to English, but the ones we
        // ship do not: a missing text is a text nobody translated.
        let en = table(Language::DEFAULT);
        for &lang in Language::ALL {
            let mut missing: Vec<&String> = en.keys().filter(|k| !table(lang).contains_key(*k)).collect();
            missing.sort();
            assert_eq!(missing, Vec::<&String>::new(), "{lang:?} lacks these English keys");
        }
    }

    #[test]
    fn a_table_that_is_english_in_disguise_is_found() {
        // Texts a translation may keep as they are (a name that is the same in
        // both languages); none yet.
        const SAME: &[&str] = &[];
        let en = table(Language::DEFAULT);
        for &lang in Language::ALL.iter().filter(|&&l| l != Language::DEFAULT) {
            let mut same: Vec<&str> = table(lang)
                .iter()
                .filter(|(k, v)| en.get(*k) == Some(*v) && !SAME.contains(&k.as_str()))
                .map(|(k, _)| k.as_str())
                .collect();
            same.sort_unstable();
            assert_eq!(same, Vec::<&str>::new(), "{lang:?}: left in English (or add to SAME)");
        }
    }

    #[test]
    fn a_missing_key_falls_back_to_english() {
        let en = table_of(&[("a", "English a"), ("b", "English b")]);
        let other = table_of(&[("a", "Other a")]);
        assert_eq!(pick(&other, &en, "a"), Some("Other a"));
        assert_eq!(pick(&other, &en, "b"), Some("English b"));
        assert_eq!(pick(&other, &en, "c"), None);
    }

    #[test]
    fn english_is_what_setup_shows() {
        assert_eq!(current(), Language::English);
        assert_eq!(t("app.title"), "Taser Setup");
        assert_eq!(t("no.such.key"), "no.such.key", "a key in no table answers as itself");
    }

    #[test]
    fn places_are_filled_in_one_pass_as_plain_text() {
        assert_eq!(fill("{a} and {b}", &[("a", "1"), ("b", "2")]), "1 and 2");
        assert_eq!(fill("{a} {c} {", &[("a", "x")]), "x {c} {", "no value: left as it is");
        assert_eq!(fill("{a}", &[("a", "{b}"), ("b", "no")]), "{b}", "a value is not read again");
        assert_eq!(fill("100%", &[]), "100%");
        assert_eq!(fill("{a}", &[("a", "<b>&\"%s{}")]), "<b>&\"%s{}", "values go in untouched");
        assert_eq!(tf("step.of", &[("step", "2"), ("steps", "5")]), "Step 2 of 5");
        assert_eq!(
            tf("removal.left-not-profile", &[("path", r"C:\x")]),
            r"C:\x: not a Taser profile folder, left alone"
        );
    }

    #[test]
    fn a_page_gets_its_text_escaped() {
        assert_eq!(render_page(r#"<a title="{{button.back}}">{{button.cancel}}</a>"#), r#"<a title="Back">Cancel</a>"#);
        assert_eq!(escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;'");
        assert_eq!(render_page("{{ not a key }} {{Bad}} {{"), "{{ not a key }} {{Bad}} {{");
        assert_eq!(render_page("{{no.such}}"), "no.such");
        let page = render_page(include_str!("../ui/setup.html"));
        assert!(!page.contains("{{"), "a place is left over");
        assert!(page.contains(r#"<html lang="en">"#));
    }

    #[test]
    fn the_script_holds_every_text_as_a_frozen_object() {
        let js = script();
        assert!(js.starts_with("\"use strict\";\nwindow.xbStrings = Object.freeze({"), "{js}");
        assert!(js.contains("\"button.cancel\":\"Cancel\""));
        assert!(js.trim_end().ends_with("});"));
        let start = js.find('{').unwrap();
        let end = js.rfind('}').unwrap();
        let all: BTreeMap<String, String> = serde_json::from_str(&js[start..=end]).unwrap();
        assert_eq!(all.len(), table(Language::DEFAULT).len());
    }

    // ---- the keys the sources use ----

    fn files_under(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                files_under(&path, ext, out);
            } else if path.extension().is_some_and(|e| e == ext) {
                out.push(path);
            }
        }
    }

    /// `text` of a source with its comments blanked out, so a key named in a
    /// comment (an example, a note) does not count as used. Strings are
    /// skipped whole, so the `//` of an address in one starts nothing.
    fn without_comments(name: &str, text: &str) -> String {
        if name.ends_with(".html") {
            let mut out = String::new();
            let mut rest = text;
            while let Some(open) = rest.find("<!--") {
                out.push_str(&rest[..open]);
                rest = rest[open..].find("-->").map_or("", |end| &rest[open + end + 3..]);
            }
            out.push_str(rest);
            return out;
        }
        let js = name.ends_with(".js");
        let chars: Vec<char> = text.chars().collect();
        let at = |i: usize| chars.get(i).copied();
        let mut out = String::with_capacity(text.len());
        let mut i = 0;
        while let Some(c) = at(i) {
            if c == '/' && at(i + 1) == Some('/') {
                while at(i).is_some_and(|x| x != '\n') {
                    i += 1;
                }
            } else if c == '/' && at(i + 1) == Some('*') {
                i += 2;
                while at(i).is_some() && !(at(i) == Some('*') && at(i + 1) == Some('/')) {
                    i += 1;
                }
                i += 2;
            } else if c == '"' || (js && (c == '\'' || c == '`')) {
                // A string: copied whole, up to its closing quote.
                out.push(c);
                i += 1;
                while let Some(x) = at(i).filter(|&x| x != c) {
                    out.push(x);
                    if x == '\\'
                        && let Some(escaped) = at(i + 1)
                    {
                        out.push(escaped);
                        i += 1;
                    }
                    i += 1;
                }
                if at(i).is_some() {
                    out.push(c);
                    i += 1;
                }
            } else if !js && c == '\'' {
                // A Rust character literal (`'"'`, `'\''`) is copied whole, so the
                // quote in it opens no string; a lifetime is just the tick.
                let end = if at(i + 1) == Some('\\') {
                    (i + 3..chars.len()).find(|&j| chars[j] == '\'')
                } else {
                    (at(i + 2) == Some('\'')).then_some(i + 2)
                };
                let stop = end.unwrap_or(i);
                out.extend(&chars[i..=stop]);
                i = stop + 1;
            } else {
                out.push(c);
                i += 1;
            }
        }
        out
    }

    /// `text` of a Rust source up to its unit tests (`#[cfg(test)] mod tests`,
    /// last in every file), so a key quoted only by a test cannot make a dead
    /// text look used. Other sources are returned whole.
    fn without_tests(text: &str) -> &str {
        let mut at = 0;
        while let Some(found) = text[at..].find("#[cfg(test)]") {
            let start = at + found;
            let after = text[start + "#[cfg(test)]".len()..].trim_start();
            if after.starts_with("mod tests") {
                return &text[..start];
            }
            at = start + 1;
        }
        text
    }

    /// The text of every source that may name a key (comments blanked out, Rust
    /// without its unit tests), with this file left out: its tests quote keys that exist on purpose
    /// (or do not).
    fn sources() -> Vec<(String, String)> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut paths = Vec::new();
        files_under(&root.join("src"), "rs", &mut paths);
        files_under(&root.join("ui"), "js", &mut paths);
        files_under(&root.join("ui"), "html", &mut paths);
        paths.retain(|p| p.file_name().is_some_and(|n| n != "i18n.rs"));
        paths
            .into_iter()
            .map(|p| {
                let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
                let name = p.strip_prefix(root).unwrap_or(&p).display().to_string();
                let text = without_comments(&name, &text);
                (name, without_tests(&text).to_string())
            })
            .collect()
    }

    /// The keys written as `<call>"key"` in `text`, for each of `calls`.
    fn called(text: &str, calls: &[&str]) -> Vec<String> {
        let mut found = Vec::new();
        for call in calls {
            let mut rest = text;
            while let Some(at) = rest.find(call) {
                rest = &rest[at + call.len()..];
                if let Some(end) = rest.find('"') {
                    found.push(rest[..end].to_string());
                }
            }
        }
        found
    }

    /// The keys a source asks for with a call.
    fn asked(name: &str, text: &str) -> Vec<String> {
        if name.ends_with(".rs") {
            called(text, &["i18n::t(\"", "i18n::tf(\""])
        } else if name.ends_with(".js") {
            called(text, &["xbT(\""])
        } else {
            // A page: `{{key}}`.
            text.split("{{").skip(1).filter_map(|part| part.split_once("}}").map(|(k, _)| k.to_string())).collect()
        }
    }

    /// Every `"word.word"` literal of `text` whose first word starts a key of
    /// the table (`"note.reason.newer"`, a key kept in a table of a script),
    /// which is how a key kept apart from its call is still seen.
    fn quoted_keys(text: &str, prefixes: &BTreeSet<&str>) -> Vec<String> {
        let mut found = Vec::new();
        let mut rest = text;
        while let Some(at) = rest.find('"') {
            rest = &rest[at + 1..];
            let end = rest.find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.'));
            if let Some(end) = end.filter(|&e| rest[e..].starts_with('"')) {
                let word = &rest[..end];
                let first = word.split('.').next().unwrap_or("");
                if word.contains('.') && prefixes.contains(first) && is_key(word) {
                    found.push(word.to_string());
                }
            }
        }
        found
    }

    #[test]
    fn every_key_the_sources_use_is_in_english_and_every_english_key_is_used() {
        let en = table(Language::DEFAULT);
        let sources = sources();
        let prefixes: BTreeSet<&str> = en.keys().filter_map(|k| k.split('.').next()).collect();
        let mut used = BTreeSet::new();
        let mut missing = Vec::new();
        for (name, text) in &sources {
            for key in asked(name, text).into_iter().chain(quoted_keys(text, &prefixes)) {
                if !en.contains_key(&key) {
                    missing.push(format!("{name}: {key}"));
                }
                used.insert(key);
            }
        }
        missing.sort();
        missing.dedup();
        assert_eq!(missing, Vec::<String>::new(), "keys the sources ask for and English lacks");

        let mut unused: Vec<&String> = en.keys().filter(|key| !used.contains(*key)).collect();
        unused.sort();
        assert_eq!(unused, Vec::<&String>::new(), "English texts no source uses");
    }

    #[test]
    fn the_key_finders_see_calls_and_tables() {
        let src = "fn a() { i18n::t(\"app.title\"); }\n#[cfg(test)]\nmod tests { fn b() { i18n::t(\"app.no\"); } }";
        assert_eq!(without_tests(src), "fn a() { i18n::t(\"app.title\"); }\n");
        assert_eq!(without_tests("#[cfg(test)]\nmod res;\nfn c() {}"), "#[cfg(test)]\nmod res;\nfn c() {}");
        let en: BTreeSet<&str> = ["note", "app"].into();
        let rs = without_comments(
            "a.rs",
            "// i18n::t(\"app.no\")\nlet a = i18n::tf(\"note.x\", &[]); let u = \"https://a.b\";",
        );
        assert_eq!(asked("a.rs", &rs), ["note.x"]);
        assert_eq!(quoted_keys(&rs, &en), ["note.x"]);
        let js = without_comments(
            "a.js",
            "const K = { a: \"note.reason.newer\" }; /* xbT(\"app.no\") */ xbT(\"app.title\");",
        );
        assert_eq!(asked("a.js", &js), ["app.title"]);
        assert_eq!(quoted_keys(&js, &en), ["note.reason.newer", "app.title"]);
        assert_eq!(
            asked("a.html", &without_comments("a.html", "<!-- {{app.no}} --><b>{{app.title}}</b>")),
            ["app.title"]
        );
    }
}
