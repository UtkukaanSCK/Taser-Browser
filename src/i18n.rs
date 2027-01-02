//! The text the user reads: one table per language, English the default.
//!
//! A table is a flat JSON object of `key -> text` (`src/i18n/<language>.json`,
//! embedded with `include_str!`). Keys are lower-case words joined by `.` and
//! `-`, named for what the text is (`strip.reload-page.tip`), never for its
//! English wording. English is complete; another language may leave a key
//! out and gets the English text for it. Rust is the one place that decides
//! the language and holds the text:
//!
//! - Rust code asks with [`t`], [`tf`] or [`plural`].
//! - The three pages (`ui/index.html`, `ui/overlay.html`, `ui/settings.html`) are written with
//!   `{{key}}` where text goes; [`render_page`] fills them in when the page is
//!   served (HTML-escaped, so a table can never add markup).
//! - The page scripts read their text from `/js/strings.js` ([`script`], the
//!   chosen language over English as one frozen object) through `xbT` in
//!   `ui/js/i18n.js`. They fetch nothing and set what they get with
//!   `textContent` or an attribute only.
//!
//! Texts that carry a value have `{name}` places. A place is replaced in one
//! pass by the value given for it and the result is plain text: a value that
//! itself holds `{other}` is not read again, and nothing is ever used as a
//! format string. A count that changes the wording has two keys,
//! `<key>.one` (exactly 1) and `<key>.other`; both get `{n}`.
//!
//! Left in English on purpose: `log!` lines and the technical reason inside
//! some messages (`{reason}` of `webstore.fail.*`, the cause of a failed
//! install), which are diagnostics, and file formats (the bookmark export).
//!
//! The language in use is [`current`]: `settings` sets it from the language
//! setting at start and whenever the setting changes ([`set_current`]). It is
//! English before that, and in a unit test (each test thread has its own, so
//! none can change what another reads).
//!
//! Adding a language: put `<language>.json` next to `en.json`, add a
//! [`Language`] variant (the compiler then shows the matches to extend) and a
//! choice for it in `settings::LanguageChoice`. The table must hold every
//! English key (a unit test says so).

use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::OnceLock;

/// A language the interface can be shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Turkish,
}

/// `LANG_TURKISH`, a primary language of a Windows language id.
const LANG_TURKISH: u16 = 0x1F;

impl Language {
    /// Every language, English first (the language setting lists them).
    pub const ALL: &'static [Language] = &[Language::English, Language::Turkish];

    /// The language whose table is complete and fills any gap.
    pub const DEFAULT: Language = Language::English;

    /// The table's JSON text.
    fn source(self) -> &'static str {
        match self {
            Language::English => include_str!("i18n/en.json"),
            Language::Turkish => include_str!("i18n/tr.json"),
        }
    }

    /// The language of a Windows language id (`GetUserDefaultUILanguage`): by
    /// its primary language, whatever the region, and English for a language
    /// there is no table for. Pure, so it can be tested on its own.
    pub fn from_windows(id: u16) -> Language {
        match id & 0x3FF {
            LANG_TURKISH => Language::Turkish,
            _ => Language::English,
        }
    }

    /// Its place in [`Language::ALL`].
    fn index(self) -> u8 {
        match self {
            Language::English => 0,
            Language::Turkish => 1,
        }
    }
}

/// The language in use: the last [`set_current`], English before any.
#[cfg(not(test))]
static CURRENT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

