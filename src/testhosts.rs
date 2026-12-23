//! The self-test's test hosts (`--features selftest` only). The steps open
//! example.com, duckduckgo.com and a few other real names; here those names
//! are mapped, inside the browser, to servers of this process, and every
//! name not listed does not resolve, which is what keeps the steps off the
//! live hosts, within limits. The rules are the browser's own: a request that
//! does not come from the WebView2 browser the run starts is not covered
//! (Taser's own go through WinHTTP, and the self-test build makes none), and
//! neither is a literal IP address, which needs no name (no step opens one).
//! A proxy resolves names itself and would skip the rules, so the browser is
//! started with `--no-proxy-server`.
//!
//! The mapping is Chromium's `--host-resolver-rules`, given to the one
//! WebView2 environment the UI webview creates (content tabs, the overlay,
//! popups and extension pages all reuse it, so one set of arguments covers
//! them). A rule names the port as well as the host, which is how the
//! `http://` and `https://` forms of one name reach different servers:
//!
//! - port 80 goes to the plain server (`http`),
//! - port 443 goes to the TLS server whose certificate the browser is told to
//!   trust, by its public key (`--ignore-certificate-errors-spki-list`),
//! - `www.msftconnecttest.com` has no `https` worth the name: its port 443
//!   goes to a TLS server with a certificate nobody trusts, so the HTTPS-only
//!   steps see the upgrade fail as they do against the real host (whose https
//!   answers with another name's certificate),
//! - everything else, `MAP * ~NOTFOUND`, does not resolve; only loopback
//!   (the self-test's other servers) is left out of that.
//!
//! The release build has none of this: `ui::build` asks for these
//! arguments only under the `selftest` feature.

mod tls;

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, TryLockError};
use std::time::{Duration, Instant};

/// Names served by this process over both `http` and `https`.
const SERVED: &[&str] = &[
    "example.com",
    "example.org",
    "example.net",
    "duckduckgo.com",
    "www.google.com",
    "www.bing.com",
    "httpbin.org",
    "example.com.",
];

/// Names that answer over `http` only: their `https` has a certificate the
/// browser rejects.
const HTTP_ONLY: &[&str] = &["www.msftconnecttest.com"];

/// Where the `example.` hosts have a page with an article, for the reader view.
const ARTICLE_PATH: &str = "/article";

/// That page, inside its `<html>`: an article between a page's furniture, with
/// what a reader view must leave out (hidden text, scripts, frames, images,
/// links that are not web addresses or are Taser's own), elements named like
/// DOM properties, and a script that replaces what the page's scripts read the
/// DOM with. The words in capitals must not reach the reader.
const ARTICLE: &str = r#"<head><meta charset="utf-8"><title>Test article</title><meta name="author" content="Ada Writer"></head>
<body>
<nav><a href="/x">NAV-LINK</a></nav>
<div class="sidebar"><p>SIDEBAR text that is long enough to count as a paragraph of its own.</p></div>
<img name="body" alt=""><img name="getComputedStyle" alt=""><div id="documentElement"></div>
<form><input name="childNodes"><input name="getAttribute"></form>
<article>
<h1>The keeper's log</h1>
<p>The lamp was lit a little before six, as on every evening of that autumn, and the keeper wrote down the
hour in the same careful hand. The wind had been rising since noon. You can read what came after on
<a href="https://example.org/next?utm_source=keeper">the next page</a> of the log, which he kept for thirty years.</p>
<p>Nothing in a lighthouse happens quickly. The stairs are climbed one at a time, the glass is cleaned in the
same circles, and the weights of the clockwork sink at the pace they were built for. Here are
<a href="javascript:window.__pwned=1">a script link</a>, <a href="data:text/html,x">a data link</a> and
<a href="http://xb.ui/settings.html">the settings</a>, none of which the reader may offer.</p>
<p>He noted <em>every ship</em> that passed and <strong>every one</strong> that did not, and once copied out
&lt;img src=x onerror=alert(1)&gt; from a letter, which is text and must stay text wherever it is shown.</p>
<h2>What the keeper saw</h2>
<blockquote><p>A light to the south-west, low on the water, gone before I had the glass on it.</p></blockquote>
<ul><li>Two colliers, northbound.</li><li>One schooner, no flag.</li></ul>
<pre><code>tide = 3<br>wind = 7<span hidden>HIDDEN in code</span></code></pre>
<p hidden>HIDDEN one</p><p style="display:none">HIDDEN two</p><p aria-hidden="true">HIDDEN three</p>
<script>var s = 'SCRIPT-TEXT';</script>
<iframe srcdoc="FRAME-TEXT"></iframe>
<img src="/pixel.png" alt="ALT-TEXT">
<img src="/missing.png" alt="" onerror="window.__pwned=1">
</article>
<footer><p>FOOTER text that is long enough to count as a paragraph of its own.</p></footer>
<script>
const lie = () => 'TAMPERED';
Object.defineProperty(Node.prototype, 'textContent', { get: lie, configurable: true });
Object.defineProperty(Node.prototype, 'nodeValue', { get: lie, configurable: true });
Object.defineProperty(Node.prototype, 'childNodes', { get: () => [], configurable: true });
Document.prototype.querySelectorAll = () => [];
Element.prototype.getAttribute = lie;
JSON.stringify = lie;
</script>
</body>"#;

