//! What the address bar searches with: the chosen engine, the engine the user
//! added (`CustomEngine`), and the keywords that pick one for a single search
//! (`@g rust`). Pure logic, no platform code.

use std::sync::{PoisonError, RwLock};

use serde::{Deserialize, Serialize};

use crate::settings::Engine;

/// Longest name of an added engine (characters).
pub const MAX_NAME: usize = 32;

/// Longest search address of an added engine (characters).
pub const MAX_TEMPLATE: usize = 2048;

/// Where an added engine's address takes the words searched for.
const PLACE: &str = "%s";

/// A first word that sends the words after it to one engine, once. Every one
/// begins with `@`: single letters and short words begin ordinary searches
/// ("b vitamini", "d vitamini", "g noktası"), which must stay ordinary.
const KEYWORDS: &[(&str, Engine)] = &[
    ("@g", Engine::Google),
    ("@google", Engine::Google),
    ("@b", Engine::Bing),
    ("@bing", Engine::Bing),
    ("@d", Engine::DuckDuckGo),
    ("@ddg", Engine::DuckDuckGo),
    ("@duckduckgo", Engine::DuckDuckGo),
    ("@c", Engine::Custom),
    ("@custom", Engine::Custom),
];

/// Which half of an added engine was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    Name,
    Address,
}

/// A search engine the user added: a name, and an https address with one `%s`
/// in its path or query. `new` is the only way to make one (reading
/// `settings.json` goes through it too), so whoever holds one may use it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Unchecked")]
pub struct CustomEngine {
    name: String,
    url: String,
}

/// An added engine as a file holds it.
#[derive(Deserialize)]
struct Unchecked {
    name: String,
    url: String,
}

impl TryFrom<Unchecked> for CustomEngine {
    type Error = &'static str;

    fn try_from(raw: Unchecked) -> Result<Self, Self::Error> {
        Self::new(&raw.name, &raw.url).map_err(|_| "not a usable search engine")
    }
}

impl CustomEngine {
    pub fn new(name: &str, url: &str) -> Result<Self, Invalid> {
        let (name, url) = (name.trim(), url.trim());
        if name.chars().count() > MAX_NAME
            || name.chars().any(unprintable)
            // (An empty name too.)
            || name.chars().all(crate::tabs::is_unseen)
        {
            return Err(Invalid::Name);
        }
        if !valid_template(url) {
            return Err(Invalid::Address);
        }
        Ok(Self { name: name.to_string(), url: url.to_string() })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The search address, `%s` and all.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The address that searches for `query`. Every byte of it that could end
    /// a path segment or a query value is percent-encoded, a space too. (A
    /// query of `.` or `..` put in the path is still a dot segment: the same
    /// host, another path.)
    fn fill(&self, query: &str) -> String {
        // (`new` saw to it that the place is there.)
        let (before, after) = self.url.split_once(PLACE).unwrap_or((&self.url, ""));
        let mut out = before.to_string();
        crate::url::encode_into(&mut out, query, "%20");
        out.push_str(after);
        out
    }
}

/// A character no name or address holds: it cannot be seen, or it changes
/// the order the others are shown in.
fn unprintable(c: char) -> bool {
    c.is_control()
        || crate::extensions::is_bidi_control(c)
        || matches!(c, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}')
}

/// An https address of a real host, without a name or password in it, with
/// one `%s` after the host and before any `#`. The host is ASCII (an
/// international name in its `xn--` form): a browser reads fullwidth and
/// other look-alike letters as plain ones, so they could name a host that the
/// checks here did not see.
fn valid_template(url: &str) -> bool {
    // (A browser reads `\` as `/`, which would move where the host ends.)
    if url.chars().count() > MAX_TEMPLATE || url.chars().any(|c| unprintable(c) || c.is_whitespace() || c == '\\') {
        return false;
    }
    let Some((scheme, rest)) = url.split_once("://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let Some(after_host) = rest.get(authority.len()..) else { return false };
    let Some((before_place, after_place)) = after_host.split_once(PLACE) else { return false };
    scheme.eq_ignore_ascii_case("https")
        // Neither `user@host` nor a `%` in the host passes.
        && authority.is_ascii()
        && crate::url::is_host(authority)
        && !before_place.contains('#')
        // `%%s` would leave a stray `%` in front of the words.
        && !before_place.ends_with('%')
        && !after_place.contains(PLACE)
        && !crate::ui::is_ui_url(url)
}

/// `word` is `keyword` (lower case ASCII) in any letter case. Caps Lock on a
/// Turkish layout types `İ` for `i`.
fn is_keyword(word: &str, keyword: &str) -> bool {
    word.chars().map(|c| if c == 'İ' { 'i' } else { c.to_ascii_lowercase() }).eq(keyword.chars())
}

/// The engines the address bar may search with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    /// The one free text goes to.
    pub engine: Engine,
    /// The one the user added, if any.
    pub custom: Option<CustomEngine>,
}

impl Search {
    /// The engine and words of a keyword search: a keyword in any letter
    /// case (Turkish `İ` included), white space, and at least one more word. `None` for any other
    /// text, a keyword alone and `@c` with no engine added included.
    pub fn keyword<'a>(&self, input: &'a str) -> Option<(Engine, &'a str)> {
        let (word, words) = input.split_once(char::is_whitespace)?;
        let &(_, engine) = KEYWORDS.iter().find(|(keyword, _)| is_keyword(word, keyword))?;
        let words = words.trim();
        let added = engine != Engine::Custom || self.custom.is_some();
        (added && !words.is_empty()).then_some((engine, words))
    }

