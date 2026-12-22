//! What the extractor found (`extract.js`), checked: the closed set of blocks
//! the reader page draws. The input is the page's DOM as the extractor saw it,
//! so nothing in it is trusted: an unknown block or a wrong shape rejects the
//! whole answer, text is cut to the limits, and only `http`/`https` links
//! outside Taser's own host stay links.

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};

/// Most bytes of an answer that is parsed at all.
pub const MAX_ANSWER: usize = 4 * 1024 * 1024;
const MAX_BLOCKS: usize = 2_000;
const MAX_SPANS: usize = 20_000;
const MAX_CHARS: usize = 300_000;
/// Quotes and lists within quotes and lists.
const MAX_DEPTH: usize = 6;
pub const MAX_LINKS: usize = 1_000;
const MAX_LINK: usize = 2_048;
const MAX_TITLE: usize = 300;
const MAX_BYLINE: usize = 200;
const MAX_LANG: usize = 35;

/// A block of the article. `S` is a run of text: as found, or checked.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "t", bound(deserialize = "S: Deserialize<'de>", serialize = "S: Serialize"))]
pub enum Block<S> {
    #[serde(rename = "h")]
    Heading { level: u8, spans: Vec<S> },
    #[serde(rename = "p")]
    Paragraph { spans: Vec<S> },
    #[serde(rename = "quote")]
    Quote { blocks: Vec<Block<S>> },
    #[serde(rename = "list")]
    List { ordered: bool, items: Vec<Vec<Block<S>>> },
    #[serde(rename = "code")]
    Code { text: String },
}

/// A checked run of text.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Span {
    pub text: String,
    pub em: bool,
    pub strong: bool,
    pub code: bool,
    /// Its place in `Article::links`.
    pub link: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Dir {
    Ltr,
    Rtl,
}

/// An article as the reader page is given it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Article {
    pub title: String,
    pub byline: String,
    pub lang: String,
    pub dir: Dir,
    pub blocks: Vec<Block<Span>>,
    pub links: Vec<String>,
    /// Something was left out over a limit.
    pub cut: bool,
}

/// DevTools' answer to `Runtime.evaluate`.
#[derive(Deserialize)]
struct Answer {
    result: Remote,
    #[serde(rename = "exceptionDetails")]
    exception: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct Remote {
    #[serde(default)]
    value: Option<Found>,
}

#[derive(Deserialize)]
struct Found {
    title: String,
    byline: String,
    lang: String,
    dir: String,
    blocks: Vec<Block<FoundSpan>>,
    cut: bool,
}

#[derive(Deserialize)]
struct FoundSpan {
    text: String,
    #[serde(default)]
    em: bool,
    #[serde(default)]
    strong: bool,
    #[serde(default)]
    code: bool,
    #[serde(default)]
    href: Option<String>,
}

impl Article {
    /// The article in the DevTools answer `json`, if there is one: None for a
    /// page without an article, a script that threw, and anything that is not
    /// the expected shape.
    pub fn from_answer(json: &str) -> Option<Self> {
        if json.len() > MAX_ANSWER {
            return None;
        }
        // serde_json's recursion limit bounds the nesting parsed.
        let answer: Answer = serde_json::from_str(json).ok()?;
        if answer.exception.is_some() {
            return None;
        }
        let found = answer.result.value?;
        let mut check =
            Check { blocks: MAX_BLOCKS, spans: MAX_SPANS, chars: MAX_CHARS, links: Vec::new(), cut: found.cut };
        let blocks = check.blocks(found.blocks, 0);
        if blocks.is_empty() {
            return None;
        }
        let lang_ok =
            found.lang.len() <= MAX_LANG && found.lang.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        Some(Self {
            title: one_line(&found.title, MAX_TITLE),
            byline: one_line(&found.byline, MAX_BYLINE),
            lang: if lang_ok { found.lang } else { String::new() },
            dir: if found.dir == "rtl" { Dir::Rtl } else { Dir::Ltr },
            blocks,
            links: check.links,
            cut: check.cut,
        })
    }

