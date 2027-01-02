//! What web content is told the browser is: Chromium and Taser, where the
//! engine on its own says Microsoft Edge (in the `User-Agent` string, the
//! `Sec-CH-UA` headers and `navigator.userAgentData`).
//!
//! Nothing about the machine or the engine is made up. The engine is asked
//! what it would say ([`PROBE_JS`]) and only the names change: the ` Edg/`
//! token leaves the `User-Agent`, and in the brand lists "Microsoft Edge"
//! becomes "Taser" under Chromium's own version and the WebView2 brand goes.
//! An answer of any other shape than expected changes nothing at all: a
//! half-changed identity would contradict itself.
//!
//! `native::identity` puts this on the webviews, and keeps the engine's answer
//! for the next start ([`Kept`]).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Asks a page of a secure context (elsewhere there is no
/// `navigator.userAgentData`) for what the engine says about itself.
pub const PROBE_JS: &str = "(async () => ({ userAgent: navigator.userAgent, \
    data: await navigator.userAgentData.getHighEntropyValues(['architecture', 'bitness', 'formFactors', \
    'fullVersionList', 'model', 'platformVersion', 'wow64']) }))()";

const BRAND: &str = "Taser";
const ENGINE: &str = "Chromium";
const EDGE: &str = "Microsoft Edge";

const MAX_USER_AGENT: usize = 512;
const MAX_BRANDS: usize = 8;
const MAX_TEXT: usize = 64;
const MAX_VERSION: usize = 32;
const MAX_FORM_FACTORS: usize = 8;
const MAX_SESSION_ID: usize = 128;

/// The identity web content is given.
#[derive(Debug, PartialEq, Eq)]
pub struct Identity {
    user_agent: String,
    /// The parameters of `Emulation.setUserAgentOverride` and
    /// `Network.setUserAgentOverride`, which are the same.
    params: String,
    /// The request headers that name the browser or its version, with what
    /// the override makes of them.
    hints: [(&'static str, String); 3],
}

/// The request header every request with client hints carries: the brands.
pub const BRANDS_HEADER: &str = "Sec-CH-UA";

/// Why the engine's answer is not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unexpected {
    Reply,
    UserAgent,
    Brands,
    Values,
}

impl std::fmt::Display for Unexpected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Unexpected::Reply => "its answer has another shape",
            Unexpected::UserAgent => "its user agent has another shape",
            Unexpected::Brands => "its brand list has another shape",
            Unexpected::Values => "a value of its client hints has another shape",
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Probed {
    user_agent: String,
    data: Metadata,
}

/// DevTools' `Emulation.UserAgentMetadata`, which is also how
/// `getHighEntropyValues` names what it answers.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    brands: Vec<Brand>,
    full_version_list: Vec<Brand>,
    /// Chromium's, from `full_version_list`: the engine's own `uaFullVersion`
    /// is Edge's.
    #[serde(skip_deserializing)]
    full_version: String,
    platform: String,
    platform_version: String,
    architecture: String,
    model: String,
    mobile: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    bitness: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wow64: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    form_factors: Option<Vec<String>>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Brand {
    brand: String,
    version: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Override<'a> {
    user_agent: &'a str,
    user_agent_metadata: &'a Metadata,
}

/// The engine's last usable answer and the engine it came from
/// (`engine.json`), so that a start need not wait for the same answer again.
/// Read back, it goes through `Identity::from_engine` as the engine's own
/// does.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct Kept {
    /// Everything the answer depends on: another text, and it is asked anew.
    engine: String,
    reply: Value,
}

impl crate::store::Stored for Kept {
    const NAME: &'static str = "engine.json";
    const MAX_BYTES: u64 = 16 * 1024;

    /// Nothing to cut: an answer that is not as expected is not used.
    fn sanitize(&mut self) {}
}

impl Kept {
    pub fn new(engine: &str, reply: Value) -> Self {
        Self { engine: engine.to_owned(), reply }
    }

    /// The identity, if the answer is that of `engine` and still usable.
    pub fn identity(self, engine: &str) -> Option<Identity> {
        if self.engine != engine {
            return None;
        }
        Identity::from_engine(self.reply).ok()
    }
}