// Unit tests run on threads of their own, side by side; a test that switches
// the language must not change the English another one reads.
#[cfg(test)]
thread_local! {
    static CURRENT: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// The language in use. Read on any thread (the file dialogs' and the Web
/// Store's too).
pub fn current() -> Language {
    #[cfg(not(test))]
    let index = CURRENT.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    let index = CURRENT.with(std::cell::Cell::get);
    Language::ALL.get(usize::from(index)).copied().unwrap_or(Language::DEFAULT)
}

/// Makes `lang` the language in use: every text asked for from now on is in
/// it. What is drawn already does not change (`settings` reloads the pages).
pub fn set_current(lang: Language) {
    #[cfg(not(test))]
    CURRENT.store(lang.index(), std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    CURRENT.with(|c| c.set(lang.index()));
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
    static TURKISH: OnceLock<Table> = OnceLock::new();
    match lang {
        Language::English => ENGLISH.get_or_init(|| load(Language::English)),
        Language::Turkish => TURKISH.get_or_init(|| load(Language::Turkish)),
    }
}

/// The text of `key` in `primary`, else in `fallback`.
fn pick<'a>(primary: &'a Table, fallback: &'a Table, key: &str) -> Option<&'a str> {
    primary.get(key).or_else(|| fallback.get(key)).map(String::as_str)
}

fn lookup(key: &str) -> Option<&'static str> {
    pick(table(current()), table(Language::DEFAULT), key)
}

/// The text of `key` as `lang` has it (English where it has none), whatever
/// language is in use: for the self-test, which compares one with the other.
#[cfg(any(test, feature = "selftest"))]
pub fn text_in(lang: Language, key: &str) -> Option<&'static str> {
    pick(table(lang), table(Language::DEFAULT), key)
}

/// Every key of the English table, in no set order: for the self-test, which
/// looks for a text a page still has in the other language.
#[cfg(feature = "selftest")]
pub fn keys() -> impl Iterator<Item = &'static str> {
    table(Language::DEFAULT).keys().map(String::as_str)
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