    /// The address of link `n`.
    pub fn link(&self, n: usize) -> Option<&str> {
        self.links.get(n).map(String::as_str)
    }
}

/// `text` without control characters, at most `max` characters.
fn one_line(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_string()
}

/// Whether a link of the page's may be one in the reader.
fn may_link(url: &str) -> bool {
    url.len() <= MAX_LINK
        && crate::url::is_web_url(url)
        && !url.chars().any(|c| c == ' ' || c.is_control())
        && crate::url::host_of(url).is_some_and(|h| !h.is_empty())
        && !crate::ui::is_ui_url(url)
}

/// What is left of the limits.
struct Check {
    blocks: usize,
    spans: usize,
    chars: usize,
    links: Vec<String>,
    cut: bool,
}

impl Check {
    fn blocks(&mut self, found: Vec<Block<FoundSpan>>, depth: usize) -> Vec<Block<Span>> {
        let mut out = Vec::new();
        for block in found {
            if self.blocks == 0 || self.chars == 0 {
                self.cut = true;
                break;
            }
            self.blocks -= 1;
            match block {
                Block::Heading { level, spans } => {
                    let spans = self.spans(spans);
                    if !spans.is_empty() {
                        out.push(Block::Heading { level: level.clamp(2, 6), spans });
                    }
                }
                Block::Paragraph { spans } => {
                    let spans = self.spans(spans);
                    if !spans.is_empty() {
                        out.push(Block::Paragraph { spans });
                    }
                }
                Block::Quote { .. } | Block::List { .. } if depth >= MAX_DEPTH => self.cut = true,
                Block::Quote { blocks } => {
                    let blocks = self.blocks(blocks, depth + 1);
                    if !blocks.is_empty() {
                        out.push(Block::Quote { blocks });
                    }
                }
                Block::List { ordered, items } => {
                    let items: Vec<_> = items
                        .into_iter()
                        .map(|item| self.blocks(item, depth + 1))
                        .filter(|item| !item.is_empty())
                        .collect();
                    if !items.is_empty() {
                        out.push(Block::List { ordered, items });
                    }
                }
                Block::Code { text } => {
                    let text = self.text(&text, true);
                    if !text.trim().is_empty() {
                        out.push(Block::Code { text });
                    }
                }
            }
        }
        out
    }

    /// The runs that are left; none if together they are only spaces.
    fn spans(&mut self, found: Vec<FoundSpan>) -> Vec<Span> {
        let mut out = Vec::new();
        for s in found {
            if self.spans == 0 {
                self.cut = true;
                break;
            }
            self.spans -= 1;
            let text = self.text(&s.text, false);
            if !text.is_empty() {
                let link = s.href.and_then(|url| self.link(url));
                out.push(Span { text, em: s.em, strong: s.strong, code: s.code, link });
            }
        }
        if out.iter().all(|s| s.text.trim().is_empty()) {
            out.clear();
        }
        out
    }

    /// `text` without control characters (`code` keeps its line breaks and
    /// tabs), cut to what is left of the character limit.
    fn text(&mut self, text: &str, code: bool) -> String {
        let mut out = String::new();
        for c in text.chars() {
            let c = match c {
                '\n' | '\t' if code => c,
                '\n' | '\t' | '\r' => ' ',
                c if c.is_control() => continue,
                c => c,
            };
            if self.chars == 0 {
                self.cut = true;
                break;
            }
            self.chars -= 1;
            out.push(c);
        }
        out
    }