impl Identity {
    /// From the value [`PROBE_JS`] resolves to.
    pub fn from_engine(reply: Value) -> Result<Self, Unexpected> {
        let Probed { user_agent, mut data } = serde_json::from_value(reply).map_err(|_| Unexpected::Reply)?;
        let user_agent = clean_user_agent(&user_agent).ok_or(Unexpected::UserAgent)?;
        rebrand(&mut data.brands).ok_or(Unexpected::Brands)?;
        data.full_version = rebrand(&mut data.full_version_list).ok_or(Unexpected::Brands)?;
        let form_factors = data.form_factors.as_deref().unwrap_or_default();
        let expected = [&data.platform, &data.architecture, &data.model]
            .into_iter()
            .chain(&data.bitness)
            .chain(form_factors)
            .all(|s| is_text(s))
            && is_version(&data.platform_version)
            && form_factors.len() <= MAX_FORM_FACTORS;
        if !expected {
            return Err(Unexpected::Values);
        }
        let params = serde_json::to_string(&Override { user_agent: &user_agent, user_agent_metadata: &data })
            .map_err(|_| Unexpected::Values)?;
        let hints = [
            (BRANDS_HEADER, brand_list(&data.brands)),
            ("Sec-CH-UA-Full-Version-List", brand_list(&data.full_version_list)),
            ("Sec-CH-UA-Full-Version", quoted(&data.full_version)),
        ];
        Ok(Self { user_agent, params, hints })
    }

    pub fn user_agent(&self) -> &str {
        &self.user_agent
    }

    pub fn params(&self) -> &str {
        &self.params
    }

    /// Name and value of each request header to replace where a request still
    /// names Edge (`names_edge`); only those the request already has.
    pub fn hints(&self) -> &[(&'static str, String)] {
        &self.hints
    }
}

/// Whether the value of a request's `Sec-CH-UA` is the engine's own.
pub fn names_edge(brands: &str) -> bool {
    brands.contains(EDGE)
}

/// Whether a request's `User-Agent` is the engine's own.
pub fn has_edge_token(user_agent: &str) -> bool {
    user_agent.contains(" Edg/")
}

/// A string of a structured header field (RFC 8941). `text` is printable
/// ASCII (`is_text`, `is_version`).
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The value of a brand list header.
fn brand_list(list: &[Brand]) -> String {
    let brands: Vec<_> = list.iter().map(|b| format!("{};v={}", quoted(&b.brand), quoted(&b.version))).collect();
    brands.join(", ")
}

/// Printable ASCII, not too long (it may be empty, as `model` is on a PC).
fn is_text(s: &str) -> bool {
    s.len() <= MAX_TEXT && s.bytes().all(|b| (b' '..=b'~').contains(&b))
}

fn is_version(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_VERSION && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

/// The engine's `User-Agent` without its last token, `Edg/<version>`; `None`
/// if it is not of that shape.
fn clean_user_agent(default: &str) -> Option<String> {
    if default.len() > MAX_USER_AGENT || !default.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return None;
    }
    let (rest, edge) = default.rsplit_once(" Edg/")?;
    let expected = is_version(edge)
        && rest.starts_with("Mozilla/5.0 (")
        && rest.contains(" Chrome/")
        && rest.contains(" Safari/")
        && !rest.contains("Edg");
    expected.then(|| rest.to_owned())
}

/// Puts Taser where Microsoft Edge stood in `list`, under Chromium's version,
/// and drops Microsoft's other brands. What else is there (Chromium and the
/// made-up "GREASE" brand) stays, in the engine's order. Returns Chromium's
/// version.
fn rebrand(list: &mut Vec<Brand>) -> Option<String> {
    if list.len() > MAX_BRANDS || !list.iter().all(|b| is_text(&b.brand) && is_version(&b.version)) {
        return None;
    }
    let mut chromium = list.iter().filter(|b| b.brand == ENGINE);
    let version = chromium.next()?.version.clone();
    if chromium.next().is_some() {
        return None;
    }
    let taser = Brand { brand: BRAND.to_owned(), version: version.clone() };
    match list.iter_mut().find(|b| b.brand == EDGE) {
        Some(edge) => *edge = taser,
        None => list.push(taser),
    }
    list.retain(|b| !b.brand.starts_with("Microsoft"));
    Some(version)
}

/// The session id in the parameters of a `Target.attachedToTarget` event.
pub fn attached_session(event: &str) -> Option<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Attached {
        session_id: String,
    }
    let Attached { session_id } = serde_json::from_str(event).ok()?;
    (!session_id.is_empty() && session_id.len() <= MAX_SESSION_ID && is_ascii_word(&session_id)).then_some(session_id)
}