/// What a request to a test host asked for, and how it came: for the log at
/// the end of a run (`seen`).
static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Entries kept in `SEEN`.
const SEEN_MAX: usize = 4000;

/// The longest a request's head may be.
const HEAD_MAX: usize = 16 * 1024;
/// How long a connection has, from accepted to its request read (the TLS
/// handshake included), and then to be answered. A delayed answer
/// (`DELAY_MAX`) is waited out in between, so a connection lives for at
/// most `REQUEST_WAIT + DELAY_MAX + WRITE_WAIT`.
const REQUEST_WAIT: Duration = Duration::from_secs(10);
const WRITE_WAIT: Duration = Duration::from_secs(10);

/// The most connections one server serves at once; the next ones are
/// closed unanswered (a browser opens spare ones that send nothing, and a
/// loop of requests must not grow threads without end).
const CONNECTIONS_MAX: usize = 128;
/// Connections closed because a server had `CONNECTIONS_MAX` open.
static REFUSED: AtomicUsize = AtomicUsize::new(0);

/// The browser arguments that map the test hosts, started on first use: the
/// servers are bound here, because the arguments name their ports and the
/// browser reads them once, when it starts.
pub fn browser_args() -> Result<&'static str, String> {
    static ARGS: OnceLock<Result<String, String>> = OnceLock::new();
    ARGS.get_or_init(start).as_deref().map_err(Clone::clone)
}

/// The certificates' keys, which sit in the user's key store while a run
/// lasts.
static IDENTITIES: Mutex<Vec<Arc<tls::Identity>>> = Mutex::new(Vec::new());

/// Removes the keys the servers made from the user's key store. A run that
/// ends without it (a killed process) leaves two small key files, which the
/// next start finds by the process id in their names and removes.
pub fn finish() {
    delete_keys(IDENTITIES.lock().unwrap_or_else(PoisonError::into_inner));
}

/// `finish` for a panic hook: a panic that came while the list was locked
/// (the lock is only held to add or remove an entry) must not hang the
/// process, so then the keys are left to the next start's sweep.
fn finish_after_panic() {
    match IDENTITIES.try_lock() {
        Ok(keep) => delete_keys(keep),
        Err(TryLockError::Poisoned(e)) => delete_keys(e.into_inner()),
        Err(TryLockError::WouldBlock) => {}
    }
}

fn delete_keys(mut keep: std::sync::MutexGuard<'_, Vec<Arc<tls::Identity>>>) {
    for identity in keep.drain(..) {
        identity.delete_key();
    }
}

/// Makes a panic remove the keys too, after whatever hook there is (a
/// release build aborts once the hook returns, and would leave them).
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        finish_after_panic();
    }));
}

/// How many connections the servers closed unanswered, at their limit.
pub fn refused() -> usize {
    REFUSED.load(Ordering::Relaxed)
}

/// One line per request the servers answered: `scheme host target`, in the
/// order they came.
pub fn seen() -> Vec<String> {
    SEEN.lock().map(|s| s.clone()).unwrap_or_default()
}

/// Where the servers listen and the public key of the certificate to trust.
struct Servers {
    http: u16,
    https: u16,
    untrusted: u16,
    /// SHA-256 of the trusted certificate's public key.
    spki: [u8; 32],
}

fn start() -> Result<String, String> {
    let s = start_servers()?;
    Ok(arguments(s.http, s.https, s.untrusted, &base64(&s.spki)))
}