/// The wording of `key` for `n` (`<key>.one` for exactly 1, else
/// `<key>.other`), with `{n}` and the places of `args` filled.
pub fn plural(key: &str, n: u64, args: &[(&str, &str)]) -> String {
    let full = format!("{key}.{}", if n == 1 { "one" } else { "other" });
    let n = n.to_string();
    let mut all = vec![("n", n.as_str())];
    all.extend_from_slice(args);
    match lookup(&full) {
        Some(text) => fill(text, &all),
        None => full,
    }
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

/// `/js/strings.js`: every text of the language in use (English where it has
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
    fn a_missing_key_falls_back_to_english() {
        let en = table_of(&[("a", "English a"), ("b", "English b")]);
        let other = table_of(&[("a", "Other a")]);
        assert_eq!(pick(&other, &en, "a"), Some("Other a"));
        assert_eq!(pick(&other, &en, "b"), Some("English b"));
        assert_eq!(pick(&other, &en, "c"), None);
    }

    #[test]
    fn english_is_what_the_app_shows() {
        assert_eq!(current(), Language::English);
        assert_eq!(t("common.cancel"), "Cancel");
        assert_eq!(t("no.such.key"), "no.such.key", "a key in no table answers as itself");
    }

    #[test]
    fn places_are_filled_in_one_pass_as_plain_text() {
        assert_eq!(fill("{a} and {b}", &[("a", "1"), ("b", "2")]), "1 and 2");
        assert_eq!(fill("{a} {c} {", &[("a", "x")]), "x {c} {", "no value: left as it is");
        assert_eq!(fill("{a}", &[("a", "{b}"), ("b", "no")]), "{b}", "a value is not read again");
        assert_eq!(fill("a {b", &[("b", "x")]), "a {b");
        assert_eq!(fill("100%", &[]), "100%");
        assert_eq!(fill("{a}", &[("a", "<b>&\"%s{}")]), "<b>&\"%s{}", "values go in untouched");
        assert_eq!(tf("strip.zoom", &[("zoom", "150")]), "Reset zoom (150%)");
        assert_eq!(tf("security.tip", &[("status", "x")]), "x · Site information");
    }

    #[test]
    fn a_count_picks_one_or_other() {
        assert_eq!(plural("bookmarks.count", 1, &[]), "1 bookmark");
        assert_eq!(plural("bookmarks.count", 0, &[]), "0 bookmarks");
        assert_eq!(plural("bookmarks.count", 2, &[]), "2 bookmarks");
        assert_eq!(plural("extensions.note.found", 1, &[]), "1 update found; installing one at a time.");
        assert_eq!(plural("perm.list-and-more", 1, &[("list", "a.com")]), "a.com and 1 more site");
        assert_eq!(plural("perm.list-and-more", 3, &[("list", "a.com")]), "a.com and 3 more sites");
        assert_eq!(plural("no.such", 2, &[]), "no.such.other");
    }

    #[test]
    fn a_page_gets_its_text_escaped() {
        assert_eq!(render_page(r#"<a title="{{strip.back}}">{{common.cancel}}</a>"#), r#"<a title="Back">Cancel</a>"#);
        assert_eq!(escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;'");
        assert_eq!(render_page("{{ not a key }} {{Bad}} {{"), "{{ not a key }} {{Bad}} {{");
        assert_eq!(render_page("{{no.such}}"), "no.such");
        let pages =
            [include_str!("../ui/index.html"), include_str!("../ui/overlay.html"), include_str!("../ui/settings.html")];
        for html in pages {
            let page = render_page(html);
            assert!(!page.contains("{{"), "a place is left over");
        }
    }

    #[test]
    fn the_script_holds_every_text_as_a_frozen_object() {
        let js = script();
        assert!(js.starts_with("\"use strict\";\nwindow.xbStrings = Object.freeze({"), "{js}");
        assert!(js.contains("\"common.cancel\":\"Cancel\""));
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

    /// The text of every source that may name a key (comments blanked out),
    /// with this file and `ui/js/i18n.js`, whose notes quote example calls,
    /// left out.
    fn sources() -> Vec<(String, String)> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut paths = Vec::new();
        files_under(&root.join("src"), "rs", &mut paths);
        files_under(&root.join("ui"), "js", &mut paths);
        files_under(&root.join("ui"), "html", &mut paths);
        paths.retain(|p| p.file_name().is_some_and(|n| n != "i18n.rs" && n != "i18n.js"));
        paths
            .into_iter()
            .map(|p| {
                let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
                let name = p.strip_prefix(root).unwrap_or(&p).display().to_string();
                let text = without_comments(&name, &text);
                (name, text)
            })
            .collect()
    }

    /// Each call of `call` (written up to its open parenthesis) in `text`:
    /// `Ok((key, rest))` when its first argument is a string, with `rest` the
    /// text right after the key's closing quote; else `Err` with that
    /// argument, so a key the tests cannot see is not passed over in silence.
    /// Space and line breaks may come before the key (rustfmt wraps a long
    /// call).
    fn call_sites<'t>(text: &'t str, call: &str, js: bool) -> Vec<Result<(&'t str, &'t str), &'t str>> {
        let mut found = Vec::new();
        let mut rest = text;
        while let Some(at) = rest.find(call) {
            rest = &rest[at + call.len()..];
            let arg = rest.trim_start();
            match arg.strip_prefix('"').and_then(|after| after.find('"').map(|end| (after, end))) {
                Some((after, end)) => found.push(Ok((&after[..end], &after[end + 1..]))),
                None => found.push(Err(top_level(arg, js)[0])),
            }
        }
        found
    }

    /// The keys written as `<call>"key"` in `text`, for each of `calls`.
    fn called(text: &str, calls: &[&str], js: bool) -> Vec<String> {
        calls.iter().flat_map(|call| call_sites(text, call, js)).filter_map(Result::ok).map(|(k, _)| k.into()).collect()
    }

    /// `text` cut at its commas outside brackets and strings, up to the first
    /// closing bracket it did not open (or its end), each part trimmed. In a
    /// script `'` and `` ` `` quote too; in Rust `'` starts a lifetime or a
    /// label as often as a character.
    fn top_level(text: &str, js: bool) -> Vec<&str> {
        let (mut parts, mut start, mut depth) = (Vec::new(), 0, 0u32);
        let (mut quote, mut escaped) = (None, false);
        let mut end = text.len();
        for (i, c) in text.char_indices() {
            if let Some(q) = quote {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == q {
                    quote = None;
                }
                continue;
            }
            match c {
                '"' => quote = Some(c),
                '\'' | '`' if js => quote = Some(c),
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' if depth == 0 => {
                    end = i;
                    break;
                }
                ')' | ']' | '}' => depth -= 1,
                ',' if depth == 0 => {
                    parts.push(text[start..i].trim());
                    start = i + 1;
                }
                _ => {}
            }
        }
        parts.push(text[start..end].trim());
        parts
    }

    /// The place names a call passes, from `rest`, the text right after its
    /// key; `vars` is which argument after the key holds them. Rust passes
    /// `&[("name", value), ...]`, a page script `{ name: value, shorthand }`.
    /// None when they are not written out that way, so they cannot be read.
    fn passed(rest: &str, vars: usize, js: bool) -> Option<BTreeSet<String>> {
        // The first part is what lies between the key and its comma: nothing.
        let args = top_level(rest, js);
        let Some(arg) = args.get(1 + vars) else {
            return Some(BTreeSet::new());
        };
        let unquote = |s: &str| s.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
        let mut names = BTreeSet::new();
        if let Some(list) = arg.strip_prefix("&[") {
            for item in top_level(list, js).into_iter().filter(|i| !i.is_empty()) {
                let pair = top_level(item.strip_prefix('(')?, js);
                names.insert(unquote(pair.first()?));
            }
            return Some(names);
        }
        for item in top_level(arg.strip_prefix('{')?, js).into_iter().filter(|i| !i.is_empty()) {
            if item.starts_with("...") {
                return None;
            }
            names.insert(unquote(item.split_once(':').map_or(item, |(name, _)| name)));
        }
        Some(names)
    }

    /// What is wrong with a call of `key` that passes `given`: a place of its
    /// English text left unfilled (it would show as `{name}`) or a name its
    /// text has no place for. A count passes `n` on its own and may leave it
    /// out of a form ("one more site"). A key English lacks is a bug of its
    /// own (`every_key_the_sources_use_is_in_english...`), not a match.
    fn place_mismatch(en: &Table, key: &str, count: bool, given: &BTreeSet<String>) -> Option<String> {
        let forms: Vec<String> =
            if count { vec![format!("{key}.one"), format!("{key}.other")] } else { vec![key.into()] };
        let mut wrong = Vec::new();
        for form in forms {
            let text = en.get(&form).unwrap_or_else(|| panic!("{form} is called for but not in the English table"));
            let have = places(text);
            let unfilled: Vec<&String> = have.iter().filter(|p| !given.contains(*p) && !(count && *p == "n")).collect();
            let unused: Vec<&String> = given.iter().filter(|g| !have.contains(*g)).collect();
            if !unfilled.is_empty() || !unused.is_empty() {
                wrong.push(format!("{form}: text has {have:?}, call passes {given:?}"));
            }
        }
        (!wrong.is_empty()).then(|| wrong.join("; "))
    }

    /// (call, a count, which argument after the key holds the places)
    const RUST_CALLS: &[(&str, bool, usize)] =
        &[("i18n::t(", false, 0), ("i18n::tf(", false, 0), ("i18n::plural(", true, 1)];
    const JS_CALLS: &[(&str, bool, usize)] = &[("xbT(", false, 0), ("xbT.nodes(", false, 0), ("xbT.plural(", true, 1)];

    #[test]
    fn every_call_passes_exactly_the_places_its_english_text_has() {
        // Texts read whole by `i18n::t` on purpose, places and all.
        const READ_WHOLE: &[&str] = &[
            // `page_tools::notice_parts` cuts it at `{site}` to set the site in bold.
            "fullscreen.page",
        ];
        // Calls whose key is not written in the call, as (source, argument).
        // Each is a `site_info` key: a constant (`CONN_*`, `SAID_*`, also read
        // by the self-test) or a permission's `Kind.name`, all under
        // `site.conn.`, `site.said.` or `site.perm.`. `i18n::t` fills nothing,
        // so their texts must have no places (checked below);
        // `site_info::every_text_has_its_key` checks that each is a key.
        const KEY_ELSEWHERE: &[(&str, &str)] = &[
            ("src/site_info.rs", "CONN_CRASHED"),
            ("src/site_info.rs", "CONN_HUNG"),
            ("src/site_info.rs", "CONN_SECURE"),
            ("src/site_info.rs", "CONN_INSECURE"),
            ("src/site_info.rs", "CONN_CERT"),
            ("src/site_info.rs", "SAID_LIST_FAILED"),
            ("src/site_info.rs", "SAID_SAVED"),
            ("src/site_info.rs", "SAID_SAVE_FAILED"),
            ("src/site_info.rs", "SAID_CLEARING"),
            ("src/site_info.rs", "if ok { SAID_CLEARED } else { SAID_CLEAR_FAILED }"),
            // The name of each permission row.
            ("src/site_info.rs", "k.name"),
            // The same names in the settings tab's list of sites.
            ("src/site_list.rs", "p.name"),
            // `every_text_has_its_key` itself, over all of the above.
            ("src/site_info.rs", "key"),
            ("src/selftest.rs", "crate::site_info::SAID_SAVED"),
            ("src/selftest.rs", "crate::site_info::SAID_CLEARED"),
        ];
        const KEY_ELSEWHERE_UNDER: &[&str] = &["site.conn.", "site.said.", "site.perm."];
        let en = table(Language::DEFAULT);
        let mut bad = Vec::new();
        let mut checked = 0;
        let mut elsewhere_seen = BTreeSet::new();
        for (name, text) in &sources() {
            let name = name.replace('\\', "/");
            let (calls, js) = if name.ends_with(".rs") {
                (RUST_CALLS, false)
            } else if name.ends_with(".js") {
                (JS_CALLS, true)
            } else {
                continue;
            };
            for &(call, count, vars) in calls {
                for site in call_sites(text, call, js) {
                    let (key, rest) = match site {
                        Ok(site) => site,
                        Err(arg) if call == "i18n::t(" && KEY_ELSEWHERE.contains(&(name.as_str(), arg)) => {
                            elsewhere_seen.insert((name.clone(), arg.to_string()));
                            continue;
                        }
                        Err(arg) => {
                            bad.push(format!(
                                "{name}: {call}{arg}): the key is not written in the call, so not checked"
                            ));
                            continue;
                        }
                    };
                    if call == "i18n::t(" && READ_WHOLE.contains(&key) {
                        continue;
                    }
                    let Some(given) = passed(rest, vars, js) else {
                        bad.push(format!("{name}: {key}: places not written out, so not checked"));
                        continue;
                    };
                    checked += 1;
                    if let Some(wrong) = place_mismatch(en, key, count, &given) {
                        bad.push(format!("{name}: {wrong}"));
                    }
                }
            }
        }
        for &(name, arg) in KEY_ELSEWHERE {
            if !elsewhere_seen.contains(&(name.to_string(), arg.to_string())) {
                bad.push(format!("{name}: i18n::t({arg}) is listed in KEY_ELSEWHERE but no longer called"));
            }
        }
        for (key, text) in en {
            if KEY_ELSEWHERE_UNDER.iter().any(|p| key.starts_with(p)) && !places(text).is_empty() {
                bad.push(format!("{key}: has places, but its calls (KEY_ELSEWHERE) cannot pass them"));
            }
        }
        assert_eq!(bad, Vec::<String>::new());
        assert!(checked > 100, "only {checked} calls found: the call patterns no longer match the sources");

        // Finding the calls: a key wrapped onto the next line, and one that
        // is not written in the call.
        let sites = |text| call_sites(text, "i18n::tf(", false);
        assert_eq!(
            sites("i18n::tf(\n    \"a.b\",\n    &[(\"x\", &y)],\n)"),
            [Ok(("a.b", ",\n    &[(\"x\", &y)],\n)"))]
        );
        assert_eq!(sites("i18n::tf(KEY, &[])"), [Err("KEY")]);
        assert_eq!(sites("i18n::tf(if a { B } else { C }, &[])"), [Err("if a { B } else { C }")]);
        // The reading itself.
        let names = |rest: &str, vars, js| passed(rest, vars, js).map(|s| s.into_iter().collect::<Vec<_>>());
        assert_eq!(
            names(r#", &[("list", &list), ("n", &f(a, b))]);"#, 0, false),
            Some(vec!["list".into(), "n".into()])
        );
        assert_eq!(names(r#", n as u64, &[("list", &list)])"#, 1, false), Some(vec!["list".into()]));
        assert_eq!(
            names(r#", &[("c", &'x'.to_string()), ("d", &v::<'a>())])"#, 0, false).unwrap().len(),
            2,
            "Rust ticks"
        );
        assert_eq!(
            names(r#", { name: name || url, version, "x-y": f(a, { b: 1 }) }); z(1, 2)"#, 0, true).unwrap().len(),
            3
        );
        assert_eq!(names(r#", { a: ")", b: '}', c: `]` })"#, 0, true).unwrap().len(), 3, "brackets in strings");
        assert_eq!(names(r#", n)"#, 1, true), Some(vec![]), "a count with no places");
        assert_eq!(names(r#");"#, 0, true), Some(vec![]));
        assert_eq!(names(r#", vars)"#, 0, true), None);
        assert_eq!(names(r#", { ...vars })"#, 0, true), None);
        // And the comparison: a place renamed, one too many, `n` of a count.
        let en = table_of(&[("a", "{reason}"), ("c.one", "one more"), ("c.other", "{n} more {x}")]);
        let set = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        assert_eq!(place_mismatch(&en, "a", false, &set(&["reason"])), None);
        assert!(place_mismatch(&en, "a", false, &set(&["detail"])).is_some());
        assert!(place_mismatch(&en, "a", false, &set(&["reason", "x"])).is_some());
        assert!(place_mismatch(&en, "a", false, &set(&[])).is_some());
        assert!(place_mismatch(&en, "c", true, &set(&["x"])).is_some(), "x not in the .one form");
        let en = table_of(&[("c.one", "one more {x}"), ("c.other", "{n} more {x}")]);
        assert_eq!(place_mismatch(&en, "c", true, &set(&["x"])), None);
        let missing = std::panic::catch_unwind(|| place_mismatch(&en, "nope", false, &set(&[])));
        assert!(missing.is_err(), "a key English lacks is not a match");
    }

    /// The keys a source asks for: (one text each, the base of a count).
    fn asked(name: &str, text: &str) -> (Vec<String>, Vec<String>) {
        if name.ends_with(".rs") {
            (called(text, &["i18n::t(", "i18n::tf("], false), called(text, &["i18n::plural("], false))
        } else if name.ends_with(".js") {
            (called(text, &["xbT(", "xbT.nodes("], true), called(text, &["xbT.plural("], true))
        } else {
            // A page: `{{key}}`.
            let keys = text.split("{{").skip(1).filter_map(|part| part.split_once("}}").map(|(k, _)| k.to_string()));
            (keys.collect(), Vec::new())
        }
    }

    #[test]
    fn every_key_the_sources_use_is_in_english_and_every_english_key_is_used() {
        let en = table(Language::DEFAULT);
        let sources = sources();
        let mut used = BTreeSet::new();
        let mut counted = BTreeSet::new();
        let mut missing = Vec::new();
        for (name, text) in &sources {
            let (plain, bases) = asked(name, text);
            for key in plain {
                if !en.contains_key(&key) {
                    missing.push(format!("{name}: {key}"));
                }
                used.insert(key);
            }
            for base in bases {
                for form in ["one", "other"] {
                    let key = format!("{base}.{form}");
                    if !en.contains_key(&key) {
                        missing.push(format!("{name}: {key}"));
                    }
                    used.insert(key);
                }
                counted.insert(base);
            }
        }
        assert_eq!(missing, Vec::<String>::new(), "keys the sources ask for and English lacks");

        // A key is used when a source asks for it by a call above, or names it
        // as a quoted word in a table of keys (`"site.said.saved"`).
        let all: String = sources.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(
            "
",
        );
        let named = |key: &str| all.contains(&format!("\"{key}\""));
        let mut unused: Vec<&String> = en.keys().filter(|key| !used.contains(*key) && !named(key)).collect();
        unused.sort();
        assert_eq!(unused, Vec::<&String>::new(), "English texts no source uses");

        // Both forms of a count exist, and `.one`/`.other` is only ever a count.
        for key in en.keys() {
            if let Some(base) = key.strip_suffix(".one").or_else(|| key.strip_suffix(".other")) {
                assert!(counted.contains(base) || named(base), "{key} is a form of a count nobody asks for");
                assert!(
                    en.contains_key(&format!("{base}.one")) && en.contains_key(&format!("{base}.other")),
                    "{base} needs both forms"
                );
            }
        }
    }

    // ---- Turkish, and any language added after it ----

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
        // Texts a translation may keep as they are: names, a version, a number
        // word that is the same in both, a template of nothing but its places, and
        // each language's own name.
        const SAME: &[&str] = &[
            "settings.language.en",
            "settings.language.tr",
            "settings.corners.normal",
            "settings.density.normal",
            "settings.wallpaper.neon",
            "settings.version",
            "extensions.switch",
            "downloads.action",
            "downloads.size.b",
            "downloads.size.kb",
            "downloads.size.mb",
            "downloads.size.gb",
            // Key names as keyboards print them, in both languages.
            "common.tip-keys",
            "keys.ctrl",
            "keys.alt",
            "keys.shift",
            "keys.tab",
            "keys.enter",
            "keys.backspace",
            "keys.page-up",
            "keys.page-down",
            "keys.end",
            "keys.home",
            "keys.insert",
            "keys.delete",
            "keys.numpad",
        ];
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
    fn each_language_is_named_in_itself_in_every_table() {
        for &lang in Language::ALL {
            assert_eq!(text_in(lang, "settings.language.en"), Some("English"), "{lang:?}");
            assert_eq!(text_in(lang, "settings.language.tr"), Some("Türkçe"), "{lang:?}");
        }
    }

    #[test]
    fn a_table_says_which_language_and_date_format_it_is() {
        assert_eq!(text_in(Language::English, "meta.lang"), Some("en"));
        assert_eq!(text_in(Language::Turkish, "meta.lang"), Some("tr"));
        assert_eq!(text_in(Language::English, "meta.date-locale"), Some("en-GB"));
        assert_eq!(text_in(Language::Turkish, "meta.date-locale"), Some("tr-TR"));
    }

    #[test]
    fn a_language_is_where_all_says_it_is() {
        // `current` finds the language in use by the index `set_current` stored;
        // that also means no two languages share an index.
        for &l in Language::ALL {
            assert_eq!(Language::ALL[usize::from(l.index())], l);
        }
    }

    #[test]
    fn windows_language_ids_pick_a_table_by_primary_language() {
        assert_eq!(Language::from_windows(0x041F), Language::Turkish, "tr-TR");
        assert_eq!(Language::from_windows(0x001F), Language::Turkish, "neutral Turkish");
        assert_eq!(Language::from_windows(0x0409), Language::English, "en-US");
        assert_eq!(Language::from_windows(0x0809), Language::English, "en-GB");
        assert_eq!(Language::from_windows(0x0407), Language::English, "de-DE has no table");
        assert_eq!(Language::from_windows(0x042C), Language::English, "Azerbaijani is not Turkish");
        assert_eq!(Language::from_windows(0x0442), Language::English, "Turkmen is not Turkish");
        assert_eq!(Language::from_windows(0), Language::English);
        assert_eq!(Language::from_windows(u16::MAX), Language::English);
    }

    #[test]
    fn the_language_in_use_changes_every_lookup() {
        assert_eq!(current(), Language::English);
        assert_eq!(t("strip.new-tab"), "New tab");
        set_current(Language::Turkish);
        assert_eq!(current(), Language::Turkish);
        assert_eq!(t("strip.new-tab"), "Yeni sekme");
        assert_eq!(tf("strip.zoom", &[("zoom", "150")]), "Yakınlaştırmayı sıfırla (%150)");
        assert_eq!(render_page(r#"<b title="{{strip.back}}">{{common.cancel}}</b>"#), r#"<b title="Geri">İptal</b>"#);
        assert!(script().contains("\"common.cancel\":\"İptal\""));
        set_current(Language::English);
        assert_eq!(t("strip.new-tab"), "New tab");
    }

    #[test]
    fn turkish_counts_use_one_form_after_a_number() {
        set_current(Language::Turkish);
        assert_eq!(plural("bookmarks.count", 1, &[]), "1 yer imi");
        assert_eq!(plural("bookmarks.count", 3, &[]), "3 yer imi");
        assert_eq!(plural("extensions.note.found", 1, &[]), "1 güncelleme bulundu; tek tek yükleniyor.");
        assert_eq!(plural("perm.list-and-more", 2, &[("list", "a.com")]), "a.com ve 2 site daha");
        for base in ["bookmarks.count", "extensions.note.found", "perm.list-and-more", "perm.list-and-more-other"] {
            assert_eq!(
                text_in(Language::Turkish, &format!("{base}.one")),
                text_in(Language::Turkish, &format!("{base}.other")),
                "{base}"
            );
        }
    }

    #[test]
    fn the_fullscreen_notice_still_starts_with_the_site() {
        // `page_tools::notice_parts` sets the site in bold only then.
        for &lang in Language::ALL {
            let text = text_in(lang, "fullscreen.page").unwrap();
            assert!(text.starts_with("{site}"), "{lang:?}: {text}");
        }
    }

    #[test]
    fn no_page_or_style_changes_the_case_of_a_text() {
        // Turkish has a dotted and a dotless i, and JavaScript's case changes
        // and CSS's `text-transform` know nothing of it: "i".toUpperCase() is
        // "I" (Turkish wants "İ"), "I".toLowerCase() is "i" (it wants "ı"). So
        // nothing changes the case of what a table says. What is left reads
        // a key or a host name, never a text.
        const WORDS: &[&str] = &[
            "text-transform",
            "uppercase",
            "lowercase",
            "capitalize",
            "small-caps",
            "toUpperCase",
            "toLowerCase",
            "toLocaleUpperCase",
            "toLocaleLowerCase",
        ];
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut paths = Vec::new();
        for ext in ["js", "html", "css"] {
            files_under(&root.join("ui"), ext, &mut paths);
        }
        paths.push(root.join("src/newtab.rs"));
        paths.push(root.join("src/error_page.rs"));
        let mut found = Vec::new();
        for path in paths {
            let name = path.strip_prefix(root).unwrap_or(&path).display().to_string().replace('\\', "/");
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
            let text = if name.ends_with(".css") { text } else { without_comments(&name, &text) };
            for word in WORDS {
                if text.contains(word) {
                    found.push(format!("{name}: {word}"));
                }
            }
        }
        found.sort();
        assert_eq!(
            found,
            [
                // The key of a keyboard event, compared with "f" and "p".
                "ui/js/core.js: toLowerCase",
                "ui/js/menu.js: toLowerCase",
                // The first letter of a site's host name on a tile of the new tab page.
                "src/newtab.rs: toUpperCase",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>(),
        );
    }
}