fn is_ascii_word(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const EDGE_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
                           Chrome/159.0.0.0 Safari/537.36 Edg/159.0.0.0";
    const CLEAN_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
                            Chrome/159.0.0.0 Safari/537.36";

    /// What WebView2 runtime 159 answers on an x64 PC.
    fn engine() -> Value {
        json!({
            "userAgent": EDGE_UA,
            "data": {
                "architecture": "x86",
                "bitness": "64",
                "brands": [
                    { "brand": "Microsoft Edge WebView2", "version": "159" },
                    { "brand": "Chromium", "version": "159" },
                    { "brand": "Not/A)Brand", "version": "8" },
                    { "brand": "Microsoft Edge", "version": "159" },
                ],
                "formFactors": ["Desktop"],
                "fullVersionList": [
                    { "brand": "Microsoft Edge WebView2", "version": "159.0.4402.78" },
                    { "brand": "Chromium", "version": "159.0.8154.113" },
                    { "brand": "Not/A)Brand", "version": "8.0.0.0" },
                    { "brand": "Microsoft Edge", "version": "159.0.4402.78" },
                ],
                "mobile": false,
                "model": "",
                "platform": "Windows",
                "platformVersion": "19.0.0",
                "uaFullVersion": "159.0.4402.78",
                "wow64": false,
            },
        })
    }

    #[test]
    fn edge_becomes_taser_and_the_machine_stays_as_it_is() {
        let identity = Identity::from_engine(engine()).expect("the engine's own answer");
        assert_eq!(identity.user_agent(), CLEAN_UA);
        let params: Value = serde_json::from_str(identity.params()).expect("JSON");
        assert_eq!(
            params,
            json!({
                "userAgent": CLEAN_UA,
                "userAgentMetadata": {
                    "brands": [
                        { "brand": "Chromium", "version": "159" },
                        { "brand": "Not/A)Brand", "version": "8" },
                        { "brand": "Taser", "version": "159" },
                    ],
                    "fullVersionList": [
                        { "brand": "Chromium", "version": "159.0.8154.113" },
                        { "brand": "Not/A)Brand", "version": "8.0.0.0" },
                        { "brand": "Taser", "version": "159.0.8154.113" },
                    ],
                    "fullVersion": "159.0.8154.113",
                    "platform": "Windows",
                    "platformVersion": "19.0.0",
                    "architecture": "x86",
                    "model": "",
                    "mobile": false,
                    "bitness": "64",
                    "wow64": false,
                    "formFactors": ["Desktop"],
                },
            })
        );
    }

    #[test]
    fn a_kept_answer_serves_the_engine_it_came_from_only() {
        let text = serde_json::to_string(&Kept::new("159.0.4402.78 26100", engine())).expect("JSON");
        let read = || serde_json::from_str::<Kept>(&text).expect("the same shape");
        assert_eq!(read().identity("159.0.4402.78 26100"), Identity::from_engine(engine()).ok());
        assert_eq!(read().identity("160.0.4490.12 26100"), None, "another runtime");
        assert_eq!(read().identity("159.0.4402.78 26200"), None, "another Windows");
        assert_eq!(Kept::default().identity(""), None, "no file");
        let mut edited = engine();
        edited["userAgent"] = json!("Something else\r\nX-Header: 1");
        assert_eq!(Kept::new("x", edited).identity("x"), None, "checked as the engine's own answer is");
    }

    #[test]
    fn the_request_headers_say_what_the_override_says() {
        let identity = Identity::from_engine(engine()).expect("the engine's own answer");
        assert_eq!(
            identity.hints(),
            [
                (BRANDS_HEADER, r#""Chromium";v="159", "Not/A)Brand";v="8", "Taser";v="159""#.to_owned()),
                (
                    "Sec-CH-UA-Full-Version-List",
                    r#""Chromium";v="159.0.8154.113", "Not/A)Brand";v="8.0.0.0", "Taser";v="159.0.8154.113""#
                        .to_owned()
                ),
                ("Sec-CH-UA-Full-Version", r#""159.0.8154.113""#.to_owned()),
            ]
        );
    }

    #[test]
    fn a_quote_or_a_backslash_in_a_brand_is_escaped() {
        let list = [Brand { brand: r#"a"b\c"#.into(), version: "1".into() }];
        assert_eq!(brand_list(&list), r#""a\"b\\c";v="1""#);
    }

    #[test]
    fn only_the_engine_s_own_brands_name_edge() {
        let identity = Identity::from_engine(engine()).expect("the engine's own answer");
        assert!(!names_edge(&identity.hints()[0].1));
        assert!(names_edge(r#""Chromium";v="159", "Microsoft Edge";v="159""#));
        assert!(names_edge(r#""Microsoft Edge WebView2";v="159""#));
        assert!(!names_edge(""));
        assert!(!has_edge_token(identity.user_agent()));
        assert!(has_edge_token(EDGE_UA));
    }

    #[test]
    fn the_hints_the_engine_leaves_out_stay_out() {
        let mut reply = engine();
        for hint in ["bitness", "wow64", "formFactors"] {
            reply["data"].as_object_mut().expect("an object").remove(hint);
        }
        let identity = Identity::from_engine(reply).expect("these are optional");
        for hint in ["bitness", "wow64", "formFactors"] {
            assert!(!identity.params().contains(hint), "{hint}");
        }
    }

    #[test]
    fn without_an_edge_brand_taser_is_added() {
        let mut list = vec![
            Brand { brand: "Chromium".into(), version: "1".into() },
            Brand { brand: "Microsoft Edge WebView2".into(), version: "2".into() },
        ];
        assert_eq!(rebrand(&mut list).as_deref(), Some("1"));
        let names: Vec<_> = list.iter().map(|b| (b.brand.as_str(), b.version.as_str())).collect();
        assert_eq!(names, [("Chromium", "1"), ("Taser", "1")]);
    }

    #[test]
    fn another_shape_of_answer_is_not_used() {
        let with = |pointer: &str, value: Value| {
            let mut reply = engine();
            *reply.pointer_mut(pointer).expect("a path of the answer") = value;
            Identity::from_engine(reply).err()
        };
        let long = "a".repeat(MAX_TEXT + 1);
        let brand = |name: &str, version: &str| json!({ "brand": name, "version": version });
        let chromium = brand("Chromium", "159");
        assert_eq!(with("/data/platform", Value::Null), Some(Unexpected::Reply));
        assert_eq!(with("/data/mobile", json!("no")), Some(Unexpected::Reply));
        assert_eq!(with("/data", json!([])), Some(Unexpected::Reply));
        assert_eq!(with("/userAgent", json!(CLEAN_UA)), Some(Unexpected::UserAgent));
        assert_eq!(with("/data/brands", json!([])), Some(Unexpected::Brands));
        assert_eq!(with("/data/brands", json!([chromium.clone(), chromium.clone()])), Some(Unexpected::Brands));
        assert_eq!(with("/data/brands", json!(vec![chromium; MAX_BRANDS + 1])), Some(Unexpected::Brands));
        assert_eq!(with("/data/brands/0/brand", json!(long)), Some(Unexpected::Brands));
        assert_eq!(with("/data/brands/0/brand", json!("a\r\nb")), Some(Unexpected::Brands));
        assert_eq!(with("/data/brands/1/version", json!("159 beta")), Some(Unexpected::Brands));
        assert_eq!(with("/data/fullVersionList", json!([brand("Not/A)Brand", "8")])), Some(Unexpected::Brands));
        assert_eq!(with("/data/architecture", json!(long)), Some(Unexpected::Values));
        assert_eq!(with("/data/model", json!("é")), Some(Unexpected::Values));
        assert_eq!(with("/data/platformVersion", json!("")), Some(Unexpected::Values));
        assert_eq!(with("/data/formFactors", json!(vec!["x"; MAX_FORM_FACTORS + 1])), Some(Unexpected::Values));
        for reply in [Value::Null, json!(1), json!({}), json!({ "userAgent": EDGE_UA })] {
            assert_eq!(Identity::from_engine(reply).err(), Some(Unexpected::Reply));
        }
    }

    #[test]
    fn only_a_last_edg_token_is_taken_off_the_user_agent() {
        assert_eq!(clean_user_agent(EDGE_UA).as_deref(), Some(CLEAN_UA));
        let long = format!("Mozilla/5.0 ({}) Chrome/1 Safari/1 Edg/1", "a".repeat(MAX_USER_AGENT));
        for other in [
            "",
            " Edg/1",
            CLEAN_UA,
            &long,
            &format!("{CLEAN_UA} EdgA/1.0"),
            &format!("{CLEAN_UA} Edg/"),
            &format!("{CLEAN_UA} Edg/1.0 (beta)"),
            &format!("{CLEAN_UA} Edg/1.0 Edg/1.0"),
            &format!("{EDGE_UA} Other/1.0"),
            "Mozilla/5.0 (X) Safari/1 Edg/1",
            "Chrome/1 Safari/1 Edg/1",
            "Mozilla/5.0 (\n) Chrome/1 Safari/1 Edg/1",
        ] {
            assert_eq!(clean_user_agent(other), None, "{other:?}");
        }
    }

    #[test]
    fn a_session_id_is_read_from_an_attach_event() {
        let event = |id: &str| json!({ "sessionId": id, "targetInfo": { "type": "iframe" } }).to_string();
        assert_eq!(attached_session(&event("A1-b2")).as_deref(), Some("A1-b2"));
        for bad in [String::new(), "a b".into(), "a\"".into(), "a".repeat(MAX_SESSION_ID + 1)] {
            assert_eq!(attached_session(&event(&bad)), None, "{bad:?}");
        }
        for bad in ["", "{}", "[]", r#"{"sessionId":1}"#] {
            assert_eq!(attached_session(bad), None, "{bad}");
        }
    }
}