    /// The address that searches `engine` for `query`.
    pub fn url_on(&self, engine: Engine, query: &str) -> String {
        match (engine.search_url(), &self.custom) {
            (Some(base), _) => crate::url::search_url_on(base, query),
            (None, Some(custom)) => custom.fill(query),
            // The added engine is chosen and there is none (`Settings` does
            // not keep that): the default one.
            (None, None) => crate::url::search_url_on(crate::url::SEARCH_URL, query),
        }
    }

    /// The address that searches the chosen engine for `query`.
    pub fn url(&self, query: &str) -> String {
        self.url_on(self.engine, query)
    }

    /// The chosen engine's address as the new tab page's box takes it: up to
    /// the query, or with `%s` where the query goes.
    pub fn box_address(&self) -> &str {
        match (self.engine.search_url(), &self.custom) {
            (Some(base), _) => base,
            (None, Some(custom)) => custom.url(),
            (None, None) => crate::url::SEARCH_URL,
        }
    }
}

/// What is searched with right now: the settings publish it (`set`), the
/// address bar and the pages read it.
static CURRENT: RwLock<Search> = RwLock::new(Search { engine: Engine::DuckDuckGo, custom: None });

pub fn set(search: Search) {
    // (The value is replaced whole, so a poisoned lock holds nothing torn.)
    *CURRENT.write().unwrap_or_else(PoisonError::into_inner) = search;
}