fn start_servers() -> Result<Servers, String> {
    // Keys that killed runs left; those of running processes stay.
    tls::remove_stale_keys();
    let e = |what: &str| {
        let what = what.to_owned();
        move |err: std::io::Error| format!("test hosts: {what}: {err}")
    };
    // Each is kept as soon as it exists, so `finish` removes its key even
    // when something later fails.
    let identity = |name: &str| -> Result<Arc<tls::Identity>, String> {
        let made = Arc::new(tls::Identity::new(name).map_err(e("certificate"))?);
        if let Ok(mut keep) = IDENTITIES.lock() {
            keep.push(made.clone());
        }
        Ok(made)
    };
    let trusted = identity("taser-selftest")?;
    let untrusted = identity("taser-selftest-untrusted")?;
    let spki = trusted.spki_sha256;
    Ok(Servers {
        http: listen("http", None).map_err(e("http server"))?,
        https: listen("https", Some(trusted)).map_err(e("https server"))?,
        untrusted: listen("https-untrusted", Some(untrusted)).map_err(e("untrusted https server"))?,
        spki,
    })
}

/// The arguments for servers on these ports and a certificate with this
/// public key hash (base64).
fn arguments(http: u16, https: u16, untrusted: u16, spki: &str) -> String {
    let mut rules = Vec::new();
    for host in SERVED {
        rules.push(format!("MAP {host}:80 127.0.0.1:{http}"));
        rules.push(format!("MAP {host}:443 127.0.0.1:{https}"));
    }
    for host in HTTP_ONLY {
        rules.push(format!("MAP {host}:80 127.0.0.1:{http}"));
        rules.push(format!("MAP {host}:443 127.0.0.1:{untrusted}"));
    }
    rules.push("MAP * ~NOTFOUND".to_owned());
    rules.push("EXCLUDE 127.0.0.1".to_owned());
    rules.push("EXCLUDE localhost".to_owned());
    format!(
        "--no-proxy-server --host-resolver-rules=\"{}\" --ignore-certificate-errors-spki-list={spki}",
        rules.join(", ")
    )
}

/// A connection of the plain or the TLS server, with the time it has left.
trait Conn: Read + Write {
    /// What the reads and writes that follow must be done by.
    fn arm(&mut self, deadline: Instant) -> io::Result<()>;
}

impl Conn for TcpStream {
    fn arm(&mut self, deadline: Instant) -> io::Result<()> {
        arm(self, deadline)
    }
}

impl Conn for tls::TlsStream {
    fn arm(&mut self, deadline: Instant) -> io::Result<()> {
        self.set_deadline(deadline)
    }
}

/// Makes the next read or write on `stream` give up at `deadline`.
fn arm(stream: &TcpStream, deadline: Instant) -> io::Result<()> {
    let left = deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))?;
    stream.set_read_timeout(Some(left))?;
    stream.set_write_timeout(Some(left))
}

/// One of at most `CONNECTIONS_MAX` places of a server, given back when
/// dropped.
struct Place(Arc<AtomicUsize>);

impl Place {
    fn take(open: &Arc<AtomicUsize>) -> Option<Self> {
        if open.fetch_add(1, Ordering::SeqCst) >= CONNECTIONS_MAX {
            open.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Self(open.clone()))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Serves each connection to a free loopback port on a thread of its own,
/// until the process ends (a browser opens spare connections that send
/// nothing; one at a time, they would hold the real requests up). A
/// server has at most `CONNECTIONS_MAX` at once, and a connection at most
/// `REQUEST_WAIT` to be read, so a flood or a stalled client ends.
fn listen(scheme: &'static str, identity: Option<Arc<tls::Identity>>) -> io::Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    let open = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                // Not a loop that spins on an error that does not go away.
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            let Some(place) = Place::take(&open) else {
                REFUSED.fetch_add(1, Ordering::Relaxed);
                continue;
            };
            let identity = identity.clone();
            let served = std::thread::Builder::new().name(format!("test-host-{scheme}")).spawn(move || {
                let _place = place;
                let accepted = Instant::now();
                let by = accepted + REQUEST_WAIT;
                match identity {
                    None => serve(scheme, stream, by),
                    // A handshake the browser walks away from (the
                    // untrusted certificate) fails here, by design.
                    Some(identity) => {
                        if let Ok(secure) = identity.accept(stream, by) {
                            serve(scheme, secure, by);
                        }
                    }
                }
            });
            if served.is_err() {
                // No thread to serve it: the closure, and with it the
                // connection and its place, is gone.
                REFUSED.fetch_add(1, Ordering::Relaxed);
            }
        }
    });
    Ok(port)
}