    fn link(&mut self, url: String) -> Option<usize> {
        if !may_link(&url) {
            return None;
        }
        if let Some(i) = self.links.iter().position(|l| *l == url) {
            return Some(i);
        }
        if self.links.len() >= MAX_LINKS {
            self.cut = true;
            return None;
        }
        self.links.push(url);
        Some(self.links.len() - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn answer(blocks: Value) -> String {
        json!({ "result": { "type": "object", "value": {
            "title": "T", "byline": "B", "lang": "tr-TR", "dir": "ltr", "cut": false, "blocks": blocks
        } } })
        .to_string()
    }

    fn parse(blocks: Value) -> Option<Article> {
        Article::from_answer(&answer(blocks))
    }

    fn p(text: &str) -> Value {
        json!({ "t": "p", "spans": [{ "text": text }] })
    }

    fn text_of(block: &Block<Span>) -> String {
        match block {
            Block::Heading { spans, .. } | Block::Paragraph { spans } => {
                spans.iter().map(|s| s.text.as_str()).collect()
            }
            Block::Code { text } => text.clone(),
            Block::Quote { blocks } => blocks.iter().map(text_of).collect(),
            Block::List { items, .. } => items.iter().flatten().map(text_of).collect(),
        }
    }

    #[test]
    fn keeps_the_known_blocks() {
        let a = parse(json!([
            { "t": "h", "level": 9, "spans": [{ "text": "Head", "strong": true }] },
            p("Para"),
            { "t": "quote", "blocks": [p("Said")] },
            { "t": "list", "ordered": true, "items": [[p("one")], []] },
            { "t": "code", "text": "a\n\tb\u{0}" },
        ]))
        .expect("an article");
        assert_eq!(a.blocks.len(), 5);
        assert!(matches!(a.blocks[0], Block::Heading { level: 6, .. }), "the level is held to 2..=6");
        assert!(matches!(&a.blocks[3], Block::List { ordered: true, items } if items.len() == 1));
        assert_eq!(text_of(&a.blocks[4]), "a\n\tb");
        assert_eq!((a.title.as_str(), a.byline.as_str(), a.lang.as_str(), a.dir), ("T", "B", "tr-TR", Dir::Ltr));
        assert!(!a.cut);
        let sent: Value = serde_json::to_value(&a).expect("serialized");
        assert_eq!(sent["blocks"][0]["t"], "h");
        assert_eq!(
            sent["blocks"][1],
            json!({ "t": "p", "spans": [
            { "text": "Para", "em": false, "strong": false, "code": false, "link": null }
        ] })
        );
    }

    #[test]
    fn rejects_what_is_not_the_closed_set() {
        for blocks in [
            json!([{ "t": "html", "html": "<img src=x onerror=alert(1)>" }]),
            json!([p("ok"), { "t": "img", "src": "https://example.com/a.png" }]),
            json!([{ "t": "p" }]),
            json!([{ "t": "p", "spans": "text" }]),
            json!([{ "t": "h", "level": "1", "spans": [] }]),
            json!([{ "spans": [] }]),
            json!("<p>hello</p>"),
            json!([]),
            json!([p("   ")]),
        ] {
            assert_eq!(parse(blocks.clone()), None, "{blocks}");
        }
        for json in [
            "",
            "null",
            "{}",
            r#"{"result":{"type":"object","subtype":"null","value":null}}"#,
            r#"{"result":{"type":"string","value":"<p>x</p>"}}"#,
        ] {
            assert_eq!(Article::from_answer(json), None, "{json}");
        }
        let threw = answer(json!([p("x")])).replacen('{', r#"{"exceptionDetails":{"text":"Uncaught"},"#, 1);
        assert_eq!(Article::from_answer(&threw), None, "a script that threw");
    }

    #[test]
    fn only_web_links_stay_links() {
        let span = |href: &str| json!({ "text": "l", "href": href });
        let bad = [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "data:text/html,<script>1</script>",
            "file:///C:/Windows/win.ini",
            "taser://settings",
            "xb://ui/settings.html",
            "http://xb.ui/settings.html",
            "https://XB.UI./settings.html",
            "https://",
            "https://example.com/a b",
            "https://example.com/\n",
            "//example.com/",
            "",
        ];
        let long = format!("https://example.com/{}", "a".repeat(MAX_LINK));
        let spans: Vec<Value> = bad.iter().copied().chain([long.as_str()]).map(span).collect();
        let a = parse(json!([{ "t": "p", "spans": spans }])).expect("the text stays");
        assert!(a.links.is_empty(), "{:?}", a.links);
        let a = parse(json!([{ "t": "p", "spans": [
            span("https://example.com/a"), span("http://example.org/"), span("https://example.com/a")
        ] }]))
        .expect("an article");
        assert_eq!(a.links, ["https://example.com/a", "http://example.org/"]);
        assert!(matches!(&a.blocks[0], Block::Paragraph { spans }
            if spans.iter().map(|s| s.link).collect::<Vec<_>>() == [Some(0), Some(1), Some(0)]));
        assert_eq!(a.link(1), Some("http://example.org/"));
        assert_eq!(a.link(2), None);
    }

    #[test]
    fn holds_the_limits() {
        let many = vec![p("x"); MAX_BLOCKS + 5];
        let a = parse(json!(many)).expect("an article");
        assert_eq!((a.blocks.len(), a.cut), (MAX_BLOCKS, true));

        let a = parse(json!([p(&"ş".repeat(MAX_CHARS + 10)), p("after")])).expect("an article");
        assert_eq!(a.blocks.len(), 1);
        assert_eq!(text_of(&a.blocks[0]).chars().count(), MAX_CHARS);
        assert!(a.cut);

        let spans = vec![json!({ "text": "a" }); MAX_SPANS + 1];
        let a = parse(json!([{ "t": "p", "spans": spans }])).expect("an article");
        assert_eq!((text_of(&a.blocks[0]).len(), a.cut), (MAX_SPANS, true));

        let links: Vec<Value> =
            (0..=MAX_LINKS).map(|i| json!({ "text": "a", "href": format!("https://example.com/{i}") })).collect();
        let a = parse(json!([{ "t": "p", "spans": links }])).expect("an article");
        assert_eq!((a.links.len(), a.cut), (MAX_LINKS, true));

        let mut deep = p("bottom");
        for _ in 0..MAX_DEPTH + 3 {
            deep = json!({ "t": "quote", "blocks": [deep] });
        }
        assert_eq!(parse(json!([deep.clone()])), None, "nothing is left above the depth limit");
        let a = parse(json!([p("top"), deep])).expect("an article");
        assert_eq!((a.blocks.len(), a.cut), (1, true));

        // Past the parser's recursion limit the answer is not parsed at all.
        let nested = format!("{}{}", r#"{"t":"quote","blocks":["#.repeat(200), "]}".repeat(200));
        let json = format!(
            r#"{{"result":{{"value":{{"title":"","byline":"","lang":"","dir":"","cut":false,"blocks":[{nested}]}}}}}}"#
        );
        assert_eq!(Article::from_answer(&json), None);
        assert_eq!(Article::from_answer(&" ".repeat(MAX_ANSWER + 1)), None);
    }

    #[test]
    fn title_and_language_are_cleaned() {
        let json = json!({ "result": { "value": {
            "title": format!(" a\u{7}b\n{} ", "c".repeat(MAX_TITLE)),
            "byline": "x".repeat(MAX_BYLINE + 1),
            "lang": "en\"><script>",
            "dir": "sideways",
            "cut": true,
            "blocks": [p("x")],
        } } })
        .to_string();
        let a = Article::from_answer(&json).expect("an article");
        assert!(a.title.starts_with("abc") && a.title.chars().count() <= MAX_TITLE, "{}", a.title);
        assert_eq!(a.byline.len(), MAX_BYLINE);
        assert_eq!((a.lang.as_str(), a.dir, a.cut), ("", Dir::Ltr, true));
    }
}