pub fn current() -> Search {
    CURRENT.read().unwrap_or_else(PoisonError::into_inner).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn added(url: &str) -> CustomEngine {
        CustomEngine::new("Wiki", url).unwrap()
    }

    fn search(custom: Option<&str>) -> Search {
        Search { engine: Engine::DuckDuckGo, custom: custom.map(added) }
    }

    #[test]
    fn a_keyword_and_words_search_that_engine() {
        let s = search(None);
        for (input, engine) in [
            ("@g rust", Engine::Google),
            ("@google rust", Engine::Google),
            ("@G rust", Engine::Google),
            ("@b rust", Engine::Bing),
            ("@Bing rust", Engine::Bing),
            ("@BING rust", Engine::Bing),
            // Caps Lock on a Turkish layout.
            ("@BİNG rust", Engine::Bing),
            ("@d rust", Engine::DuckDuckGo),
            ("@ddg rust", Engine::DuckDuckGo),
            ("@duckduckgo rust", Engine::DuckDuckGo),
        ] {
            assert_eq!(s.keyword(input), Some((engine, "rust")), "{input}");
        }
        assert_eq!(s.keyword("@g   two  words "), Some((Engine::Google, "two  words")));
        assert_eq!(search(Some("https://a.test/%s")).keyword("@c x"), Some((Engine::Custom, "x")));
        assert_eq!(search(Some("https://a.test/%s")).keyword("@custom x"), Some((Engine::Custom, "x")));
    }

    #[test]
    fn other_text_is_no_keyword_search() {
        let s = search(None);
        for input in [
            "g rust",
            "b vitamini",
            "d vitamini",
            "g noktası",
            "@g",
            "@g ",
            "@gmail nedir",
            "@googlex rust",
            "@gg rust",
            "@@g rust",
            "x @g rust",
            "@grust",
            "@ g rust",
            "@bıng rust",
            "",
            // No engine added.
            "@c rust",
            "@custom rust",
        ] {
            assert_eq!(s.keyword(input), None, "{input:?}");
        }
    }

    #[test]
    fn a_keyword_search_opens_that_engines_address() {
        let s = search(Some("https://a.test/find?q=%s&hl=tr"));
        let url = |input: &str| {
            let (engine, words) = s.keyword(input).unwrap();
            s.url_on(engine, words)
        };
        assert_eq!(url("@g a b"), "https://www.google.com/search?q=a+b");
        assert_eq!(url("@b a b"), "https://www.bing.com/search?q=a+b");
        assert_eq!(url("@d a b"), "https://duckduckgo.com/?q=a+b");
        assert_eq!(url("@c a b"), "https://a.test/find?q=a%20b&hl=tr");
    }

    #[test]
    fn the_added_engine_takes_the_words_encoded() {
        let s = search(Some("https://a.test/s/%s/x?lang=%20"));
        // Nothing typed reaches the host, another part of the address, or
        // another parameter.
        assert_eq!(
            s.url_on(Engine::Custom, "/@evil.test?a=1&b#c %s ş+"),
            "https://a.test/s/%2F%40evil.test%3Fa%3D1%26b%23c%20%25s%20%C5%9F%2B/x?lang=%20"
        );
        assert_eq!(s.url_on(Engine::Custom, ""), "https://a.test/s//x?lang=%20");
        let chosen = Search { engine: Engine::Custom, ..s };
        assert_eq!(chosen.url("x"), "https://a.test/s/x/x?lang=%20");
        assert_eq!(chosen.box_address(), "https://a.test/s/%s/x?lang=%20");
    }

    #[test]
    fn without_an_added_engine_that_choice_searches_the_default() {
        let none = Search { engine: Engine::Custom, custom: None };
        assert_eq!(none.url("a"), "https://duckduckgo.com/?q=a");
        assert_eq!(none.box_address(), crate::url::SEARCH_URL);
    }

    #[test]
    fn usable_addresses() {
        for url in [
            "https://example.com/search?q=%s",
            "HTTPS://Example.com/%s",
            "https://example.com/?q=%s#top",
            "https://example.com?q=%s",
            "https://example.com:8443/a/%s",
            "https://localhost:8080/search?q=%s",
            "https://127.0.0.1/?q=%s",
            "https://[2001:db8::1]/?q=%s",
            "https://xn--trke-1oa0e.com/ara?q=%s",
            "https://example.com/türkçe?q=%s",
            "  https://example.com/?q=%s  ",
        ] {
            assert!(CustomEngine::new("x", url).is_ok(), "{url}");
        }
        assert_eq!(added("  https://a.test/%s  ").url(), "https://a.test/%s");
        assert_eq!(CustomEngine::new("  Wiki  ", "https://a.test/%s").unwrap().name(), "Wiki");
    }

    #[test]
    fn refused_addresses() {
        let long = format!("https://a.test/%s{}", "a".repeat(MAX_TEMPLATE));
        for url in [
            "",
            "%s",
            "https://%s",
            "https://%s.example.com/",
            "https://example.com%s",
            "https://%73.example/?q=%s",
            "https://example.com/?q=",
            "https://example.com/?q=%S",
            "https://example.com/?q=%s&r=%s",
            "https://example.com/#%s",
            "https://example.com/a#b?q=%s",
            "http://example.com/?q=%s",
            "ftp://example.com/%s",
            "file:///C:/%s",
            "javascript:alert('%s')",
            "data:text/html,%s",
            "//example.com/%s",
            "example.com/?q=%s",
            "https:/example.com/?q=%s",
            "https:///%s",
            "https://?q=%s",
            "https://user@example.com/?q=%s",
            "https://user:pass@example.com/?q=%s",
            "https://example.com\\@evil.test/?q=%s",
            "https://example.com:99999/?q=%s",
            "https://example.com:/?q=%s",
            "https://word/?q=%s",
            "https://xb.ui/?q=%s",
            "https://XB.UI/settings.html?q=%s",
            // Hosts a browser would read as other than they are written.
            "https://ｘｂ.ui/?q=%s",
            "https://xb。ui/?q=%s",
            "https://türkçe.com/ara?q=%s",
            "https://example.com/?q=%%s",
            "https://example.com/%%s",
            "https://example.com/?q=%s two",
            "https://example.com/?q=%s\u{0}",
            "https://exam\tple.com/?q=%s",
            "https://example.com/\u{202E}?q=%s",
            long.as_str(),
        ] {
            assert_eq!(CustomEngine::new("x", url), Err(Invalid::Address), "{url:?}");
        }
    }

    #[test]
    fn names_are_short_and_printable() {
        let url = "https://a.test/%s";
        assert!(CustomEngine::new(&"ş".repeat(MAX_NAME), url).is_ok());
        for name in [
            "",
            "   ",
            "a\nb",
            "a\u{0}",
            "a\u{202E}b",
            "a\u{061C}b",
            "a\u{200B}b",
            "a\u{200C}b",
            "a\u{200D}b",
            "a\u{2060}b",
            "a\u{FEFF}b",
            // Nothing to see.
            "\u{AD}",
            "\u{3164} \u{2800}",
            &"a".repeat(MAX_NAME + 1),
            &"a".repeat(100_000),
        ] {
            assert_eq!(CustomEngine::new(name, url), Err(Invalid::Name), "{name:?}");
        }
    }

    #[test]
    fn a_file_is_checked_as_the_form_is() {
        let read = |json: &str| serde_json::from_str::<CustomEngine>(json);
        assert_eq!(read(r#"{"name":"Wiki","url":"https://a.test/%s"}"#).unwrap(), added("https://a.test/%s"));
        for bad in [
            r#"{"name":"Wiki","url":"http://a.test/%s"}"#,
            r#"{"name":"","url":"https://a.test/%s"}"#,
            r#"{"name":"Wiki"}"#,
            r#"{"name":1,"url":"https://a.test/%s"}"#,
            r#""https://a.test/%s""#,
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