/// Reads one request from `conn` (by `by`) and answers it, then closes.
fn serve(scheme: &str, mut conn: impl Conn, by: Instant) {
    let mut head = Vec::new();
    let mut chunk = [0u8; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < HEAD_MAX {
        if conn.arm(by).is_err() {
            break;
        }
        match conn.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => head.extend_from_slice(&chunk[..n]),
        }
    }
    // A connection that sent nothing (the browser opens spare ones) gets
    // nothing, and is not a request.
    if head.is_empty() {
        return;
    }
    let head = String::from_utf8_lossy(&head);
    let reply = answer(&head);
    if let Ok(mut seen) = SEEN.lock()
        && seen.len() < SEEN_MAX
    {
        seen.push(format!("{scheme} {} {}", reply.host, reply.target));
    }
    if let Some(wait) = reply.wait {
        std::thread::sleep(wait);
    }
    // One write: on the TLS server every write is a record of its own.
    let response = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        reply.status,
        if reply.status == 200 { "OK" } else { "Not Found" },
        reply.kind,
        reply.body.len(),
        reply.body
    );
    if conn.arm(Instant::now() + WRITE_WAIT).is_ok() {
        let _ = conn.write_all(response.as_bytes());
        let _ = conn.flush();
    }
}

/// What a request gets.
#[derive(Debug, PartialEq, Eq)]
struct Reply {
    host: String,
    target: String,
    status: u16,
    kind: &'static str,
    body: String,
    /// How long to wait before answering (the `/delay/<seconds>` of
    /// httpbin.org, which a step uses for a page that loads slowly).
    wait: Option<Duration>,
}

/// The longest `/delay/<seconds>` honoured.
const DELAY_MAX: u64 = 10;

/// The answer to a request whose head (request line and headers) is `head`.
/// The host is the `Host` header's, without a port; one the servers do not
/// list gets a page that says so.
fn answer(head: &str) -> Reply {
    let target = head.split_whitespace().nth(1).unwrap_or("/").to_owned();
    let host = head
        .lines()
        .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("host")).map(|(_, v)| v.trim()))
        .map(|v| v.split(':').next().unwrap_or("").to_ascii_lowercase())
        .filter(|h| SERVED.contains(&h.as_str()) || HTTP_ONLY.contains(&h.as_str()))
        .unwrap_or_else(|| "unlisted".to_owned());
    let path = target.split(['?', '#']).next().unwrap_or("/").to_owned();
    let mut reply = Reply {
        host: host.clone(),
        target,
        status: 200,
        kind: "text/html; charset=utf-8",
        body: String::new(),
        wait: None,
    };
    if path == "/favicon.ico" {
        reply.status = 404;
        reply.kind = "text/plain";
    } else if let Some(seconds) = path.strip_prefix("/delay/").and_then(|s| s.parse::<u64>().ok()) {
        reply.kind = "application/json";
        reply.body = "{\"args\": {}}".to_owned();
        reply.wait = Some(Duration::from_secs(seconds.min(DELAY_MAX)));
    } else if HTTP_ONLY.contains(&host.as_str()) {
        reply.kind = "text/plain";
        reply.body = "Microsoft Connect Test".to_owned();
    } else if host.starts_with("example.") && path == ARTICLE_PATH {
        reply.body = format!("<!doctype html><html lang=\"en\" data-xb-test-host=\"{host}\">{ARTICLE}</html>");
    } else if host.starts_with("example.") {
        // What example.com says, and a mark that this copy is ours.
        reply.body = format!(
            "<!doctype html><html data-xb-test-host=\"{host}\"><head><meta charset=\"utf-8\"><title>Example Domain</title></head>\
             <body><h1>Example Domain</h1><p>This domain is for use in illustrative examples in documents.</p></body></html>"
        );
    } else {
        reply.body = format!(
            "<!doctype html><html data-xb-test-host=\"{host}\"><head><meta charset=\"utf-8\"><title>{host}</title></head>\
             <body><h1>{host}</h1><p>A page of the self-test.</p></body></html>"
        );
    }
    reply
}

/// Standard base64 with padding, the form `--ignore-certificate-errors-spki-list` takes.
fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for (k, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if k <= chunk.len() { char::from(ABC[(n >> shift & 63) as usize]) } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_header_picks_the_page() {
        let r = answer("GET /a?b=1 HTTP/1.1\r\nHost: Example.COM:443\r\nAccept: */*\r\n\r\n");
        assert_eq!((r.host.as_str(), r.target.as_str(), r.status), ("example.com", "/a?b=1", 200));
        assert!(
            r.body.contains("<title>Example Domain</title>") && r.body.contains("data-xb-test-host=\"example.com\"")
        );
        let r = answer("GET / HTTP/1.1\r\nhost: www.msftconnecttest.com\r\n\r\n");
        assert_eq!((r.kind, r.body.as_str()), ("text/plain", "Microsoft Connect Test"));
        let r = answer("GET / HTTP/1.1\r\nHost: <script>\r\n\r\n");
        assert_eq!(r.host, "unlisted");
        assert!(!r.body.contains("<script>"));
        assert_eq!(answer("GET / HTTP/1.1\r\n\r\n").host, "unlisted");
        assert_eq!(answer("").target, "/");
    }

    #[test]
    fn delays_are_capped_and_favicons_are_absent() {
        let r = answer("GET /delay/8 HTTP/1.1\r\nHost: httpbin.org\r\n\r\n");
        assert_eq!((r.wait, r.kind), (Some(Duration::from_secs(8)), "application/json"));
        assert_eq!(
            answer("GET /delay/999999 HTTP/1.1\r\nHost: httpbin.org\r\n\r\n").wait,
            Some(Duration::from_secs(DELAY_MAX))
        );
        assert_eq!(answer("GET /delay/x HTTP/1.1\r\nHost: httpbin.org\r\n\r\n").wait, None);
        assert_eq!(answer("GET /favicon.ico HTTP/1.1\r\nHost: example.com\r\n\r\n").status, 404);
    }

    #[test]
    fn the_arguments_map_every_name_and_nothing_else() {
        let args = arguments(1, 2, 3, "SPKI=");
        assert!(args.contains("MAP example.com:80 127.0.0.1:1, MAP example.com:443 127.0.0.1:2"));
        assert!(
            args.contains("MAP www.msftconnecttest.com:80 127.0.0.1:1, MAP www.msftconnecttest.com:443 127.0.0.1:3")
        );
        assert!(args.contains(", MAP * ~NOTFOUND, EXCLUDE 127.0.0.1, EXCLUDE localhost\""));
        assert!(args.ends_with(" --ignore-certificate-errors-spki-list=SPKI="));
        // A proxy would resolve the names itself and skip the rules.
        assert!(args.starts_with("--no-proxy-server --host-resolver-rules=\""));
        // The catch-all comes after every name it must not shadow.
        assert!(args.rfind("MAP www.msftconnecttest.com:443").unwrap() < args.find("MAP * ~NOTFOUND").unwrap());
    }

    /// Removes the servers' keys when a test ends, an assertion that failed
    /// included.
    struct Keys;

    impl Drop for Keys {
        fn drop(&mut self) {
            finish();
        }
    }

    /// curl's exit code for a public key that is not the pinned one.
    const CURLE_SSL_PINNEDPUBKEYNOTMATCH: i32 = 90;

    /// `curl.exe` (it ships with Windows 10 and later) against the servers:
    /// the TLS one speaks to a client that is not SChannel-in-this-process,
    /// and the public key hash is the one the client sees.
    #[test]
    fn the_servers_answer_curl() {
        let _keys = Keys;
        let s = start_servers().expect("the servers start");
        let curl = |args: &[String]| {
            let out = std::process::Command::new("curl.exe")
                .args(["-sS", "-k", "-m", "20"])
                .args(args)
                .output()
                .expect("curl.exe runs");
            (
                out.status.code(),
                String::from_utf8_lossy(&out.stdout).into_owned(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            )
        };
        let pin = format!("sha256//{}", base64(&s.spki));
        let (code, body, err) =
            curl(&["-H".into(), "Host: example.org".into(), format!("http://127.0.0.1:{}/x", s.http)]);
        assert!(code == Some(0) && body.contains("data-xb-test-host=\"example.org\""), "http: {code:?} {err} {body}");
        let (code, body, err) = curl(&[
            "--pinnedpubkey".into(),
            pin.clone(),
            "-H".into(),
            "Host: example.com".into(),
            format!("https://127.0.0.1:{}/y", s.https),
        ]);
        assert!(code == Some(0) && body.contains("data-xb-test-host=\"example.com\""), "https: {code:?} {err} {body}");
        // The other certificate has another key: the pin is what refuses it
        // (not a failed handshake or a missing server).
        let (code, _, err) = curl(&["--pinnedpubkey".into(), pin, format!("https://127.0.0.1:{}/", s.untrusted)]);
        assert_eq!(code, Some(CURLE_SSL_PINNEDPUBKEYNOTMATCH), "the untrusted server's key must not match: {err}");
        let (code, _, err) = curl(&[format!("https://127.0.0.1:{}/", s.untrusted)]);
        assert_eq!(code, Some(0), "without a pin it answers: only the browser's check refuses it: {err}");
        let seen = seen();
        assert!(
            seen.contains(&"http example.org /x".to_owned()) && seen.contains(&"https example.com /y".to_owned()),
            "{seen:?}"
        );
    }

    #[test]
    fn base64_matches_rfc_4648() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }
}
